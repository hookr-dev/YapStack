//! A new recovery code (CRYPTO_SPEC §16.7, A14), made on any approved device after the owner
//! check. Three steps:
//!
//! 1. [`make`]: check the owner, check that this device holds the account's key, and return a
//!    new code. It isn't active: the old one still is.
//! 2. The person says they saved it.
//! 3. [`activate`]: the relay replaces the old code with it.
//!
//! The code waits in memory only. A stored record says that one was shown and whether it was sent,
//! without the code. The app says that a code works, or doesn't, only when the relay's answer
//! proves it. Until then a code that was sent is unconfirmed, and its record stays.

use super::pairing::{capped_body, pair_http, shown_device_name, MAX_REPLY_BYTES};
use super::pairing_check::{
    biometrics_count, check_biometrics, check_password_wrap, password_keys, BiometricCheck,
    OwnerChecked, PasswordRefused,
};
use super::*;
use yapstack_common::auth::{
    PasswordCheckRequest, PasswordCheckResponse, RecoveryCodeInfo, ReplaceRecoveryCodeRequest,
};
use yapstack_crypto::recovery::ReplaceClaim;
use zeroize::Zeroizing;

const SEND_TRIES: usize = 3;
const REPLY_WAIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 20 });

/// What the check asks a fingerprint or face for. macOS puts the app's name before it.
const REASON: &str = "make a new recovery code";

// ----- What the screen gets -----

/// Why something didn't happen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "reason", rename_all = "camelCase")]
pub enum RecoveryCodeStop {
    /// Not signed in, or the sign-in expired.
    SignedOut,
    /// This device waits for approval or was removed.
    NotApproved,
    /// The relay is too old to replace a recovery code.
    RelayNeedsUpdate,
    Unreachable,
    TooManyTries,
    /// This device doesn't hold the account's current key, so a code made here would open
    /// nothing. Another device can make one.
    KeyMismatch,
    /// No fingerprint or face counts on this computer: ask for the account password.
    PasswordNeeded,
    /// The fingerprint or face check was cancelled or didn't match.
    CheckNotPassed,
    WrongPassword,
    /// No code waits to be made active, for example after a restart. Read the status again.
    NoCode,
    /// Anything else, in words.
    Failed {
        message: String,
    },
}

impl RecoveryCodeStop {
    fn failed(message: impl Into<String>) -> Self {
        Self::Failed {
            message: message.into(),
        }
    }

    /// The same request can work later with the code that was shown.
    fn can_retry(&self) -> bool {
        matches!(self, Self::Unreachable | Self::TooManyTries)
    }
}

/// Where the account's recovery code stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryCodeStatusDto {
    /// A fingerprint or face can be used for the check. Otherwise the account password.
    pub biometrics: bool,
    /// Why the relay couldn't say where the code stands. Then `changed_at` and `notice` are `None`
    /// and `last_code` is what this device knows by itself.
    pub problem: Option<RecoveryCodeStop>,
    /// When the code was last replaced (RFC 3339). `None` for the code from sign-up.
    pub changed_at: Option<String>,
    /// A code was shown in this run of the app and can still be made active.
    pub waiting: bool,
    /// The last code shown here, while nothing proves that it became active or never will.
    pub last_code: Option<LastRecoveryCode>,
    pub notice: Option<RecoveryCodeNotice>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LastRecoveryCode {
    /// It was never sent to the relay, so it isn't active.
    NeverSent,
    /// It was sent, and no answer settled it. Keep it and the one before it. While `waiting`,
    /// trying again settles it. Otherwise making another code does.
    Unconfirmed,
}

/// Something to tell the person until they dismiss it with `sync_dismiss_recovery_code_notice`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RecoveryCodeNotice {
    /// Another device replaced the code. `device` is `None` when it isn't on the list any more.
    ChangedElsewhere {
        device: Option<String>,
        version: u32,
    },
    /// The relay has an earlier code again, for example after it was restored from a backup.
    WentBack { version: u32 },
    /// The last code shown here is the active one, though its confirmation never arrived.
    LastCodeActive { version: u32 },
    /// The last code shown here is not active, and won't be.
    LastCodeNotActive { version: u32 },
}

