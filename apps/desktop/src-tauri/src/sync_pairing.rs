//! Device pairing on the desktop app (CRYPTO_SPEC §15.4): the trusted device (T) that shows
//! a code, and the new device (N) that reads it. The channel, the digits and the grant are
//! `yapstack_crypto::pairing`; this module talks to the relay and keeps the rules that need the
//! roster, the store or the clock.
//!
//! N keeps what it receives in a staged record (`pairing_staged`) until the question in step 14
//! is answered; nothing reaches the session, identity or anchors before then.

pub(super) use super::pairing_check::IdentityChecked;
#[cfg(test)]
use super::pairing_staged::delete_staged;
use super::pairing_staged::PAIRING;
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use yapstack_common::auth::RosterFetchResponse;
use yapstack_crypto::pairing::{
    self as pc, AcceptedRoster, AccountToShare, Refusal, RelayAddress, TrustedComparing,
    TrustedGranted, TrustedMatched, TrustedWaiting, TypedDigits,
};
#[cfg(test)]
use yapstack_sync_client::pairing_new;
use yapstack_sync_client::{new_device, pairing};
use zeroize::Zeroizing;

// ----- The relay -----

#[cfg(test)]
pub(super) use yapstack_sync_client::pairing::skew_clock;
pub(super) use yapstack_sync_client::pairing::{
    capped_body, now, pair_http, shown_device_name, PairStop, PasswordAnswer, MAKE_A_NEW_CODE,
    MAX_REPLY_BYTES, SESSION_LIMIT,
};
use yapstack_sync_client::pairing::{hex, relay_said, TIMED_OUT};

/// [`pairing::Mailbox`] with this app's sign-in.
#[derive(Clone)]
pub(super) struct Mailbox(pairing::Mailbox<DesktopStore, fn(&Session, &str)>);

impl Mailbox {
    pub(super) fn new(
        server_url: &str,
        session_id: &[u8; 16],
        opener: bool,
    ) -> Result<Self, String> {
        pairing::Mailbox::new(&PAIRING, server_url, session_id, opener).map(Self)
    }
}

impl std::ops::Deref for Mailbox {
    type Target = pairing::Mailbox<DesktopStore, fn(&Session, &str)>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

async fn renew() -> Result<(), PairStop> {
    pairing::renew(&PAIRING).await
}

/// The sign-in as it is saved now, if that is still the one `began` was read from. The person may
/// have signed out or in elsewhere meanwhile, and that sign-in isn't for this relay.
fn sign_in_of(began: &Session) -> Result<Session, PairStop> {
    match load_session().map_err(PairStop)? {
        Some(s) if same_account(&s, began) && s.server_url == began.server_url => Ok(s),
        _ => Err(PairStop::new(SIGN_IN_EXPIRED)),
    }
}

/// The access token as it is saved now, if that is still [`sign_in_of`] `began`.
fn bearer_of(began: &Session) -> Result<String, PairStop> {
    sign_in_of(began).map(|s| s.bearer)
}

/// [`renew`], unless the sign-in `began` was read from is gone. Returns its new token.
async fn renew_for(began: &Session) -> Result<String, PairStop> {
    bearer_of(began)?;
    renew().await?;
    bearer_of(began)
}

/// Whether the relay refused the access token, by an error of `http_get_roster`.
fn token_refused(error: &str) -> bool {
    error.starts_with("relay error 401")
}

/// What to say when the relay didn't serve the list.
fn no_list(error: &str) -> PairStop {
    if token_refused(error) {
        return PairStop::new(SIGN_IN_EXPIRED);
    }
    tracing::warn!("pairing: the relay didn't serve the device list: {error}");
    PairStop::new(UNREACHABLE)
}

/// `reanchor_roster` for someone who is waiting: a token that ran out is renewed once, and what
/// went wrong is said in the words of the other requests.
async fn list_to_build_on(session: &mut Session) -> Result<SignedRoster, PairStop> {
    let mut read = read_and_save_list(session).await;
    if matches!(&read, Err(ListNotRead::NoAnswer(e)) if token_refused(e)) {
        session.bearer = renew_for(session).await?;
        read = read_and_save_list(session).await;
    }
    read.map_err(|why| match why {
        ListNotRead::NoAnswer(e) => no_list(&e),
        ListNotRead::Refused(why) => PairStop(why),
    })
}

const ACCOUNT_UNREADABLE: &str = "This device's account details couldn't be read. Sign in again.";

/// Whether the relay lists `pairing: 1` in `GET /sync/info`.
pub(super) async fn relay_offers_pairing(server_url: &str) -> bool {
    pairing_offer(server_url).await == PairingOfferDto::Offered
}

/// Whether a relay offers pairing, for the "Add device" screen (§15.11).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PairingOfferDto {
    Offered,
    /// The relay answered, without pairing: it needs an update.
    NotOffered,
    /// The relay couldn't be reached, so nobody knows.
    Unreachable,
}

