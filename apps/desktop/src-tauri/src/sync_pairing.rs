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
use super::pairing_staged::{
    apply_start_rules, has_staged, stage, unix_now, StageRefused, StagedQuestionDto, StagedRecord,
};
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use yapstack_common::auth::RosterFetchResponse;
use yapstack_crypto::pairing::{
    self as pc, AcceptedRoster, AccountToShare, GrantReply, NewShowing, PairError, PairingCode,
    Refusal, RelayAddress, TrustedComparing, TrustedGranted, TrustedMatched, TrustedWaiting,
    TypedDigits,
};
use zeroize::Zeroizing;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ----- The relay -----

/// Every `/pair/` request names the session here, so proxy access logs don't collect it.
const PAIR_SESSION_HEADER: &str = "x-yapstack-pair-session";

/// Each side's limit, from the moment the code is made or read.
pub(super) const SESSION_LIMIT: Duration = Duration::from_secs(5 * 60);

/// The longest a mailbox read waits at the relay, plus room for the network.
const READ_WAIT: Duration = Duration::from_secs(35);

/// A request that failed on the way is sent again with the same bytes, at most this often.
const SEND_TRIES: usize = 3;

/// Pairing requests follow no redirect (§15.3): one could take a token to another address than
/// the one shown.
pub(super) fn pair_http() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(READ_WAIT)
        .build()
        .map_err(|e| e.to_string())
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

/// The clock pairing's time limits use. Tests move it forward.
pub(super) fn now() -> Instant {
    #[cfg(test)]
    {
        Instant::now() + Duration::from_secs(SKEW.load(std::sync::atomic::Ordering::SeqCst))
    }
    #[cfg(not(test))]
    {
        Instant::now()
    }
}

/// How far tests moved the clock; nothing outside tests.
pub(super) fn clock_skew() -> Duration {
    #[cfg(test)]
    {
        Duration::from_secs(SKEW.load(std::sync::atomic::Ordering::SeqCst))
    }
    #[cfg(not(test))]
    {
        Duration::ZERO
    }
}

#[cfg(test)]
static SKEW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Moves pairing's clock forward, for tests of the time limits.
#[cfg(test)]
pub(super) fn skew_clock(by: Duration) {
    SKEW.store(by.as_secs(), std::sync::atomic::Ordering::SeqCst);
}

/// The longest answer read from `/sync/info`, a roster upload or `/auth/pair/finish`.
pub(super) const MAX_REPLY_BYTES: usize = 1024 * 1024;