/// A new code, not active yet. Has no `Debug`: it is the code.
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NewRecoveryCodeDto {
    /// Base32, 32 characters, ungrouped. The same form as at sign-up.
    pub recovery_code: String,
}

/// What became of the code the person saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum RecoveryCodeOutcome {
    /// The new code works and the old one stopped.
    Active,
    /// Another code was made active first, so this one never will be. `device` made it; `None`
    /// if that isn't known. `this_device`: it was an earlier code shown here.
    #[serde(rename_all = "camelCase")]
    Replaced {
        device: Option<String>,
        this_device: bool,
    },
    /// The new code isn't active and nothing was changed. With `can_retry` the shown code can be
    /// tried again; otherwise it is void.
    #[serde(rename_all = "camelCase")]
    NotActive {
        why: RecoveryCodeStop,
        can_retry: bool,
    },
    /// Nothing proves whether the new code is active. Keep both codes. Trying again is safe and
    /// settles it, except for `NoCode` and `SignedOut`: then read the status.
    Unknown { why: RecoveryCodeStop },
}

// ----- What is remembered -----

/// The last code shown here ([`Shown`]). Not the code.
const SHOWN_PREFIX: &str = "recovery-code-shown-v1:";
/// The version the person knows about, or [`JOINED`].
const KNOWN_PREFIX: &str = "recovery-code-known-v1:";
/// This device is new to the account and hasn't read the version yet.
const JOINED: &str = "joined";

/// The last code shown here, until the relay's answer settles it and the person was told.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Shown {
    version: u64,
    /// Written before the request goes out, so nothing that happens later can lose it.
    sent: bool,
    /// How many codes were shown under this version, when an earlier one was sent. The relay
    /// says which version counts, not which code, so with more than one it proves nothing.
    codes: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Known {
    Version(u64),
    Joined,
}

fn read_entry(prefix: &str, s: &Session) -> Result<Option<String>, String> {
    store_get(&account_entry(prefix, &s.server_url, &s.email))
}

fn last_shown(s: &Session) -> Result<Option<Shown>, String> {
    read_entry(SHOWN_PREFIX, s)?
        .map(|json| serde_json::from_str(&json).map_err(|e| e.to_string()))
        .transpose()
}

fn store_shown(s: &Session, shown: Option<Shown>) -> Result<(), String> {
    let Some(shown) = shown else {
        return forget_entry(SHOWN_PREFIX, &s.server_url, &s.email);
    };
    store_set(
        &account_entry(SHOWN_PREFIX, &s.server_url, &s.email),
        &serde_json::to_string(&shown).map_err(|e| e.to_string())?,
    )
}

/// [`store_shown`] once the outcome is known. A record that stays behind says "sent", which
/// claims nothing.
fn settle_shown(s: &Session, shown: Option<Shown>) {
    if let Err(e) = store_shown(s, shown) {
        tracing::warn!("recovery code: couldn't update the record: {e}");
    }
}

fn known(s: &Session) -> Result<Known, String> {
    Ok(match read_entry(KNOWN_PREFIX, s)? {
        Some(v) if v == JOINED => Known::Joined,
        v => Known::Version(v.and_then(|v| v.parse().ok()).unwrap_or(0)),
    })
}

fn store_known(s: &Session, version: u64) -> Result<(), String> {
    store_set(
        &account_entry(KNOWN_PREFIX, &s.server_url, &s.email),
        &version.to_string(),
    )
}

fn forget_entry(prefix: &str, server_url: &str, email: &str) -> Result<(), String> {
    let name = account_entry(prefix, server_url, email);
    if store_get(&name)?.is_none() {
        return Ok(());
    }
    store_delete(&name, DELETE_REASON_OVERWRITE)
}

/// This device is new to the account: whatever code counts now is not news to it, and what is
/// stored for this address and email belongs to another account. The version is read later,
/// because a device that waits for approval can't ask yet.
pub(super) fn note_joined(s: &Session) {
    let stored = forget_recovery_code_notices(&s.server_url, &s.email).and_then(|()| {
        store_set(
            &account_entry(KNOWN_PREFIX, &s.server_url, &s.email),
            JOINED,
        )
    });
    if let Err(e) = stored {
        tracing::warn!("recovery code: couldn't note that this device is new: {e}");
    }
}