/// Asks `/sync/info`. An answer without `pairing` is a relay that needs an update; no answer
/// at all, or a server error, is one that can't be reached right now.
pub(super) async fn pairing_offer(server_url: &str) -> PairingOfferDto {
    let Ok(http) = pair_http() else {
        return PairingOfferDto::Unreachable;
    };
    let Ok(resp) = http
        .get(format!("{}/sync/info", base_url(server_url)))
        .timeout(Duration::from_secs(10))
        .send()
        .await
    else {
        return PairingOfferDto::Unreachable;
    };
    if resp.status().is_server_error() {
        return PairingOfferDto::Unreachable;
    }
    let offered = capped_body(resp, MAX_REPLY_BYTES)
        .await
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("pairing")?.as_u64())
        .is_some_and(|v| v >= 1);
    if offered {
        PairingOfferDto::Offered
    } else {
        PairingOfferDto::NotOffered
    }
}

// ----- T: the device that shows the code -----

/// Where T's side of a pairing is, for the screen.
/// Has no derived `Debug`: it carries the code and the number.
///
/// `rename_all` on an enum renames only the variants, so each field with more than one word
/// is renamed on its own; `wire_tests` pins the JSON the screens read.
#[derive(Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase", tag = "phase")]
pub enum TrustedPairingDto {
    /// Showing the code. `relay` is the address as N will show it.
    Showing {
        code: String,
        relay: String,
        #[serde(rename = "plainHttp")]
        plain_http: bool,
        /// Seconds left of the five minutes.
        #[serde(rename = "secondsLeft")]
        seconds_left: u64,
    },
    /// The new device shows a number; T asks for it.
    Comparing,
    /// The number matched. T makes the identity check, naming this device.
    Checking {
        name: String,
    },
    /// Adding the device to the signed list and sending what it needs.
    Adding {
        name: String,
    },
    /// Added. `finished` once the new device said it is set up; `not_finished` when T stopped
    /// waiting without hearing so (step 13), and then offers Pair again and Remove.
    Added {
        name: String,
        number: String,
        /// The added device's fingerprint, for Remove.
        fingerprint: String,
        finished: bool,
        #[serde(rename = "notFinished")]
        not_finished: bool,
    },
    /// The new device belongs to another account at this relay.
    OtherAccount,
    Stopped {
        reason: String,
    },
}

/// Only the phase, never the code or the number.
impl std::fmt::Debug for TrustedPairingDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Showing { .. } => "Showing",
            Self::Comparing => "Comparing",
            Self::Checking { .. } => "Checking",
            Self::Adding { .. } => "Adding",
            Self::Added { finished: true, .. } => "Added (finished)",
            Self::Added { .. } => "Added",
            Self::OtherAccount => "OtherAccount",
            Self::Stopped { .. } => "Stopped",
        })
    }
}

enum TrustedState {
    Waiting,
    Comparing(TrustedComparing),
    Matched {
        matched: TrustedMatched,
        number: Zeroizing<String>,
    },
    Adding,
    Added,
    Over,
}

struct TrustedSession {
    session_id: [u8; 16],
    mailbox: Mailbox,
    started: Instant,
    code: Zeroizing<String>,
    relay: String,
    plain_http: bool,
    key: Arc<PairingKey>,
    state: TrustedState,
    shown: TrustedPairingDto,
    /// Steps 4 to 7, stopped when Add device closes or a new one starts.
    handshake: Option<tauri::async_runtime::JoinHandle<()>>,
    /// Add device closed while the device was being added: nothing is uploaded after this,
    /// and T ends once the add is over (§15.4).
    closed: Arc<AtomicBool>,
}

static TRUSTED: tokio::sync::Mutex<Option<TrustedSession>> = tokio::sync::Mutex::const_new(None);

/// T can't go on to the grant until what this returns is dropped.
#[cfg(test)]
pub(super) fn hold_trusted() -> impl Send {
    TRUSTED.blocking_lock()
}

impl TrustedSession {
    /// Stops the handshake task and, unless the device was added, ends the session at the
    /// relay. T accepts no message and sends none after this.
    fn end(self) {
        if let Some(h) = &self.handshake {
            h.abort();
        }
        if !matches!(self.state, TrustedState::Added) {
            let mailbox = self.mailbox.clone();
            tauri::async_runtime::spawn(async move { mailbox.cancel().await });
        }
    }

    fn stop(&mut self, why: PairStop) {
        self.state = TrustedState::Over;
        self.shown = TrustedPairingDto::Stopped { reason: why.0 };
        let mailbox = self.mailbox.clone();
        tauri::async_runtime::spawn(async move { mailbox.cancel().await });
    }

    fn dto(&self) -> TrustedPairingDto {
        match &self.shown {
            TrustedPairingDto::Showing { .. } => TrustedPairingDto::Showing {
                code: self.code.to_string(),
                relay: self.relay.clone(),
                plain_http: self.plain_http,
                seconds_left: SESSION_LIMIT
                    .saturating_sub(now().saturating_duration_since(self.started))
                    .as_secs(),
            },
            other => other.clone(),
        }
    }
}

/// The address T puts in its code, in the one accepted form, or what is wrong with it.
pub(super) fn code_address(server_url: &str) -> Result<RelayAddress, String> {
    let address = RelayAddress::from_saved(server_url).map_err(|p| p.to_string())?;
    // The devices of the two-device scenarios (`tests/sync_e2e`) are all on this computer.
    if address.is_this_computer() && !cfg!(feature = "sync-e2e") {
        return Err(
            "Your relay address means this computer, so another computer can't reach it. Use an \
             address that works from your other computer."
                .to_string(),
        );
    }
    Ok(address)
}