/// A reply's body, refused past `max` bytes whether or not it says its length.
pub(super) async fn capped_body(mut resp: reqwest::Response, max: usize) -> Option<Vec<u8>> {
    if resp.content_length().is_some_and(|n| n > max as u64) {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if body.len() + chunk.len() > max {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

/// The relay's answer to the account password.
pub(super) enum PasswordAnswer {
    Wrap(Vec<u8>),
    Wrong,
    Stop(String),
}

/// What ended a pairing, in words for the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PairStop(pub String);

impl PairStop {
    fn new(said: &str) -> Self {
        Self(said.to_string())
    }
}

/// T makes the codes. N says [`NEW_CODE_THERE`] and [`TIMED_OUT_THERE`].
pub(super) const MAKE_A_NEW_CODE: &str = "Pairing stopped. Make a new code.";
const TIMED_OUT: &str = "Pairing took too long. Make a new code.";
const ACCOUNT_UNREADABLE: &str =
    "This device's account details couldn't be read. Sign out of sync and sign in again.";

/// In T's words. N has [`stopped_on_n`].
impl From<PairError> for PairStop {
    fn from(e: PairError) -> Self {
        match e {
            PairError::WrongDigits => {
                Self::new("The number didn't match, so pairing stopped. Make a new code.")
            }
            _ => Self::new(MAKE_A_NEW_CODE),
        }
    }
}

/// Why a request of T's got no answer.
enum NoAnswer {
    /// It, or its reply, was lost on the way.
    Lost,
    /// T's sign-in couldn't be read or renewed, and this says why.
    SignIn(PairStop),
}

impl From<NoAnswer> for PairStop {
    fn from(why: NoAnswer) -> Self {
        match why {
            NoAnswer::Lost => Self::new(UNREACHABLE),
            NoAnswer::SignIn(why) => why,
        }
    }
}

fn relay_said(status: reqwest::StatusCode, body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("code")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| status.as_u16().to_string())
}

/// Renews T's access token, or says why that failed.
async fn renew() -> Result<(), PairStop> {
    match refresh_access_token().await {
        Ok(_) => Ok(()),
        Err(failure) => Err(PairStop(sign_in::not_renewed(failure))),
    }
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

/// One pairing session at the relay.
#[derive(Clone)]
pub(super) struct Mailbox {
    http: reqwest::Client,
    base: String,
    session: String,
    /// T's slots need its access token, read from the session for every request because the
    /// sync loop renews it. N's slots need none.
    opener: bool,
}

impl Mailbox {
    pub(super) fn new(
        server_url: &str,
        session_id: &[u8; 16],
        opener: bool,
    ) -> Result<Self, String> {
        Ok(Self {
            http: pair_http()?,
            base: base_url(server_url),
            session: hex(session_id),
            opener,
        })
    }

    fn stopped(&self) -> PairStop {
        PairStop::new(if self.opener {
            MAKE_A_NEW_CODE
        } else {
            NEW_CODE_THERE
        })
    }

    fn timed_out(&self) -> PairStop {
        PairStop::new(if self.opener {
            TIMED_OUT
        } else {
            TIMED_OUT_THERE
        })
    }

    /// The error is that the sign-in can't be read, or that it is another one by now: T waits for
    /// the last message for up to five minutes, and may sign out and in elsewhere meanwhile. Then
    /// nothing is sent, and that sign-in isn't renewed.
    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, PairStop> {
        let req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .header(PAIR_SESSION_HEADER, &self.session);
        if !self.opener {
            return Ok(req);
        }
        match load_session().map_err(PairStop)? {
            Some(s) if base_url(&s.server_url) == self.base => Ok(req.bearer_auth(s.bearer)),
            Some(_) => Err(PairStop::new(SIGN_IN_EXPIRED)),
            None => Ok(req),
        }
    }

    /// Sends what `make` builds. If T's access token ran out, renews it once and sends the same
    /// request again (§15.8).
    async fn send_renewing(
        &self,
        make: impl Fn() -> Result<reqwest::RequestBuilder, PairStop>,
    ) -> Result<reqwest::Response, NoAnswer> {
        let send = || async {
            let sent = make().map_err(NoAnswer::SignIn)?.send().await;
            sent.map_err(|_| NoAnswer::Lost)
        };
        let resp = send().await?;
        if self.opener && resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            renew().await.map_err(NoAnswer::SignIn)?;
            return send().await;
        }
        Ok(resp)
    }

    /// `POST /pair/session`: T opens the session its code names.
    pub(super) async fn open(&self) -> Result<(), PairStop> {
        let resp = self
            .send_renewing(|| self.request(reqwest::Method::POST, "/pair/session"))
            .await?;
        if resp.status().is_success() {
            return Ok(());
        }
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        Err(match status.as_u16() {
            401 => PairStop::new(SIGN_IN_EXPIRED),
            429 => PairStop::new("Too many pairing attempts. Wait a few minutes and try again."),
            _ => {
                tracing::warn!(
                    code = %relay_said(status, &body),
                    "pairing: the relay refused to open the session"
                );
                PairStop::new("Your Relay refused to start pairing. Try again later.")
            }
        })
    }

    /// `POST /pair/password`: the relay checks the account password typed on T and returns
    /// the password wrap (§15.8). A wrong password is 403 `wrong_password`; a 401 is T's
    /// access token, renewed once like every other request T makes.
    pub(super) async fn password_wrap(&self, auth_key_b64: &str) -> PasswordAnswer {
        let body = serde_json::json!({ "auth_key": auth_key_b64 });
        let sent = self
            .send_renewing(|| {
                let req = self.request(reqwest::Method::POST, "/pair/password")?;
                Ok(req.json(&body))
            })
            .await;
        let resp = match sent {
            Ok(resp) => resp,
            Err(why) => return PasswordAnswer::Stop(PairStop::from(why).0),
        };
        match resp.status().as_u16() {
            200 => {}
            401 => return PasswordAnswer::Stop(SIGN_IN_EXPIRED.to_string()),
            403 => {
                let status = resp.status();
                let said = capped_body(resp, MAX_REPLY_BYTES)
                    .await
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default();
                let code = serde_json::from_str::<serde_json::Value>(&said)
                    .ok()
                    .and_then(|v| v["code"].as_str().map(str::to_string));
                if code.as_deref() == Some("wrong_password") {
                    return PasswordAnswer::Wrong;
                }
                tracing::warn!(
                    code = %relay_said(status, &said),
                    "pairing: the relay refused the password check"
                );
                return PasswordAnswer::Stop(
                    "Your Relay refused the password check. Try again later.".to_string(),
                );
            }
            429 => {
                return PasswordAnswer::Stop(
                    "Too many tries. Wait a few minutes and try again.".to_string(),
                )
            }
            404 => return PasswordAnswer::Stop(MAKE_A_NEW_CODE.to_string()),
            _ => return PasswordAnswer::Stop(UNREACHABLE.to_string()),
        }
        let wrap = capped_body(resp, MAX_REPLY_BYTES)
            .await
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| {
                B64.decode(v["wrapped_vault_key_password"].as_str()?.as_bytes())
                    .ok()
            });
        match wrap {
            Some(wrap) => PasswordAnswer::Wrap(wrap),
            None => PasswordAnswer::Stop(UNREACHABLE.to_string()),
        }
    }

    /// `DELETE /pair/session`. Nothing to do if it fails: the relay ends it at its own limit.
    pub(super) async fn cancel(&self) {
        if let Ok(req) = self.request(reqwest::Method::DELETE, "/pair/session") {
            let _ = req.timeout(Duration::from_secs(10)).send().await;
        }
    }

    /// `PUT /pair/message?slot=`. A lost reply is retried with the same bytes, which the relay
    /// counts once.
    pub(super) async fn write(&self, slot: u8, message: &[u8]) -> Result<(), PairStop> {
        for _ in 0..SEND_TRIES {
            let sent = self
                .send_renewing(|| {
                    let path = format!("/pair/message?slot={slot}");
                    Ok(self
                        .request(reqwest::Method::PUT, &path)?
                        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                        .body(message.to_vec()))
                })
                .await;
            match sent {
                Ok(resp) if resp.status().is_success() => return Ok(()),
                Ok(_) => return Err(self.stopped()),
                Err(NoAnswer::Lost) => continue,
                Err(NoAnswer::SignIn(why)) => return Err(why),
            }
        }
        Err(PairStop::new(UNREACHABLE))
    }

    /// `GET /pair/message?slot=`, asked again until the message is there or `deadline` passes.
    /// Stops reading a reply at [`pc::MAX_MESSAGE_BYTES`].
    pub(super) async fn read(&self, slot: u8, deadline: Instant) -> Result<Vec<u8>, PairStop> {
        let mut failures = 0;
        loop {
            if now() >= deadline {
                return Err(self.timed_out());
            }
            let sent = self
                .request(reqwest::Method::GET, &format!("/pair/message?slot={slot}"))?
                .send()
                .await;
            let mut resp = match sent {
                Ok(resp) => resp,
                Err(_) if failures < SEND_TRIES => {
                    failures += 1;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
                Err(_) => return Err(PairStop::new(UNREACHABLE)),
            };
            match resp.status().as_u16() {
                // The relay holds a read for up to 25 seconds; this only spaces out a relay
                // that answers at once.
                204 => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
                200 => {}
                _ => return Err(self.stopped()),
            }
            if resp
                .content_length()
                .is_some_and(|n| n > pc::MAX_MESSAGE_BYTES as u64)
            {
                return Err(self.stopped());
            }
            let mut message = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|_| PairStop::new(UNREACHABLE))? {
                if message.len() + chunk.len() > pc::MAX_MESSAGE_BYTES {
                    return Err(self.stopped());
                }
                message.extend_from_slice(&chunk);
            }
            return Ok(message);
        }
    }
}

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

// ----- The device's name -----

/// The control and direction characters a device name loses (§15.4, "The device's name").
fn is_direction_or_control(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Characters that show nothing.
fn is_invisible(c: char) -> bool {
    c.is_whitespace()
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
            | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}'
            | '\u{FFA0}' | '\u{FFF0}'..='\u{FFF8}' | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E0FFF}')
}