/// When sync starts, and with every check of the device list: a new device reads the version once.
pub(super) async fn remember_after_joining(s: &Session) {
    if known(s) != Ok(Known::Joined) {
        return;
    }
    let Ok(info) = info(s).await else {
        return;
    };
    if let Err(e) = store_known(s, info.version) {
        tracing::warn!("recovery code: couldn't remember its version: {e}");
    }
}

/// Part of forgetting an account on this device.
pub(super) fn forget_recovery_code_notices(server_url: &str, email: &str) -> Result<(), String> {
    forget_entry(SHOWN_PREFIX, server_url, email)?;
    forget_entry(KNOWN_PREFIX, server_url, email)
}

fn shown_as(version: u64) -> u32 {
    u32::try_from(version).unwrap_or(u32::MAX)
}

/// How far the code that waits has come.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Progress {
    NotSent,
    /// It may be active: a request is on its way, or got no answer that settles it.
    Sent,
    /// The relay said it is active. Sending it again is safe and has it say so again.
    Active,
}

/// A code that was shown: the request that makes it so. The code itself
/// is not kept. No `Debug`: the request holds the code's `recovery_auth_key`.
struct Waiting {
    session: Session,
    version: u64,
    body: Zeroizing<Vec<u8>>,
    /// The record as it was before this code, and with it, before it is sent.
    before: Option<Shown>,
    shown: Shown,
    progress: Mutex<Progress>,
}

impl Waiting {
    fn progress(&self) -> std::sync::MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_waiting(self: &Arc<Self>) -> bool {
        waiting_slot()
            .as_ref()
            .is_some_and(|now| Arc::ptr_eq(now, self))
    }
}

/// Held while a code is sent and while one is made, so their records can't mix.
static CHANGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

static WAITING: Mutex<Option<Arc<Waiting>>> = Mutex::new(None);

fn waiting_slot() -> std::sync::MutexGuard<'static, Option<Arc<Waiting>>> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Drop the code that waits, if it is still this one.
fn drop_waiting(w: &Arc<Waiting>) {
    let mut slot = waiting_slot();
    if slot.as_ref().is_some_and(|now| Arc::ptr_eq(now, w)) {
        *slot = None;
    }
}

/// Signing out. The record stays.
pub(super) fn drop_waiting_code() {
    *waiting_slot() = None;
}

/// The same account, relay, device and key as when the code was made.
fn still_for(w: &Waiting, now: &Session) -> bool {
    same_account(&w.session, now)
        && w.session.server_url == now.server_url
        && w.session.vault_key_b64 == now.vault_key_b64
        && w.session.device_sk_b64 == now.device_sk_b64
}

fn waiting_for(s: &Session) -> Option<Arc<Waiting>> {
    waiting_slot().clone().filter(|w| still_for(w, s))
}

// ----- Talking to the relay -----

struct Reply {
    status: u16,
    body: Vec<u8>,
}

impl Reply {
    fn code(&self) -> Option<String> {
        serde_json::from_slice::<serde_json::Value>(&self.body)
            .ok()?
            .get("code")?
            .as_str()
            .map(str::to_owned)
    }

    /// The relay itself refused, before it changed anything. A server error, or an answer without
    /// the relay's own `code`, may come from something in between after the relay accepted.
    fn proves_refusal(&self) -> bool {
        match self.status {
            404 | 405 => true,
            400..=499 => self.code().is_some(),
            _ => false,
        }
    }

    fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, RecoveryCodeStop> {
        serde_json::from_slice(&self.body)
            .map_err(|_| RecoveryCodeStop::failed("Your Relay sent an answer that can't be read."))
    }

    /// Why the relay refused, for an answer that isn't a success.
    fn refusal(&self) -> RecoveryCodeStop {
        match (self.status, self.code().as_deref()) {
            (401, _) => RecoveryCodeStop::SignedOut,
            (403, Some("wrong_password")) => RecoveryCodeStop::WrongPassword,
            (403, _) => RecoveryCodeStop::NotApproved,
            (404 | 405, _) => RecoveryCodeStop::RelayNeedsUpdate,
            (409, Some("key_epoch_stale")) => RecoveryCodeStop::KeyMismatch,
            (429, _) => RecoveryCodeStop::TooManyTries,
            (500..=599, _) => RecoveryCodeStop::Unreachable,
            (status, _) => {
                RecoveryCodeStop::failed(format!("Your Relay refused the request ({status})."))
            }
        }
    }
}