fn own_public_key(s: &Session) -> Result<[u8; 32], String> {
    let seed: [u8; 32] = B64
        .decode(s.device_sk_b64.as_bytes())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| "This device's key couldn't be read.".to_string())?;
    Ok(SigningKey::from_bytes(&seed).verifying_key().to_bytes())
}

/// The vault key and the account salt that T sends in M5. Checked when Add device opens, so
/// that nothing is uploaded for a device T then can't finish.
fn shared_secrets(s: &Session) -> Result<(Zeroizing<[u8; 32]>, [u8; 16]), String> {
    let vault_key = Zeroizing::new(s.vault_key().map_err(|_| ACCOUNT_UNREADABLE.to_string())?);
    let salt = s
        .salt_enc_b64
        .as_deref()
        .and_then(|b| B64.decode(b).ok())
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| ACCOUNT_UNREADABLE.to_string())?;
    Ok((vault_key, salt))
}

/// The account key a pairing started with. T signs, uploads and grants with this one only: with a
/// later key, a device that a key change was meant to keep out would be let back in. Has no
/// `Debug`: it holds the key.
struct PairingKey {
    vault_key: Zeroizing<[u8; 32]>,
    epoch: u32,
}

impl PairingKey {
    fn of(s: &Session) -> Result<Self, String> {
        let (vault_key, _) = shared_secrets(s)?;
        Ok(Self {
            vault_key,
            epoch: s.epoch,
        })
    }

    /// Stops the pairing if another command on T has saved another key by now.
    fn still_saved(&self, began: &Session) -> Result<(), PairStop> {
        let now = Self::of(&sign_in_of(began)?).map_err(PairStop)?;
        if now.epoch != self.epoch || *now.vault_key != *self.vault_key {
            return Err(PairStop::new(MAKE_A_NEW_CODE));
        }
        Ok(())
    }
}

/// The list T builds on lists T's own id with T's own key (§15.4 steps 1 and 10).
fn lists_self(roster: &SignedRoster, s: &Session) -> Result<bool, String> {
    let own = B64.encode(own_public_key(s)?);
    Ok(roster
        .devices
        .iter()
        .any(|d| d.client_id == s.client_id && d.ed25519_pub == own))
}

/// Step 1 and 2: open Add device.
pub(super) async fn start_trusted() -> Result<TrustedPairingDto, String> {
    let session = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    let address = code_address(&session.server_url)?;
    start_trusted_at(address).await
}

/// [`start_trusted`] once the address is known to be one another computer can reach.
pub(super) async fn start_trusted_at(address: RelayAddress) -> Result<TrustedPairingDto, String> {
    let mut session = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    if !session.sync_enabled {
        return Err("Turn on sync first.".to_string());
    }
    if !relay_offers_pairing(&session.server_url).await {
        return Err(
            "Your Relay doesn't support pairing yet. Sign in with your password on the \
             new computer instead."
                .to_string(),
        );
    }
    shared_secrets(&session)?;
    let roster = list_to_build_on(&mut session).await.map_err(|e| e.0)?;
    let key = Arc::new(PairingKey::of(&session)?);
    if !lists_self(&roster, &session)? {
        return Err(
            "This device isn't on your signed device list, so it can't add others.".to_string(),
        );
    }

    let waiting =
        TrustedWaiting::start(address.clone()).map_err(|_| MAKE_A_NEW_CODE.to_string())?;
    let session_id = *waiting.code().session_id();
    let mailbox = Mailbox::new(&session.server_url, &session_id, true)?;
    mailbox.open().await.map_err(|e| e.0)?;

    let mut slot = TRUSTED.lock().await;
    if let Some(old) = slot.take() {
        old.end();
    }
    let started = now();
    let pairing = TrustedSession {
        session_id,
        mailbox: mailbox.clone(),
        started,
        code: waiting.code().to_text(),
        relay: address.shown().to_string(),
        plain_http: address.is_plain_http(),
        key,
        state: TrustedState::Waiting,
        shown: TrustedPairingDto::Showing {
            code: String::new(),
            relay: String::new(),
            plain_http: false,
            seconds_left: 0,
        },
        handshake: None,
        closed: Arc::new(AtomicBool::new(false)),
    };
    let dto = pairing.dto();
    *slot = Some(pairing);

    let deadline = started + SESSION_LIMIT;
    let handshake = tauri::async_runtime::spawn(async move {
        let result = trusted_handshake(waiting, &mailbox, &roster, deadline).await;
        let mut slot = TRUSTED.lock().await;
        let Some(current) = slot.as_mut().filter(|t| t.session_id == session_id) else {
            return;
        };
        if !matches!(current.state, TrustedState::Waiting) {
            return;
        }
        match result {
            Ok(comparing) => {
                current.state = TrustedState::Comparing(comparing);
                current.shown = TrustedPairingDto::Comparing;
            }
            Err(why) => current.stop(why),
        }
    });
    if let Some(t) = slot.as_mut() {
        t.handshake = Some(handshake);
    }
    Ok(dto)
}