/// How a paired or waiting device's name is shown, on both devices: the same characters
/// removed, and "Unnamed device" when nothing visible is left.
pub(super) fn shown_device_name(label: &str) -> String {
    let kept: String = label
        .chars()
        .filter(|c| !is_direction_or_control(*c))
        .collect();
    if kept.chars().all(is_invisible) {
        return "Unnamed device".to_string();
    }
    kept
}

// ----- Used codes -----

const USED_SESSIONS: &str = "pair-used-sessions-v1";
const USED_KEPT: Duration = Duration::from_secs(60 * 60);

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn used_sessions() -> Vec<(String, u64)> {
    let now = now_secs();
    store_get(USED_SESSIONS)
        .ok()
        .flatten()
        .and_then(|json| serde_json::from_str::<Vec<(String, u64)>>(&json).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, at)| now.saturating_sub(*at) < USED_KEPT.as_secs())
        .collect()
}

/// N refuses a session id it used in the last hour, across restarts (§15.4).
pub(super) fn session_was_used(session_id: &[u8; 16]) -> bool {
    let id = hex(session_id);
    used_sessions().iter().any(|(used, _)| *used == id)
}

/// Remembered before N sends anything for it.
pub(super) fn remember_session(session_id: &[u8; 16]) -> Result<(), String> {
    let mut used = used_sessions();
    used.push((hex(session_id), now_secs()));
    store_set(
        USED_SESSIONS,
        &serde_json::to_string(&used).map_err(|e| e.to_string())?,
    )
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

/// Only the phase, never the number.
impl std::fmt::Debug for NewPairingDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Read { .. } => "Read",
            Self::Connecting => "Connecting",
            Self::Showing { .. } => "Showing",
            Self::Joined { .. } => "Joined",
            Self::KnowsAnotherAccount { .. } => "KnowsAnotherAccount",
            Self::OtherAccount { .. } => "OtherAccount",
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
    if address.is_this_computer() {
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
/// that ran out is renewed once.
async fn list_after_upload(
    session: &mut Session,
    key: &PairingKey,
    deadline: Instant,
    closed: &AtomicBool,
) -> Result<RosterFetchResponse, PairStop> {
    let mut read = http_get_roster(session).await;
    if read.as_ref().is_err_and(|e| token_refused(e)) {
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

/// N's words for a stop: the other computer makes the codes.
const NEW_CODE_THERE: &str = "Pairing stopped. Make a new code on your other computer.";
const TIMED_OUT_THERE: &str = "Pairing took too long. Make a new code on your other computer.";

fn stopped_on_n(_: PairError) -> PairStop {
    PairStop::new(NEW_CODE_THERE)
}

/// Where N's side of a pairing is, for the screen.
/// Has no derived `Debug`: it carries the number. Fields with more than one word are renamed
/// one by one, as on [`TrustedPairingDto`].
#[derive(Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase", tag = "phase")]
pub enum NewPairingDto {
    /// The code was read. N shows the relay and waits for the person to accept it.
    Read {
        relay: String,
        #[serde(rename = "plainHttp")]
        plain_http: bool,
    },
    /// Talking to the other computer.
    Connecting,
    /// The number to type on the other computer, and this device's name as it will show there.
    Showing {
        number: String,
        name: String,
    },
    /// Signed in, checked, and staged; the question in step 14 comes next.
    Joined {
        number: String,
        name: String,
        email: String,
        relay: String,
    },
    /// A saved anchor at this address and email names another account (CRYPTO_SPEC §15.4).
    /// Nothing was staged. The way out is "Forget this account on this device", then a new
    /// code.
    KnowsAnotherAccount {
        relay: String,
        /// The saved address the account is known under, for "Forget this account".
        #[serde(rename = "serverUrl")]
        server_url: String,
        email: String,
    },
    /// The other computer couldn't add this device: its id belongs to another account here.
    /// With `own_id`, the id is this device's own, and "Start again as a new device" is the
    /// way on. Otherwise the id was made for pairing and is replaced already, so a new code
    /// works.
    OtherAccount {
        #[serde(rename = "ownId")]
        own_id: bool,
    },
    Stopped {
        reason: String,
    },
}

struct NewSession {
    session_id: [u8; 16],
    code: Option<PairingCode>,
    started: Instant,
    shown: NewPairingDto,
    /// Set when the person leaves, reads another code, or the five minutes end. The task then
    /// stops before signing in and before staging, and ends any sign-in it already has. Once
    /// the record is staged, leaving is "Not now".
    cancelled: Arc<AtomicBool>,
}

impl NewSession {
    fn end(self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

/// The identity N pairs with. Erased on drop.
pub(super) struct PairingIdentity {
    pub seed: Zeroizing<[u8; 32]>,
    pub client_id: Uuid,
    /// N had this identity before; otherwise it was made for this pairing.
    pub existed: bool,
    /// The device's own id when pairing began, also when it pairs as a new device: the
    /// starting point that Yes and the start-up rules check (§15.4).
    pub started_with: Option<Uuid>,
}

/// The id and key made for pairing, as saved until Yes copies them.
#[derive(Serialize, Deserialize)]
struct SavedPairingIdentity {
    #[serde(flatten)]
    identity: DeviceIdentity,
    /// Saved by "Start again as a new device": pairing uses this id in place of the device's
    /// own, which Yes then replaces. Kept across restarts, and forgotten with the id.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    as_new_device: bool,
}

fn saved_pairing_identity() -> Result<Option<SavedPairingIdentity>, String> {
    store_get(PAIRING_IDENTITY_ENTRY)?
        .map(|json| {
            serde_json::from_str(&json)
                .map_err(|_| "This device's pairing key couldn't be read.".to_string())
        })
        .transpose()
}

/// Makes and saves a new id and key for pairing.
fn new_pairing_identity(as_new_device: bool) -> Result<DeviceIdentity, String> {
    let mut seed = Zeroizing::new([0u8; 32]);
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, seed.as_mut());
    let saved = SavedPairingIdentity {
        identity: DeviceIdentity {
            client_id: Uuid::new_v4(),
            device_sk_b64: B64.encode(*seed),
        },
        as_new_device,
    };
    store_set(
        PAIRING_IDENTITY_ENTRY,
        &serde_json::to_string(&saved).map_err(|e| e.to_string())?,
    )?;
    Ok(saved.identity)
}

/// "Start again as a new device" (PC15), after the other computer said this device's own id
/// belongs to another account. A fresh id is made and saved for the next pairing, so the
/// choice holds across a restart.
pub(super) fn start_as_new_device() -> Result<(), String> {
    forget_pairing_identity();
    new_pairing_identity(true).map(|_| ())
}

static NEW: tokio::sync::Mutex<Option<NewSession>> = tokio::sync::Mutex::const_new(None);

/// Step 3: read a pasted or scanned code. N sends nothing yet.
pub(super) async fn read_code(text: &str) -> Result<NewPairingDto, String> {
    if load_session()?.is_some() {
        return Err("Sign out of sync on this device first, then read the code again.".to_string());
    }
    // A record left by a stop is settled first, as at start.
    apply_start_rules();
    if has_staged() {
        return Err("Answer the question about the last pairing on this device first.".to_string());
    }
    let code = PairingCode::parse(text.trim()).map_err(|e| match e {
        PairError::UnsupportedVersion => {
            "This code is from a newer version. Update YapStack and try again.".to_string()
        }
        _ => "That isn't a pairing code. Copy the whole code from your other computer.".to_string(),
    })?;
    let session_id = *code.session_id();
    if session_was_used(&session_id) {
        return Err(
            "This code was used already. Make a new code on your other computer.".to_string(),
        );
    }
    let dto = NewPairingDto::Read {
        relay: code.relay().shown().to_string(),
        plain_http: code.relay().is_plain_http(),
    };
    let old = NEW.lock().await.replace(NewSession {
        session_id,
        code: Some(code),
        started: now(),
        shown: dto.clone(),
        cancelled: Arc::new(AtomicBool::new(false)),
    });
    if let Some(old) = old {
        old.end();
    }
    Ok(dto)
}

/// The identity N pairs with: its own if it has one, or one made for pairing and saved.
fn pairing_identity() -> Result<PairingIdentity, String> {
    // A key that is there but can't be read is a fault to show, not a reason to become a new
    // device.
    let own = load_identity()?;
    let started_with = own.as_ref().map(|id| id.client_id);
    // With an id of its own, a pairing entry that can't be read is dropped below, not shown.
    let saved = match own {
        Some(_) => saved_pairing_identity().ok().flatten(),
        None => saved_pairing_identity()?,
    };
    let as_new_device = saved.as_ref().is_some_and(|s| s.as_new_device);
    if let Some(id) = own.filter(|_| !as_new_device) {
        forget_pairing_identity();
        let seed = id
            .seed()
            .map_err(|_| "This device's key couldn't be read.".to_string())?;
        return Ok(PairingIdentity {
            seed: Zeroizing::new(seed),
            client_id: id.client_id,
            existed: true,
            started_with,
        });
    }
    // An id and key made for an earlier attempt are used again, so that the entry the other
    // computer added then is reused (§15.4 step 6). They are saved before M3 and kept apart
    // from the device's identity until Yes.
    let id = match saved {
        Some(saved) => saved.identity,
        None => new_pairing_identity(false)?,
    };
    let seed = id
        .seed()
        .map_err(|_| "This device's pairing key couldn't be read.".to_string())?;
    Ok(PairingIdentity {
        seed: Zeroizing::new(seed),
        client_id: id.client_id,
        existed: false,
        started_with,
    })
}

/// The id and key made for pairing a device that had none, until Yes copies them.
const PAIRING_IDENTITY_ENTRY: &str = "pairing-identity-v1";

/// Forget the id and key made for pairing: Yes copied them, No drops them, or the device has
/// its own. Deleted only when there is one: every sign-in comes here, and a credential delete
/// is logged.
pub(super) fn forget_pairing_identity() {
    if matches!(store_get(PAIRING_IDENTITY_ENTRY), Ok(None)) {
        return;
    }
    let _ = store_delete(PAIRING_IDENTITY_ENTRY, DELETE_REASON_PAIRING_RECORD);
}

/// Steps 4 to 13, once the person accepted the relay.
pub(super) async fn accept_relay() -> Result<NewPairingDto, String> {
    let (code, session_id, started, cancelled) = {
        let mut slot = NEW.lock().await;
        let n = slot.as_mut().ok_or_else(|| NEW_CODE_THERE.to_string())?;
        let code = n.code.take().ok_or_else(|| NEW_CODE_THERE.to_string())?;
        n.shown = NewPairingDto::Connecting;
        (code, n.session_id, n.started, n.cancelled.clone())
    };
    remember_session(&session_id)?;
    let server_url = code.relay().as_str().to_string();
    let mailbox = Mailbox::new(&server_url, &session_id, false)?;
    tauri::async_runtime::spawn(async move {
        let identity = match pairing_identity() {
            Ok(identity) => identity,
            Err(e) => {
                if let Some(n) = NEW.lock().await.as_mut() {
                    n.shown = NewPairingDto::Stopped { reason: e };
                }
                return;
            }
        };
        let existed = identity.existed;
        let result = new_flow(
            code,
            &mailbox,
            started + SESSION_LIMIT,
            session_id,
            identity,
            device_label(),
            cancelled.clone(),
        )
        .await;
        let mut slot = NEW.lock().await;
        let current = slot
            .as_mut()
            .filter(|n| n.session_id == session_id && !cancelled.load(Ordering::SeqCst));
        let Some(n) = current else {
            // Nobody waits for this result any more. A staged record stays for the question
            // at the next start, as after "Not now"; anything earlier ended its own sign-in.
            return;
        };
        let relay = |url: &str| {
            RelayAddress::from_saved(url)
                .map(|a| a.shown().to_string())
                .unwrap_or_default()
        };
        match result {
            Ok(Flow::Staged(q)) => {
                n.shown = NewPairingDto::Joined {
                    number: q.number,
                    name: q.name,
                    email: q.email,
                    relay: q.relay,
                };
            }
            Ok(Flow::KnowsAnotherAccount { server_url, email }) => {
                n.shown = NewPairingDto::KnowsAnotherAccount {
                    relay: relay(&server_url),
                    server_url,
                    email,
                }
            }
            Ok(Flow::OtherAccount) => {
                // An id made for pairing that another account knows is no use: the next
                // attempt makes a new one.
                if !existed {
                    forget_pairing_identity();
                }
                n.shown = NewPairingDto::OtherAccount { own_id: existed }
            }
            Err(why) => n.shown = NewPairingDto::Stopped { reason: why.0 },
        }
    });
    Ok(NewPairingDto::Connecting)
}

pub(super) enum Flow {
    /// Staged; the question comes next.
    Staged(StagedQuestionDto),
    /// The other computer's relay refused: this id belongs to another account there.
    OtherAccount,
    /// This device's saved anchors name another account at this address.
    KnowsAnotherAccount { server_url: String, email: String },
}

pub(super) async fn new_flow(
    code: PairingCode,
    mailbox: &Mailbox,
    deadline: Instant,
    session_id: [u8; 16],
    identity: PairingIdentity,
    label: String,
    cancelled: Arc<AtomicBool>,
) -> Result<Flow, PairStop> {
    let PairingIdentity {
        seed,
        client_id,
        existed,
        started_with,
    } = identity;
    let server_url = code.relay().as_str().to_string();
    let (m1, waiting) = pc::NewWaiting::start(code).map_err(stopped_on_n)?;
    mailbox.write(1, &m1).await?;
    let m2 = mailbox.read(2, deadline).await?;
    let identity = pc::DeviceIdentity {
        client_id: *client_id.as_bytes(),
        signing_seed: &seed,
        label: &label,
        platform: std::env::consts::OS,
    };
    let (m3, committed) = waiting
        .read_commitment(&m2, &identity)
        .map_err(stopped_on_n)?;
    mailbox.write(3, &m3).await?;
    let m4 = mailbox.read(4, deadline).await?;
    let showing: NewShowing = committed.read_reveal(&m4).map_err(stopped_on_n)?;
    let number = showing.digits().to_string();
    let name = shown_device_name(showing.device_name());
    {
        let mut slot = NEW.lock().await;
        if let Some(n) = slot.as_mut().filter(|n| n.session_id == session_id) {
            n.shown = NewPairingDto::Showing {
                number: number.clone(),
                name: name.clone(),
            };
        }
    }
    let m5 = mailbox.read(5, deadline).await?;
    let granted = match showing.read_grant(&m5).map_err(stopped_on_n)? {
        GrantReply::Granted(g) => g,
        GrantReply::Refused(Refusal::OtherAccount) => return Ok(Flow::OtherAccount),
    };
    if cancelled.load(Ordering::SeqCst) || now() >= deadline {
        return Err(PairStop::new(NEW_CODE_THERE));
    }
    let proof = granted.signin_proof();
    let finished = pair_finish(
        &server_url,
        &granted.grant().email,
        &session_id,
        client_id,
        &proof,
    )
    .await?;
    let public_key = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
    let checked = check_against_grant(granted.grant(), &finished, client_id, &public_key);
    let (roster, roster_fingerprint) = match checked {
        Ok(ok) => ok,
        Err(why) => {
            end_sign_in(&server_url, &finished.refresh_token).await;
            return Err(why);
        }
    };
    let (m6, grant) = match granted.finish() {
        Ok(done) => done,
        Err(e) => {
            end_sign_in(&server_url, &finished.refresh_token).await;
            return Err(stopped_on_n(e));
        }
    };
    // Left meanwhile: nothing is staged, and the other computer must not hear that setup
    // finished.
    if cancelled.load(Ordering::SeqCst) {
        end_sign_in(&server_url, &finished.refresh_token).await;
        return Err(PairStop::new(NEW_CODE_THERE));
    }
    let email = grant.email.clone();
    let record = StagedRecord {
        session: Session {
            server_url: server_url.clone(),
            email: email.clone(),
            vault_key_b64: B64.encode(*grant.vault_key),
            epoch: grant.vault_key_epoch,
            tenant_id: Uuid::from_bytes(grant.tenant_id),
            bearer: finished.access_token.to_string(),
            refresh_token: Some(finished.refresh_token.to_string()),
            device_fingerprint: Some(sha256_fingerprint(&public_key)),
            sync_enabled: false,
            client_id,
            device_sk_b64: B64.encode(*seed),
            salt_enc_b64: Some(B64.encode(grant.salt_enc)),
            roster_counter: roster.counter as i64,
            roster_fingerprint: Some(roster_fingerprint),
            keyring_b64: None,
        },
        roster,
        number: number.clone(),
        name: name.clone(),
        started_with,
        new_identity: !existed,
        confirmed: false,
        renewed_at: unix_now(),
    };
    // Step 12 ends with the staged record; M6 goes only after it (§15.4).
    match stage(&record) {
        Ok(()) => {}
        Err(refused) => {
            end_sign_in(&server_url, &finished.refresh_token).await;
            return match refused {
                StageRefused::KnowsAnotherAccount => {
                    Ok(Flow::KnowsAnotherAccount { server_url, email })
                }
                StageRefused::Stop(why) => Err(PairStop(why)),
            };
        }
    }
    let _ = mailbox.write(6, &m6).await;
    Ok(Flow::Staged(StagedQuestionDto {
        number,
        name,
        email,
        relay: RelayAddress::from_saved(&server_url)
            .map(|a| a.shown().to_string())
            .unwrap_or_default(),
        server_url,
    }))
}

/// The relay's answer to `POST /auth/pair/finish`.
#[derive(Deserialize)]
pub(super) struct PairFinished {
    pub access_token: Zeroizing<String>,
    pub refresh_token: Zeroizing<String>,
    pub tenant_id: Uuid,
    pub email: String,
    pub salt_enc: String,
    pub device_list: serde_json::Value,
    pub signature: String,
}

async fn pair_finish(
    server_url: &str,
    email: &str,
    session_id: &[u8; 16],
    client_id: Uuid,
    proof: &[u8; 64],
) -> Result<PairFinished, PairStop> {
    let http = pair_http().map_err(PairStop)?;
    let resp = http
        .post(format!("{}/auth/pair/finish", base_url(server_url)))
        .json(&serde_json::json!({
            "email": email,
            "session_id": hex(session_id),
            "client_id": client_id,
            "proof": B64.encode(proof),
        }))
        .send()
        .await
        .map_err(|_| PairStop::new(UNREACHABLE))?;
    if !resp.status().is_success() {
        return Err(PairStop::new(NEW_CODE_THERE));
    }
    let body = capped_body(resp, MAX_REPLY_BYTES)
        .await
        .ok_or_else(|| PairStop::new(NEW_CODE_THERE))?;
    serde_json::from_slice(&body).map_err(|_| PairStop::new(NEW_CODE_THERE))
}

/// §15.7: the relay's sign-in answer against the grant. Any difference stops the pairing.
pub(super) fn check_against_grant(
    grant: &pc::Grant,
    finished: &PairFinished,
    client_id: Uuid,
    public_key: &[u8; 32],
) -> Result<(SignedRoster, String), PairStop> {
    let stop = || PairStop::new(NEW_CODE_THERE);
    if finished.tenant_id.as_bytes() != &grant.tenant_id {
        return Err(stop());
    }
    let salt = B64
        .decode(finished.salt_enc.as_bytes())
        .map_err(|_| stop())?;
    if salt.as_slice() != grant.salt_enc.as_slice() {
        return Err(stop());
    }
    if finished.email.to_lowercase() != grant.email.to_lowercase() {
        return Err(stop());
    }
    let signature = B64
        .decode(finished.signature.as_bytes())
        .map_err(|_| stop())?;
    if signature.as_slice() != grant.roster_signature.as_slice() {
        return Err(stop());
    }
    let (roster, fingerprint) = verify_roster_signed(
        Some(&finished.device_list),
        Some(&finished.signature),
        &grant.vault_key,
    )
    .map_err(|_| stop())?;
    if roster.tenant_id.as_bytes() != &grant.tenant_id
        || roster.vault_key_epoch != grant.vault_key_epoch
    {
        return Err(stop());
    }
    let own = B64.encode(public_key);
    if !roster
        .devices
        .iter()
        .any(|d| d.client_id == client_id && d.ed25519_pub == own)
    {
        return Err(stop());
    }
    Ok((roster, fingerprint))
}

/// Every stop after `pair/finish` ends that sign-in at the relay.
pub(super) async fn end_sign_in(server_url: &str, refresh_token: &str) {
    let Ok(http) = pair_http() else { return };
    let _ = http
        .post(format!("{}/auth/sign-out", base_url(server_url)))
        .timeout(Duration::from_secs(10))
        .json(&serde_json::json!({ "refresh_token": refresh_token }))
        .send()
        .await;
}

/// Where N is.
pub(super) async fn new_status() -> Option<NewPairingDto> {
    let mut slot = NEW.lock().await;
    let n = slot.as_mut()?;
    let waiting = matches!(
        n.shown,
        NewPairingDto::Read { .. } | NewPairingDto::Connecting | NewPairingDto::Showing { .. }
    );
    if waiting && now().saturating_duration_since(n.started) >= SESSION_LIMIT {
        n.cancelled.store(true, Ordering::SeqCst);
        n.shown = NewPairingDto::Stopped {
            reason: TIMED_OUT_THERE.to_string(),
        };
    }
    Some(n.shown.clone())
}

/// Leave the pairing screen. The task stops before signing in or staging, and ends any
/// sign-in it already has. A record that is already staged stays, as after "Not now".
pub(super) async fn cancel_new() {
    let taken = NEW.lock().await.take();
    if let Some(n) = taken {
        n.end();
    }
}

/// Test seam: the new device's side as `accept_relay` starts it, without the signed-out check
/// (the test process is signed in as the trusted device).
#[cfg(test)]
pub(super) async fn begin_new(session_id: [u8; 16]) {
    *NEW.lock().await = Some(NewSession {
        session_id,
        code: None,
        started: now(),
        shown: NewPairingDto::Connecting,
        cancelled: Arc::new(AtomicBool::new(false)),
    });
}

#[cfg(test)]
pub(super) async fn forget_pairings() {
    *TRUSTED.lock().await = None;
    *NEW.lock().await = None;
    let _ = delete_staged();
}