enum NoReply {
    /// The request never left this computer.
    NotSent(RecoveryCodeStop),
    /// It may have arrived.
    NoAnswer,
}

impl NoReply {
    fn stop(self) -> RecoveryCodeStop {
        match self {
            Self::NotSent(why) => why,
            Self::NoAnswer => RecoveryCodeStop::Unreachable,
        }
    }
}

async fn send_once(
    s: &Session,
    bearer: &str,
    method: reqwest::Method,
    path: &str,
    body: Option<&[u8]>,
) -> Result<Reply, NoReply> {
    let http =
        pair_http().map_err(|e| NoReply::NotSent(RecoveryCodeStop::failed(e.to_string())))?;
    let mut request = http
        .request(method, format!("{}{path}", base_url(&s.server_url)))
        .timeout(REPLY_WAIT)
        .bearer_auth(bearer);
    if let Some(body) = body {
        request = request
            .header("content-type", "application/json")
            .body(body.to_vec());
    }
    let resp = request.send().await.map_err(|e| {
        if e.is_connect() || e.is_builder() {
            NoReply::NotSent(RecoveryCodeStop::Unreachable)
        } else {
            NoReply::NoAnswer
        }
    })?;
    let status = resp.status().as_u16();
    let body = capped_body(resp, MAX_REPLY_BYTES)
        .await
        .ok_or(NoReply::NoAnswer)?;
    Ok(Reply { status, body })
}

/// Send, renewing an expired sign-in once.
async fn send(
    s: &Session,
    method: reqwest::Method,
    path: &str,
    body: Option<&[u8]>,
) -> Result<Reply, NoReply> {
    let bearer = current(s).map_err(NoReply::NotSent)?.bearer;
    let reply = send_once(s, &bearer, method.clone(), path, body).await?;
    if reply.status != 401 {
        return Ok(reply);
    }
    let bearer = renew(s).await.map_err(NoReply::NotSent)?;
    send_once(s, &bearer, method, path, body).await
}

/// The session as it is now, if it is still the one this began with.
fn current(began: &Session) -> Result<Session, RecoveryCodeStop> {
    load_session()
        .map_err(RecoveryCodeStop::failed)?
        .filter(|now| same_account(now, began) && now.server_url == began.server_url)
        .ok_or(RecoveryCodeStop::SignedOut)
}

async fn renew(s: &Session) -> Result<String, RecoveryCodeStop> {
    refresh_access_token().await.map_err(|e| match e {
        RefreshFailure::Rejected(_) => RecoveryCodeStop::SignedOut,
        RefreshFailure::Network(_) | RefreshFailure::Transient(_) => RecoveryCodeStop::Unreachable,
    })?;
    Ok(current(s)?.bearer)
}

/// Whether the relay replaces recovery codes. One that answers without saying so is too old.
async fn offered(s: &Session) -> Result<(), RecoveryCodeStop> {
    let resp = pair_http()
        .map_err(RecoveryCodeStop::failed)?
        .get(format!("{}/sync/info", base_url(&s.server_url)))
        .timeout(REPLY_WAIT)
        .send()
        .await
        .map_err(|_| RecoveryCodeStop::Unreachable)?;
    if resp.status().is_server_error() {
        return Err(RecoveryCodeStop::Unreachable);
    }
    let body = capped_body(resp, MAX_REPLY_BYTES)
        .await
        .ok_or(RecoveryCodeStop::Unreachable)?;
    serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.get("recovery_code")?.as_u64())
        .filter(|v| *v >= 1)
        .map(|_| ())
        .ok_or(RecoveryCodeStop::RelayNeedsUpdate)
}