/// Steps 4 to 7: M1, M2, M3, M4.
async fn trusted_handshake(
    waiting: TrustedWaiting,
    mailbox: &Mailbox,
    roster: &SignedRoster,
    deadline: Instant,
) -> Result<TrustedComparing, PairStop> {
    let m1 = mailbox.read(1, deadline).await?;
    let (m2, greeted) = waiting.read_hello(&m1)?;
    mailbox.write(2, &m2).await?;
    let m3 = mailbox.read(3, deadline).await?;
    let received = greeted.read_device(&m3)?;
    let (client_id, key) = received.identity();
    let claimed = Uuid::from_bytes(*client_id);
    let key = B64.encode(key);
    if roster
        .devices
        .iter()
        .any(|d| d.client_id == claimed && d.ed25519_pub != key)
    {
        return Err(PairStop::new(MAKE_A_NEW_CODE));
    }
    let (m4, comparing) = received.reveal()?;
    mailbox.write(4, &m4).await?;
    Ok(comparing)
}

/// Where T is.
pub(super) async fn trusted_status() -> Option<TrustedPairingDto> {
    let mut slot = TRUSTED.lock().await;
    let t = slot.as_mut()?;
    let live = matches!(
        t.state,
        TrustedState::Waiting | TrustedState::Comparing(_) | TrustedState::Matched { .. }
    );
    if live && now().saturating_duration_since(t.started) >= SESSION_LIMIT {
        t.stop(PairStop::new(TIMED_OUT));
    }
    Some(t.dto())
}

/// Step 9: the number typed on T. Anything that isn't four digits isn't a try.
pub(super) async fn compare_number(typed: &str) -> Result<TrustedPairingDto, String> {
    let digits = TypedDigits::parse(typed).ok_or_else(|| "Type the four digits.".to_string())?;
    let mut slot = TRUSTED.lock().await;
    let t = slot.as_mut().ok_or_else(|| MAKE_A_NEW_CODE.to_string())?;
    let TrustedState::Comparing(comparing) = std::mem::replace(&mut t.state, TrustedState::Over)
    else {
        return Err(MAKE_A_NEW_CODE.to_string());
    };
    if now().saturating_duration_since(t.started) >= SESSION_LIMIT {
        t.stop(PairStop::new(TIMED_OUT));
        return Ok(t.dto());
    }
    match comparing.compare(&digits) {
        Ok(matched) => {
            let name = shown_device_name(&matched.device().name);
            t.state = TrustedState::Matched {
                matched,
                number: Zeroizing::new(typed.trim().to_string()),
            };
            t.shown = TrustedPairingDto::Checking { name };
        }
        Err(e) => t.stop(e.into()),
    }
    Ok(t.dto())
}

/// The session id and device key the identity check is for, while T waits for it.
pub(super) async fn awaiting_identity() -> Option<([u8; 16], [u8; 32], String)> {
    let slot = TRUSTED.lock().await;
    let t = slot.as_ref()?;
    match &t.state {
        TrustedState::Matched { matched, .. } => Some((
            t.session_id,
            matched.device().public_key,
            shown_device_name(&matched.device().name),
        )),
        _ => None,
    }
}

/// The mailbox of the session waiting for the identity check, if it is still that session.
pub(super) async fn trusted_mailbox(session_id: &[u8; 16]) -> Option<Mailbox> {
    let slot = TRUSTED.lock().await;
    slot.as_ref()
        .filter(|t| &t.session_id == session_id)
        .map(|t| t.mailbox.clone())
}

/// Step 10 and 11: add the device, then send the grant or the refusal.
pub(super) async fn add_device(checked: IdentityChecked) -> Result<TrustedPairingDto, String> {
    let (mut matched, number, mailbox, session_id, name, started, closed, key) = {
        let mut slot = TRUSTED.lock().await;
        let t = slot.as_mut().ok_or_else(|| MAKE_A_NEW_CODE.to_string())?;
        let TrustedState::Matched { matched, .. } = &t.state else {
            return Err(MAKE_A_NEW_CODE.to_string());
        };
        if *checked.session_id() != t.session_id
            || *checked.device_key() != matched.device().public_key
        {
            return Err(MAKE_A_NEW_CODE.to_string());
        }
        let TrustedState::Matched { matched, number } =
            std::mem::replace(&mut t.state, TrustedState::Adding)
        else {
            unreachable!()
        };
        let name = shown_device_name(&matched.device().name);
        t.shown = TrustedPairingDto::Adding { name: name.clone() };
        (
            matched,
            number,
            t.mailbox.clone(),
            t.session_id,
            name,
            t.started,
            t.closed.clone(),
            t.key.clone(),
        )
    };

    let deadline = started + SESSION_LIMIT;
    let outcome = match enrol(&mut matched, &session_id, &key, deadline, &closed).await {
        Ok(enrolled) => Ok((enrolled, key)),
        Err(why) => Err(why),
    };
    let shown = send_outcome(outcome, matched, number, mailbox, session_id, name, &closed).await;
    if closed.load(Ordering::SeqCst) {
        // Add device closed meanwhile: T ends now that the add is over.
        let mut slot = TRUSTED.lock().await;
        if slot.as_ref().is_some_and(|t| t.session_id == session_id) {
            if let Some(t) = slot.take() {
                if matches!(t.shown, TrustedPairingDto::OtherAccount) {
                    // The session stays open so the new device can read the refusal, as when
                    // Add device stays open. The relay ends it at its limit.
                    if let Some(h) = &t.handshake {
                        h.abort();
                    }
                } else {
                    t.end();
                }
            }
        }
    }
    shown
}