async fn info(s: &Session) -> Result<RecoveryCodeInfo, RecoveryCodeStop> {
    let reply = send(s, reqwest::Method::GET, "/auth/recovery-code", None)
        .await
        .map_err(NoReply::stop)?;
    if reply.status != 200 {
        return Err(reply.refusal());
    }
    reply.json()
}

/// The current list, verified under the key this device holds, with this device on it. A list
/// signed by another key means the account's key changed and this device has a lost one.
async fn list_under_held_key(s: &Session) -> Result<SignedRoster, RecoveryCodeStop> {
    let mut session = current(s)?;
    let vault_key = Zeroizing::new(session.vault_key().map_err(RecoveryCodeStop::failed)?);
    let mut list = reanchor_roster(&mut session, &vault_key).await;
    if list
        .as_ref()
        .is_err_and(|e| e.starts_with("relay error 401"))
    {
        session.bearer = renew(s).await?;
        list = reanchor_roster(&mut session, &vault_key).await;
    }
    let list = list.map_err(|e| {
        if e == LIST_NOT_SIGNED_BY_KEY {
            RecoveryCodeStop::KeyMismatch
        } else if e.starts_with("relay error 401") {
            RecoveryCodeStop::SignedOut
        } else if e.starts_with("relay error 403") {
            RecoveryCodeStop::NotApproved
        } else if e.starts_with("relay error 429") {
            RecoveryCodeStop::TooManyTries
        } else {
            RecoveryCodeStop::failed(e)
        }
    })?;
    if list.vault_key_epoch != session.epoch {
        return Err(RecoveryCodeStop::KeyMismatch);
    }
    let own = own_key(&session)?.verifying_key().to_bytes();
    let own = B64.encode(own);
    if !list
        .devices
        .iter()
        .any(|d| d.client_id == session.client_id && d.ed25519_pub == own)
    {
        return Err(RecoveryCodeStop::NotApproved);
    }
    Ok(list)
}

fn own_key(s: &Session) -> Result<SigningKey, RecoveryCodeStop> {
    let seed: Option<[u8; 32]> = B64
        .decode(s.device_sk_b64.as_bytes())
        .ok()
        .and_then(|b| b.try_into().ok());
    seed.map(|seed| SigningKey::from_bytes(&seed))
        .ok_or_else(|| RecoveryCodeStop::failed("This device's key can't be read. Sign in again."))
}

/// The name of the device that made the current code, from the signed list and not from the
/// relay's own words. Best effort.
async fn changed_by(s: &Session, info: &RecoveryCodeInfo) -> Option<String> {
    let id = info.changed_by?;
    let list = list_under_held_key(s).await.ok()?;
    list.devices
        .iter()
        .find(|d| d.client_id == id)
        .map(|d| shown_device_name(&d.label))
}

// ----- The commands -----

fn signed_in() -> Result<Session, RecoveryCodeStop> {
    load_session()
        .map_err(RecoveryCodeStop::failed)?
        .ok_or(RecoveryCodeStop::SignedOut)
}

pub(super) async fn status() -> Result<RecoveryCodeStatusDto, RecoveryCodeStop> {
    let s = signed_in()?;
    let answer = match offered(&s).await {
        Ok(()) => info(&s).await,
        Err(why) => Err(why),
    };
    let shown = last_shown(&s).map_err(RecoveryCodeStop::failed)?;
    let waiting = waiting_for(&s).is_some_and(|w| *w.progress() != Progress::Active);
    let mut status = RecoveryCodeStatusDto {
        biometrics: biometrics_count(),
        problem: None,
        changed_at: None,
        waiting,
        last_code: shown.map(|shown| {
            if shown.sent {
                LastRecoveryCode::Unconfirmed
            } else {
                LastRecoveryCode::NeverSent
            }
        }),
        notice: None,
    };
    let info = match answer {
        Ok(info) => info,
        Err(why) => {
            status.problem = Some(why);
            return Ok(status);
        }
    };
    status.changed_at.clone_from(&info.changed_at);
    let version = shown_as(info.version);
    let became = shown.and_then(|shown| became(&s, shown, &info));
    if became.is_some() {
        status.last_code = None;
    }
    status.notice = match change_to_tell(&s, &info).await? {
        Some(change) => Some(change),
        None => match became {
            Some(true) => Some(RecoveryCodeNotice::LastCodeActive { version }),
            Some(false) => Some(RecoveryCodeNotice::LastCodeNotActive { version }),
            None if status.last_code == Some(LastRecoveryCode::NeverSent) && !waiting => {
                Some(RecoveryCodeNotice::LastCodeNotActive { version })
            }
            None => None,
        },
    };
    Ok(status)
}

/// Whether a code that was sent is the active one, if the relay's answer proves it. An older
/// version proves nothing: the request may still arrive.
fn became(s: &Session, shown: Shown, info: &RecoveryCodeInfo) -> Option<bool> {
    if !shown.sent || info.version < shown.version {
        return None;
    }
    if info.version > shown.version || info.changed_by != Some(s.client_id) {
        return Some(false);
    }
    (shown.codes == 1).then_some(true)
}

/// A change the person doesn't know about: another device's, or a relay that went back.
async fn change_to_tell(
    s: &Session,
    info: &RecoveryCodeInfo,
) -> Result<Option<RecoveryCodeNotice>, RecoveryCodeStop> {
    let version = shown_as(info.version);
    let known = match known(s).map_err(RecoveryCodeStop::failed)? {
        Known::Version(known) => known,
        Known::Joined => {
            store_known(s, info.version).map_err(RecoveryCodeStop::failed)?;
            return Ok(None);
        }
    };
    if info.version < known {
        return Ok(Some(RecoveryCodeNotice::WentBack { version }));
    }
    if info.version > known && info.changed_by != Some(s.client_id) {
        return Ok(Some(RecoveryCodeNotice::ChangedElsewhere {
            device: changed_by(s, info).await,
            version,
        }));
    }
    Ok(None)
}

/// The person read the notice that named `version`, which the relay answered.
pub(super) fn dismiss_notice(version: u32) -> Result<(), String> {
    let s = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    let version = u64::from(version);
    store_known(&s, version)?;
    let Some(shown) = last_shown(&s)? else {
        return Ok(());
    };
    let waiting = waiting_for(&s);
    if shown.sent {
        // Settled only by a version that is at least its own.
        if version >= shown.version {
            if let Some(w) = waiting {
                drop_waiting(&w);
            }
            store_shown(&s, None)?;
        }
    } else if waiting.is_none() {
        store_shown(&s, None)?;
    }
    Ok(())
}

/// Check the owner and make a code. Without a password it asks for a fingerprint or face.
pub(super) async fn make(password: Option<String>) -> Result<NewRecoveryCodeDto, RecoveryCodeStop> {
    let password = password.map(Zeroizing::new);
    let s = signed_in()?;
    offered(&s).await?;
    // Before the check, so nobody is asked for a code that would open nothing.
    let list = list_under_held_key(&s).await?;
    let checked = match password {
        Some(password) => owner_password(&s, password).await?,
        None => match check_biometrics(REASON).await {
            BiometricCheck::Passed(checked) => checked,
            BiometricCheck::NotPassed => return Err(RecoveryCodeStop::CheckNotPassed),
            BiometricCheck::NotAvailable => return Err(RecoveryCodeStop::PasswordNeeded),
        },
    };
    let _changing = CHANGING.lock().await;
    let version =
        info(&s).await?.version.checked_add(1).ok_or_else(|| {
            RecoveryCodeStop::failed("Your Relay sent an answer that can't be read.")
        })?;
    let now = current(&s)?;
    if now.vault_key_b64 != s.vault_key_b64 {
        return Err(RecoveryCodeStop::KeyMismatch);
    }
    let (code, body) = new_code(checked, &now, list.vault_key_epoch, version)?;
    let before = last_shown(&now).map_err(RecoveryCodeStop::failed)?;
    // A code that was sent under this version may still arrive, so its record goes on.
    let shown = match before {
        Some(b) if b.sent && b.version == version => Shown {
            codes: b.codes.saturating_add(1),
            ..b
        },
        _ => Shown {
            version,
            sent: false,
            codes: 1,
        },
    };
    // Without the record a restart couldn't say what became of the code, so it isn't shown.
    store_shown(&now, Some(shown)).map_err(RecoveryCodeStop::failed)?;
    *waiting_slot() = Some(Arc::new(Waiting {
        session: now,
        version,
        body,
        before,
        shown,
        progress: Mutex::new(Progress::NotSent),
    }));
    Ok(NewRecoveryCodeDto {
        recovery_code: data_encoding::BASE32_NOPAD.encode(&*code),
    })
}