/// Step 11: the grant once the relay has the new list, or the refusal. Every way out leaves T
/// added or stopped, never adding.
async fn send_outcome(
    outcome: Result<(Enrolled, Arc<PairingKey>), PairStop>,
    matched: TrustedMatched,
    number: Zeroizing<String>,
    mailbox: Mailbox,
    session_id: [u8; 16],
    name: String,
    closed: &AtomicBool,
) -> Result<TrustedPairingDto, String> {
    let mut slot = TRUSTED.lock().await;
    let Some(t) = slot.as_mut().filter(|t| t.session_id == session_id) else {
        return Err(MAKE_A_NEW_CODE.to_string());
    };
    match outcome {
        Ok((Enrolled::Accepted(found), key)) => {
            let (accepted, session) = *found;
            // The number is only shown beside the device: a store that can't keep it doesn't
            // stop the grant.
            if let Err(e) = remember_paired_number(&session, &accepted, &number) {
                tracing::warn!(error = %e, "pairing: the number for the added device wasn't kept");
            }
            let fingerprint = sha256_fingerprint(&accepted.public_key);
            let secrets = shared_secrets(&session).map_err(PairStop);
            let salt = match key.still_saved(&session).and(secrets) {
                Ok((_, salt)) => salt,
                Err(why) => {
                    t.stop(why);
                    return Ok(t.dto());
                }
            };
            let account = AccountToShare {
                email: &session.email,
                vault_key: &key.vault_key,
                vault_key_epoch: key.epoch,
                salt_enc: salt,
            };
            let (m5, granted) = match matched.grant(&accepted, &account) {
                Ok(sent) => sent,
                Err(e) => {
                    t.stop(e.into());
                    return Ok(t.dto());
                }
            };
            drop(slot);
            let sent = mailbox.write(5, &m5).await;
            let mut slot = TRUSTED.lock().await;
            let Some(t) = slot.as_mut().filter(|t| t.session_id == session_id) else {
                return Err(MAKE_A_NEW_CODE.to_string());
            };
            if let Err(why) = sent {
                t.stop(why);
                return Ok(t.dto());
            }
            t.state = TrustedState::Added;
            t.shown = TrustedPairingDto::Added {
                name,
                number: number.to_string(),
                fingerprint,
                finished: false,
                not_finished: false,
            };
            let dto = t.dto();
            drop(slot);
            // A closed Add device doesn't wait for M6: T's keys go now.
            if !closed.load(Ordering::SeqCst) {
                tauri::async_runtime::spawn(wait_for_done(granted, mailbox, session_id));
            }
            Ok(dto)
        }
        Ok((Enrolled::OtherAccount, _)) => {
            let refusal = matched.refuse(Refusal::OtherAccount);
            drop(slot);
            if let Ok(m) = refusal {
                let _ = mailbox.write(5, &m).await;
            }
            let mut slot = TRUSTED.lock().await;
            let t = slot.as_mut().ok_or_else(|| MAKE_A_NEW_CODE.to_string())?;
            t.state = TrustedState::Over;
            t.shown = TrustedPairingDto::OtherAccount;
            // The session stays open so the new device can read the refusal, as it would the
            // grant. The relay ends it at its limit.
            Ok(t.dto())
        }
        Err(why) => {
            t.stop(why);
            Ok(t.dto())
        }
    }
}

/// Step 13: M6 says the new device is set up. T's keys go when this ends.
async fn wait_for_done(granted: TrustedGranted, mailbox: Mailbox, session_id: [u8; 16]) {
    let read = mailbox.read(6, now() + SESSION_LIMIT).await;
    let done = read.ok().is_some_and(|m6| granted.read_done(&m6).is_ok());
    let mut slot = TRUSTED.lock().await;
    if let Some(t) = slot.as_mut().filter(|t| t.session_id == session_id) {
        if let TrustedPairingDto::Added {
            finished,
            not_finished,
            ..
        } = &mut t.shown
        {
            *finished = done;
            *not_finished = !done;
        }
    }
}

/// Close Add device: T erases its keys, and the relay ends the session (§15.4). While the
/// device is being added, nothing more is uploaded; if the relay already has the new list,
/// T still sends M5 so the device isn't listed without its keys, and then ends.
pub(super) async fn cancel_trusted() {
    let mut slot = TRUSTED.lock().await;
    if let Some(t) = slot
        .as_ref()
        .filter(|t| matches!(t.state, TrustedState::Adding))
    {
        t.closed.store(true, Ordering::SeqCst);
        return;
    }
    if let Some(t) = slot.take() {
        drop(slot);
        t.end();
    }
}

/// Between reads of the list after an upload's answer was unclear. What lost the answer often
/// loses the first read too.
const CHECK_PAUSES: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// The relay's list, to see whether an upload arrived. The first read always happens; it is
/// repeated only while the pairing has time left, Add device is open and T has the same key. A token
/// that ran out, also during the pauses, is renewed once.
async fn list_after_upload(
    session: &mut Session,
    key: &PairingKey,
    deadline: Instant,
    closed: &AtomicBool,
) -> Result<RosterFetchResponse, PairStop> {
    let mut read = http_get_roster(session).await;
    let mut renewed = read.as_ref().is_err_and(|e| token_refused(e));
    if renewed {
        session.bearer = renew_for(session).await?;
        read = http_get_roster(session).await;
    }
    key.still_saved(session)?;
    for pause in CHECK_PAUSES {
        let stop = || closed.load(Ordering::SeqCst) || now() >= deadline;
        if read.is_ok() || stop() {
            break;
        }
        tokio::time::sleep(pause).await;
        if stop() {
            break;
        }
        let left = deadline.saturating_duration_since(now());
        match tokio::time::timeout(left, http_get_roster(session)).await {
            Ok(again) => read = again,
            Err(_) => break,
        }
        if !renewed && read.as_ref().is_err_and(|e| token_refused(e)) {
            renewed = true;
            session.bearer = renew_for(session).await?;
            read = http_get_roster(session).await;
        }
        key.still_saved(session)?;
    }
    read.map_err(|e| no_list(&e))
}