async fn owner_password(
    s: &Session,
    password: Zeroizing<String>,
) -> Result<OwnerChecked, RecoveryCodeStop> {
    let keys = password_keys(s, password)
        .await
        .map_err(RecoveryCodeStop::failed)?;
    let body = Zeroizing::new(
        serde_json::to_vec(&PasswordCheckRequest {
            auth_key: keys.auth_key_b64().to_string(),
        })
        .map_err(|e| RecoveryCodeStop::failed(e.to_string()))?,
    );
    let reply = send(
        s,
        reqwest::Method::POST,
        "/auth/password/check",
        Some(&body),
    )
    .await
    .map_err(NoReply::stop)?;
    if reply.status != 200 {
        return Err(reply.refusal());
    }
    let wrap = B64
        .decode(
            reply
                .json::<PasswordCheckResponse>()?
                .wrapped_vault_key_password,
        )
        .map_err(|_| RecoveryCodeStop::failed("Your Relay sent an answer that can't be read."))?;
    check_password_wrap(s, &keys, &wrap).map_err(|refused| match refused {
        PasswordRefused::Wrong => RecoveryCodeStop::WrongPassword,
        PasswordRefused::OtherKey => RecoveryCodeStop::KeyMismatch,
    })
}

type CodeAndRequest = (Zeroizing<[u8; 20]>, Zeroizing<Vec<u8>>);

/// A new code and the request that makes it the account's. Takes the owner check, so no code
/// can be made without one.
fn new_code(
    _checked: OwnerChecked,
    s: &Session,
    vault_key_epoch: u32,
    version: u64,
) -> Result<CodeAndRequest, RecoveryCodeStop> {
    let vault_key = Zeroizing::new(s.vault_key().map_err(RecoveryCodeStop::failed)?);
    let mut code = Zeroizing::new([0u8; 20]);
    OsRng.fill_bytes(&mut *code);
    let (recovery_key, recovery_auth_key) = recovery_key_and_auth(&code);
    let (recovery_key, recovery_auth_key) = (
        Zeroizing::new(recovery_key),
        Zeroizing::new(recovery_auth_key),
    );
    let wrap = wrap_vault_key(&recovery_key, &vault_key, WRAP_VAULT_REC_DOMAIN)
        .map_err(RecoveryCodeStop::failed)?;
    // Opened again before anyone sees the code.
    let opened = unwrap_vault_key(&recovery_key, &wrap, WRAP_VAULT_REC_DOMAIN)
        .map(Zeroizing::new)
        .map_err(RecoveryCodeStop::failed)?;
    if *opened != *vault_key {
        return Err(RecoveryCodeStop::failed(
            "The new code didn't open the key. Try again.",
        ));
    }
    let seed = Zeroizing::new(own_key(s)?.to_bytes());
    let proof = ReplaceClaim {
        tenant_id: s.tenant_id.as_bytes(),
        client_id: s.client_id.as_bytes(),
        version,
        vault_key_epoch,
        wrapped_vault_key_recovery: &wrap,
        recovery_auth_key: &*recovery_auth_key,
    }
    .sign(&seed);
    let body = serde_json::to_vec(&ReplaceRecoveryCodeRequest {
        version,
        vault_key_epoch,
        wrapped_vault_key_recovery: B64.encode(&wrap),
        recovery_auth_key: B64.encode(*recovery_auth_key),
        proof: B64.encode(proof),
    })
    .map_err(|e| RecoveryCodeStop::failed(e.to_string()))?;
    Ok((code, Zeroizing::new(body)))
}