enum Enrolled {
    Accepted(Box<(AcceptedRoster, Session)>),
    OtherAccount,
}

const REMOVED_MEANWHILE: &str =
    "That device was removed from your account while pairing. Make a new code to add it again.";

/// A list T signed and sent in this pairing. If its answer was lost, the relay may store it later
/// all the same.
#[derive(Clone)]
pub(super) struct SentList {
    pub roster: SignedRoster,
    pub signature: [u8; 64],
    pub digest: [u8; 32],
    pub fingerprint: String,
}

/// The list the relay serves, if it is one of `sent`. It is verified like any other, and it has
/// to be that very list: the same signature over the same signed bytes. It has the device whose
/// number was compared, once and under its key, and still lists T itself. What it returns is the
/// list as it was read, not as it was sent.
pub(super) fn arrived(
    sent: &[SentList],
    served: &RosterFetchResponse,
    session: &Session,
    vault_key: &[u8; 32],
    device: &pc::PairedDevice,
) -> Option<SentList> {
    let (roster, fingerprint) = verify_roster_signed(
        Some(&served.device_list),
        Some(&served.signature),
        vault_key,
    )
    .ok()?;
    check_relay_counter_matches_signed(served.counter, roster.counter).ok()?;
    // T has checked a newer list since it sent this one, so the relay is serving an old one.
    if (roster.counter as i64) < session.roster_counter {
        return None;
    }
    let digest: [u8; 32] =
        <sha2::Sha256 as sha2::Digest>::digest(roster::canonical_bytes(&roster).ok()?).into();
    let ours = sent
        .iter()
        .find(|list| served.signature == B64.encode(list.signature) && digest == list.digest)?;
    let (id, key) = (
        Uuid::from_bytes(device.client_id),
        B64.encode(device.public_key),
    );
    let mut entries = roster
        .devices
        .iter()
        .filter(|d| d.client_id == id || d.ed25519_pub == key);
    let entry = entries.next()?;
    if entries.next().is_some() || entry.client_id != id || entry.ed25519_pub != key {
        return None;
    }
    if !lists_self(&roster, session).ok()? {
        return None;
    }
    Some(SentList {
        roster,
        signature: ours.signature,
        digest,
        fingerprint,
    })
}

/// Step 10: build on the verified list, add the device, sign, and upload with the enrolment.
///
/// It uploads at most twice. Once an answer was unclear, any answer but yes is checked against
/// the relay's list: an earlier upload may have arrived meanwhile, which makes the relay refuse
/// the later one. Then the pairing goes on with the upload that arrived.
async fn enrol(
    matched: &mut TrustedMatched,
    session_id: &[u8; 16],
    key: &PairingKey,
    deadline: Instant,
    closed: &AtomicBool,
) -> Result<Enrolled, PairStop> {
    let mut session = load_session()
        .map_err(PairStop)?
        .ok_or_else(|| PairStop::new(SIGN_IN_EXPIRED))?;
    let seed: Zeroizing<[u8; 32]> = Zeroizing::new(
        B64.decode(session.device_sk_b64.as_bytes())
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| PairStop::new("This device's key couldn't be read."))?,
    );
    let device = matched.device().clone();
    let new_id = Uuid::from_bytes(device.client_id);
    let new_key = B64.encode(device.public_key);
    let mut first_list: Option<SignedRoster> = None;
    let mut sent: Vec<SentList> = Vec::new();
    let mut unclear = false;
    let mut tries = 0;
    loop {
        tries += 1;
        let read = list_to_build_on(&mut session).await;
        // Before the read's own error, which wouldn't say to make a new code.
        key.still_saved(&session)?;
        let base = read?;
        if !lists_self(&base, &session).map_err(PairStop)? {
            return Err(PairStop::new(
                "This device isn't on your signed device list any more, so it can't add others.",
            ));
        }
        if base.tenant_id != session.tenant_id && !(base.counter == 0 && base.tenant_id.is_nil()) {
            return Err(PairStop::new(MAKE_A_NEW_CODE));
        }
        if base.vault_key_epoch != key.epoch {
            return Err(PairStop::new(MAKE_A_NEW_CODE));
        }
        // On a retry: N on the first list we built on, and now missing or with another key,
        // means someone removed it meanwhile.
        let listed = base.devices.iter().find(|d| d.client_id == new_id);
        if listed.is_some_and(|d| d.ed25519_pub != new_key) {
            return Err(PairStop::new(MAKE_A_NEW_CODE));
        }
        if let Some(first) = &first_list {
            let was = first.devices.iter().any(|d| d.client_id == new_id);
            if was && listed.is_none() {
                return Err(PairStop::new(REMOVED_MEANWHILE));
            }
        } else {
            first_list = Some(base.clone());
        }

        let mut devices = base.devices.clone();
        match devices.iter_mut().find(|d| d.client_id == new_id) {
            Some(entry) => entry.label = device.name.clone(),
            None => devices.push(RosterDeviceEntry {
                client_id: new_id,
                ed25519_pub: new_key.clone(),
                label: device.name.clone(),
                added_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            }),
        }
        let roster = SignedRoster {
            version: 1,
            tenant_id: session.tenant_id,
            vault_key_epoch: key.epoch,
            counter: base.counter + 1,
            devices,
        };
        let canonical = roster::canonical_bytes(&roster).map_err(PairStop)?;
        let signature = yapstack_crypto::sign::sign_roster(&key.vault_key, &canonical);
        let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(&canonical).into();
        let proof = matched.enrol_proof(
            &seed,
            session.client_id.as_bytes(),
            session.tenant_id.as_bytes(),
            &digest,
            &signature,
        );
        let fingerprint = sha256_fingerprint(&canonical);
        let body = serde_json::json!({
            "device_list": roster,
            "signature": B64.encode(signature),
            "counter": roster.counter as i64,
            "vault_key_epoch": roster.vault_key_epoch as i64,
            "active_devices": roster.devices.iter().map(|d| d.client_id).collect::<Vec<_>>(),
            "revoked_devices": Vec::<Uuid>::new(),
            "paired_device": {
                "client_id": new_id,
                "ed25519_pub": new_key,
                "label": device.name,
                "platform": device.platform,
            },
            "pair_session": hex(session_id),
            "pair_handshake": B64.encode(matched.handshake_hash()),
            "enrol_proof": B64.encode(proof),
        });
        // The five minutes also bound the upload: the relay must not get an enrolment the
        // person stopped waiting for.
        if now() >= deadline {
            return Err(PairStop::new(TIMED_OUT));
        }
        // Nor one for an Add device that was closed.
        if closed.load(Ordering::SeqCst) {
            return Err(PairStop::new(MAKE_A_NEW_CODE));
        }
        let answer = put_paired_roster(&session, &body).await;
        // The upload may have renewed the access token.
        session.bearer = bearer_of(&session)?;
        sent.push(SentList {
            roster,
            signature,
            digest,
            fingerprint,
        });
        unclear |= matches!(answer, Err(Upload::Unclear(_)));
        let stored = if answer.is_ok() {
            sent.last().cloned()
        } else if unclear {
            match list_after_upload(&mut session, key, deadline, closed).await {
                Ok(served) => arrived(&sent, &served, &session, &key.vault_key, &device),
                Err(why) if matches!(answer, Err(Upload::Unclear(_))) => return Err(why),
                Err(_) => None,
            }
        } else {
            None
        };
        if let Some(list) = stored {
            if list.signature != signature {
                // `grant` takes only the list the last proof was made for, and that is a later one.
                // `arrived` has just found that the relay stored this list, so its proof is made
                // again for `grant` to compare with. The relay has the first one: this one isn't
                // sent, kept or logged.
                let _ = matched.enrol_proof(
                    &seed,
                    session.client_id.as_bytes(),
                    session.tenant_id.as_bytes(),
                    &list.digest,
                    &list.signature,
                );
            }
            save_uploaded_list(&mut session, &list.roster, &list.fingerprint).map_err(PairStop)?;
            // It says yes too if the key changed, and `session` then has the new one.
            key.still_saved(&session)?;
            let accepted = accepted_from(&list.roster, new_id, list.signature)?;
            return Ok(Enrolled::Accepted(Box::new((accepted, session))));
        }
        match answer {
            Err(Upload::Changed | Upload::Unclear(_)) if tries < 2 => continue,
            Err(Upload::OtherAccount) => return Ok(Enrolled::OtherAccount),
            Err(Upload::Refused(why) | Upload::Unclear(why)) => return Err(why),
            Ok(()) | Err(Upload::Changed) => return Err(PairStop::new(MAKE_A_NEW_CODE)),
        }
    }
}

/// N's entry read from the accepted list itself, never copied from what N said.
pub(super) fn accepted_from(
    roster: &SignedRoster,
    id: Uuid,
    roster_signature: [u8; 64],
) -> Result<AcceptedRoster, PairStop> {
    let entry = roster
        .devices
        .iter()
        .find(|d| d.client_id == id)
        .ok_or_else(|| PairStop::new(MAKE_A_NEW_CODE))?;
    let public_key: [u8; 32] = B64
        .decode(entry.ed25519_pub.as_bytes())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| PairStop::new(MAKE_A_NEW_CODE))?;
    Ok(AcceptedRoster {
        client_id: *entry.client_id.as_bytes(),
        public_key,
        roster_signature,
    })
}

pub(super) enum Upload {
    /// The list changed since T read it.
    Changed,
    OtherAccount,
    /// The relay may have stored it all the same. What to say if it didn't.
    Unclear(PairStop),
    Refused(PairStop),
}