/// The person saved the code: make it the account's. The same bytes are sent every time, so a
/// retry after a lost answer settles what happened instead of making another code.
pub(super) async fn activate() -> RecoveryCodeOutcome {
    let _changing = CHANGING.lock().await;
    // Without the account's records nothing is known about a code that may have been sent.
    let s = match signed_in() {
        Ok(s) => s,
        Err(why) => return RecoveryCodeOutcome::Unknown { why },
    };
    let Some(w) = waiting_for(&s) else {
        return nothing_waits(&s);
    };
    let earlier = {
        let mut progress = w.progress();
        // Cancelled or signed out just now.
        if !w.is_waiting() {
            return nothing_waits(&s);
        }
        let earlier = *progress;
        if earlier == Progress::NotSent {
            let sent = Shown {
                sent: true,
                ..w.shown
            };
            if let Err(e) = store_shown(&s, Some(sent)) {
                return RecoveryCodeOutcome::NotActive {
                    why: RecoveryCodeStop::failed(e),
                    can_retry: true,
                };
            }
            *progress = Progress::Sent;
        }
        earlier
    };
    let mut why = RecoveryCodeStop::Unreachable;
    let mut unanswered = false;
    for _ in 0..SEND_TRIES {
        let reply = match send(
            &s,
            reqwest::Method::PUT,
            "/auth/recovery-code",
            Some(&w.body),
        )
        .await
        {
            Ok(reply) => reply,
            Err(NoReply::NotSent(stop)) => {
                why = stop;
                break;
            }
            Err(NoReply::NoAnswer) => {
                unanswered = true;
                why = RecoveryCodeStop::Unreachable;
                continue;
            }
        };
        if reply.status == 200 && accepted(&reply, &s, &w) {
            *w.progress() = Progress::Active;
            settle_shown(&s, None);
            remember(&s, w.version);
            return RecoveryCodeOutcome::Active;
        }
        if reply.status == 409 && reply.code().as_deref() == Some("recovery_code_changed") {
            return replaced(&s, &w).await;
        }
        why = reply.refusal();
        if reply.proves_refusal() {
            break;
        }
        unanswered = true;
    }
    if unanswered || earlier != Progress::NotSent {
        return RecoveryCodeOutcome::Unknown { why };
    }
    let can_retry = {
        let mut progress = w.progress();
        let can_retry = why.can_retry() && w.is_waiting();
        *progress = Progress::NotSent;
        settle_shown(&s, if can_retry { Some(w.shown) } else { w.before });
        can_retry
    };
    if !can_retry {
        drop_waiting(&w);
    }
    RecoveryCodeOutcome::NotActive { why, can_retry }
}

/// The relay's answer names this code's version and this device.
fn accepted(reply: &Reply, s: &Session, w: &Waiting) -> bool {
    reply
        .json::<RecoveryCodeInfo>()
        .is_ok_and(|info| info.version == w.version && info.changed_by == Some(s.client_id))
}

/// No code can be sent. Only the record of one that never was proves that it isn't active.
fn nothing_waits(s: &Session) -> RecoveryCodeOutcome {
    let why = RecoveryCodeStop::NoCode;
    match last_shown(s) {
        Ok(Some(shown)) if !shown.sent => RecoveryCodeOutcome::NotActive {
            why,
            can_retry: false,
        },
        _ => RecoveryCodeOutcome::Unknown { why },
    }
}

fn remember(s: &Session, version: u64) {
    if let Err(e) = store_known(s, version) {
        tracing::warn!("recovery code: couldn't remember its version: {e}");
    }
}

/// The relay said that another code counts. That settles it, whatever an earlier try did.
async fn replaced(s: &Session, w: &Arc<Waiting>) -> RecoveryCodeOutcome {
    drop_waiting(w);
    settle_shown(s, None);
    let Ok(info) = info(s).await else {
        return RecoveryCodeOutcome::Replaced {
            device: None,
            this_device: false,
        };
    };
    let device = changed_by(s, &info).await;
    // Told here, so the notice needn't say it again.
    remember(s, info.version);
    RecoveryCodeOutcome::Replaced {
        device,
        this_device: info.changed_by == Some(s.client_id),
    }
}

/// The person doesn't want the code that was shown. The record of one that was sent stays until
/// the relay's answer settles it, also while the request is on its way.
pub(super) fn cancel() {
    let Some(w) = waiting_slot().take() else {
        return;
    };
    let progress = w.progress();
    if *progress == Progress::NotSent {
        settle_shown(&w.session, w.before);
    }
}