pub(super) async fn put_paired_roster(
    session: &Session,
    body: &serde_json::Value,
) -> Result<(), Upload> {
    let http = pair_http().map_err(|e| Upload::Refused(PairStop(e)))?;
    let send = || async {
        let bearer = bearer_of(session).map_err(Upload::Refused)?;
        http.put(format!("{}/devices/roster", base_url(&session.server_url)))
            .bearer_auth(bearer)
            .json(body)
            .send()
            .await
            .map_err(|_| Upload::Unclear(PairStop::new(UNREACHABLE)))
    };
    let mut resp = send().await?;
    // A token that ran out is renewed once, and the same upload sent again (§15.8).
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        renew_for(session).await.map_err(Upload::Refused)?;
        resp = send().await?;
    }
    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    let text = capped_body(resp, MAX_REPLY_BYTES)
        .await
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let code = relay_said(status, &text);
    Err(match (status.as_u16(), code.as_str()) {
        (409, "device_other_account") => Upload::OtherAccount,
        (409, "pair_device_removed") => Upload::Refused(PairStop::new(REMOVED_MEANWHILE)),
        (409, "pair_session_ended") => Upload::Refused(PairStop::new(TIMED_OUT)),
        (409, "device_key_mismatch") => Upload::Refused(PairStop::new(MAKE_A_NEW_CODE)),
        (409, _) => Upload::Changed,
        (401, _) => Upload::Refused(PairStop::new(SIGN_IN_EXPIRED)),
        _ => {
            tracing::warn!(code = %code, "pairing: the relay refused the new device list");
            let why = PairStop::new("Your Relay refused to add the device. Try again later.");
            // Any 5xx may come from a proxy in front of the relay, which got no reply itself.
            if status.is_server_error() {
                Upload::Unclear(why)
            } else {
                Upload::Refused(why)
            }
        }
    })
}

/// T keeps the number with the device it paired, to show beside it (§15.4 step 11).
const PAIRED_NUMBERS: &str = "paired-numbers-v1:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct PairedNumber {
    pub fingerprint: String,
    pub number: String,
}

fn paired_numbers_entry(s: &Session) -> String {
    let anchor = anchor_account_name(&s.server_url, &s.email);
    format!(
        "{PAIRED_NUMBERS}{}",
        anchor
            .strip_prefix(KEYCHAIN_ACCOUNT_ANCHOR_PREFIX)
            .unwrap_or(&anchor)
    )
}

pub(super) fn paired_numbers(s: &Session) -> Vec<PairedNumber> {
    store_get(&paired_numbers_entry(s))
        .ok()
        .flatten()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

fn remember_paired_number(
    s: &Session,
    accepted: &AcceptedRoster,
    number: &str,
) -> Result<(), String> {
    let fingerprint = sha256_fingerprint(&accepted.public_key);
    let mut numbers = paired_numbers(s);
    numbers.retain(|n| n.fingerprint != fingerprint);
    numbers.push(PairedNumber {
        fingerprint,
        number: number.to_string(),
    });
    store_set(&paired_numbers_entry(s), &paired_numbers_json(numbers)?)
}

/// A Windows credential holds at most 2,560 bytes, and the store writes UTF-16.
const PAIRED_NUMBERS_MAX_BYTES: usize = 2560;

/// The numbers as saved: the most recent ones that fit in one credential, the oldest dropped.
pub(super) fn paired_numbers_json(mut numbers: Vec<PairedNumber>) -> Result<String, String> {
    loop {
        let json = serde_json::to_string(&numbers).map_err(|e| e.to_string())?;
        if numbers.is_empty() || json.encode_utf16().count() * 2 <= PAIRED_NUMBERS_MAX_BYTES {
            return Ok(json);
        }
        numbers.remove(0);
    }
}

// ----- N: the device that reads the code -----

pub use yapstack_sync_client::new_device::NewPairingDto;
pub(super) use yapstack_sync_client::new_device::{cancel_new, new_status};
#[cfg(test)]
pub(super) use yapstack_sync_client::pairing::PairingIdentity;
#[cfg(test)]
pub(super) use yapstack_sync_client::pairing_new::{
    begin_new, check_against_grant, forget_new, Flow, PairFinished, ENDED, END_AT,
};

pub(super) fn start_as_new_device() -> Result<(), String> {
    new_device::start_as_new_device(&DesktopStore)
}

#[cfg(test)]
pub(super) fn forget_pairing_identity() {
    pairing::unchecked::forget_pairing_identity(&DesktopStore)
}

pub(super) async fn read_code(text: &str) -> Result<NewPairingDto, String> {
    new_device::read_code(&PAIRING, text).await
}

pub(super) async fn accept_relay() -> Result<NewPairingDto, String> {
    new_device::accept_relay(&PAIRING).await
}

#[cfg(test)]
pub(super) fn remember_session(session_id: &[u8; 16]) -> Result<(), String> {
    pairing_new::remember_session(&DesktopStore, session_id)
}

#[cfg(test)]
pub(super) async fn new_flow(
    code: pc::PairingCode,
    mailbox: &Mailbox,
    deadline: Instant,
    session_id: [u8; 16],
    identity: PairingIdentity,
    label: String,
    cancelled: Arc<AtomicBool>,
) -> Result<Flow, PairStop> {
    pairing_new::new_flow(
        &PAIRING, code, mailbox, deadline, session_id, identity, label, cancelled,
    )
    .await
}

#[cfg(test)]
pub(super) async fn forget_pairings() {
    *TRUSTED.lock().await = None;
    forget_new().await;
    let _ = delete_staged();
}
