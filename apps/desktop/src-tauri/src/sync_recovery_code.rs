//! A new recovery code (CRYPTO_SPEC §16.7, A14), made on any approved device after the owner
//! check. Three steps:
//!
//! 1. [`make`]: check the owner, check that this device holds the account's key, and return a
//!    new code. It isn't active: the old one still is.
//! 2. The person says they saved it.
//! 3. [`activate`]: the relay replaces the old code with it.
//!
//! The code waits in memory only. A stored [`Record`] names the codes that were shown and sent
//! here, by the hash of their wrap, and the relay's answers name the one that counts the same way.
//! The app says that a code works, or doesn't, only when such an answer proves it.

use super::pairing::{capped_body, pair_http, shown_device_name, MAX_REPLY_BYTES};
use super::pairing_check::{
    biometrics_count, check_biometrics, check_password_wrap, password_keys, BiometricCheck,
    OwnerChecked, PasswordRefused,
};
use super::*;
use sha2::Digest as _;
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
    /// It, or one shown here before it, was sent, and no answer settled it. Keep them and the one
    /// before them. While `waiting`, trying again settles it. Otherwise making another code does.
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
    /// The last code shown here is not active. One shown here before it is: it was sent, and its
    /// confirmation never arrived. Codes from before that one no longer work.
    EarlierCodeActive { version: u32 },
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

const RECORD_PREFIX: &str = "recovery-code-v1:";

/// Names one recovery code without saying anything about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct CodeId {
    version: u64,
    wrap_hash: String,
}

impl CodeId {
    fn of(info: &RecoveryCodeInfo) -> Self {
        Self {
            version: info.version,
            wrap_hash: info.wrap_hash.clone(),
        }
    }
}

/// The code that counts, as far as the person knows.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Known {
    /// The one from sign-up.
    #[default]
    First,
    /// Whichever counts when this device, new to the account, first asks.
    Joined,
    Code(CodeId),
}

/// What this device remembers about the account's recovery codes. Never a code.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    known: Known,
    /// The last code shown here, until the person knows what became of it.
    shown: Option<CodeId>,
    /// Codes that may be active. Written before the request goes out, so nothing that happens
    /// later can lose one.
    sent: Vec<CodeId>,
    /// What the relay had when it was last asked for a notice.
    told: Option<CodeId>,
}

impl Record {
    /// Whether a code that was sent may still become active: always without an answer from the
    /// relay (`now`), and otherwise while its version isn't taken.
    fn unsettled(&self, now: Option<&CodeId>) -> bool {
        self.sent
            .iter()
            .any(|c| now.is_none_or(|now| c.version > now.version))
    }

    fn never_sent(&self) -> bool {
        self.shown.as_ref().is_some_and(|c| !self.sent.contains(c))
    }

    fn last_code(&self, now: Option<&CodeId>) -> Option<LastRecoveryCode> {
        if self.unsettled(now) {
            Some(LastRecoveryCode::Unconfirmed)
        } else {
            self.never_sent().then_some(LastRecoveryCode::NeverSent)
        }
    }

    fn notice(&self, now: &CodeId, waiting: bool) -> Option<RecoveryCodeNotice> {
        let version = u32::try_from(now.version).unwrap_or(u32::MAX);
        if self.sent.contains(now) {
            return if self.shown.as_ref() == Some(now) {
                Some(RecoveryCodeNotice::LastCodeActive { version })
            } else if self.unsettled(Some(now)) {
                None
            } else {
                Some(RecoveryCodeNotice::EarlierCodeActive { version })
            };
        }
        let changed = RecoveryCodeNotice::ChangedElsewhere {
            device: None,
            version,
        };
        match &self.known {
            Known::Code(known) if now.version < known.version => {
                Some(RecoveryCodeNotice::WentBack { version })
            }
            Known::Code(known) if now != known => Some(changed),
            Known::First if now.version > 0 => Some(changed),
            _ if self.shown.is_some() && !waiting && !self.unsettled(Some(now)) => {
                Some(RecoveryCodeNotice::LastCodeNotActive { version })
            }
            _ => None,
        }
    }

    fn joined(&mut self, now: &CodeId) {
        if self.known == Known::Joined {
            self.known = Known::Code(now.clone());
        }
    }

    /// The person knows that `now` counts. What that settles is done with.
    fn learned(&mut self, now: CodeId) {
        self.sent.retain(|c| c.version > now.version);
        self.known = Known::Code(now);
        self.told = None;
    }

    /// The last code shown is dropped, so the one `before` it is the last one again, unless the
    /// person learned meanwhile what became of it.
    fn put_back(&mut self, before: Option<&CodeId>) {
        let known = match &self.known {
            Known::Code(known) => known.version,
            Known::First | Known::Joined => 0,
        };
        self.shown = before
            .filter(|c| self.sent.contains(c) || c.version > known)
            .cloned();
    }
}

fn entry(s: &Session) -> String {
    account_entry(RECORD_PREFIX, &s.server_url, &s.email)
}

fn record(s: &Session) -> Result<Record, String> {
    store_get(&entry(s))?.map_or(Ok(Record::default()), |json| {
        serde_json::from_str(&json).map_err(|e| e.to_string())
    })
}

fn change<T>(s: &Session, f: impl FnOnce(&mut Record) -> T) -> Result<T, String> {
    static CHANGE: Mutex<()> = Mutex::new(());
    let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let before = record(s)?;
    let mut after = before.clone();
    let out = f(&mut after);
    if after != before {
        let json = serde_json::to_string(&after).map_err(|e| e.to_string())?;
        store_set(&entry(s), &json)?;
    }
    Ok(out)
}

/// [`change`] once the outcome is known. A record that stays behind claims less, not more.
fn settle(s: &Session, f: impl FnOnce(&mut Record)) {
    if let Err(e) = change(s, f) {
        tracing::warn!("recovery code: couldn't update the record: {e}");
    }
}

/// This device is new to the account: whatever code counts now is not news to it, and what is
/// stored for this address and email belongs to another account. The code is asked for later,
/// because a device that waits for approval can't ask yet.
pub(super) fn note_joined(s: &Session) {
    settle(s, |r| {
        *r = Record {
            known: Known::Joined,
            ..Record::default()
        }
    });
}

#[cfg(test)]
pub(super) fn has_just_joined(s: &Session) -> bool {
    record(s).is_ok_and(|r| r.known == Known::Joined)
}

/// When sync starts, and with every check of the device list: a new device asks once.
pub(super) async fn remember_after_joining(s: &Session) {
    if !record(s).is_ok_and(|r| r.known == Known::Joined) {
        return;
    }
    if let Ok(info) = info(s).await {
        settle(s, |r| r.joined(&CodeId::of(&info)));
    }
}

/// Part of forgetting an account on this device.
pub(super) fn forget_recovery_code_notices(server_url: &str, email: &str) -> Result<(), String> {
    let name = account_entry(RECORD_PREFIX, server_url, email);
    if store_get(&name)?.is_none() {
        return Ok(());
    }
    store_delete(&name, DELETE_REASON_OVERWRITE)
}

/// A code that was shown: the request that makes it the account's. The code itself is not kept.
/// No `Debug`: the request holds the code's `recovery_auth_key`.
struct Waiting {
    session: Session,
    id: CodeId,
    body: Zeroizing<Vec<u8>>,
    /// `Record::shown` before this code.
    before: Option<CodeId>,
}

/// Held while a code is sent and while one is made: one at a time.
static CHANGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

static WAITING: Mutex<Option<Arc<Waiting>>> = Mutex::new(None);

fn waiting_slot() -> std::sync::MutexGuard<'static, Option<Arc<Waiting>>> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

fn is_waiting(w: &Arc<Waiting>) -> bool {
    waiting_slot()
        .as_ref()
        .is_some_and(|now| Arc::ptr_eq(now, w))
}

/// Drop the code that waits, if it is still this one.
fn drop_waiting(w: &Arc<Waiting>) {
    waiting_slot().take_if(|now| Arc::ptr_eq(now, w));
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

    /// A relay without the route says so with an empty body. A page is something in between.
    fn lacks_route(&self) -> bool {
        matches!(self.status, 404 | 405) && self.body.is_empty()
    }

    /// The relay itself refused, before it changed anything. A server error, or an answer without
    /// the relay's own `code`, may come from something in between after the relay accepted.
    fn proves_refusal(&self) -> bool {
        match self.status {
            404 | 405 => self.lacks_route(),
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
            _ if self.lacks_route() => RecoveryCodeStop::RelayNeedsUpdate,
            (409, Some("key_epoch_stale")) => RecoveryCodeStop::KeyMismatch,
            (429, _) => RecoveryCodeStop::TooManyTries,
            (404 | 405 | 500..=599, _) => RecoveryCodeStop::Unreachable,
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

/// Whether the relay replaces recovery codes. One whose answer doesn't say so is too old.
async fn offered(s: &Session) -> Result<(), RecoveryCodeStop> {
    let resp = pair_http()
        .map_err(RecoveryCodeStop::failed)?
        .get(format!("{}/sync/info", base_url(&s.server_url)))
        .timeout(REPLY_WAIT)
        .send()
        .await
        .map_err(|_| RecoveryCodeStop::Unreachable)?;
    if !resp.status().is_success() {
        return Err(RecoveryCodeStop::Unreachable);
    }
    let body = capped_body(resp, MAX_REPLY_BYTES)
        .await
        .ok_or(RecoveryCodeStop::Unreachable)?;
    serde_json::from_slice::<serde_json::Value>(&body)
        .map_err(|_| RecoveryCodeStop::Unreachable)?
        .get("recovery_code")
        .and_then(serde_json::Value::as_u64)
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
    let asked = record(&s).map_err(RecoveryCodeStop::failed)?.known;
    let answer = match offered(&s).await {
        Ok(()) => info(&s).await,
        Err(why) => Err(why),
    };
    let now = answer.as_ref().ok().map(CodeId::of);
    let (r, current) = change(&s, |r| {
        // A code that became active meanwhile makes this answer an old one.
        let current = r.known == asked;
        if let Some(now) = now.as_ref().filter(|_| current) {
            r.joined(now);
            r.told = Some(now.clone());
        }
        (r.clone(), current)
    })
    .map_err(RecoveryCodeStop::failed)?;
    let waiting = waiting_for(&s).is_some_and(|w| r.known != Known::Code(w.id.clone()));
    let mut status = RecoveryCodeStatusDto {
        biometrics: biometrics_count(),
        problem: None,
        changed_at: None,
        waiting,
        last_code: r.last_code(now.as_ref()),
        notice: now
            .as_ref()
            .filter(|_| current)
            .and_then(|now| r.notice(now, waiting)),
    };
    match answer {
        Ok(info) => {
            if let Some(RecoveryCodeNotice::ChangedElsewhere { device, .. }) = &mut status.notice {
                *device = changed_by(&s, &info).await;
            }
            status.changed_at = info.changed_at;
        }
        Err(why) => status.problem = Some(why),
    }
    Ok(status)
}

/// The person read the notice that named `version`.
pub(super) fn dismiss_notice(version: u32) -> Result<(), String> {
    let s = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    let waiting = waiting_for(&s);
    change(&s, |r| {
        // Another answer arrived since: its own notice comes next.
        let Some(now) = r.told.clone().filter(|c| c.version == u64::from(version)) else {
            return;
        };
        let never_sent = r.never_sent();
        r.learned(now);
        if never_sent && waiting.is_some() || r.shown.as_ref().is_some_and(|c| r.sent.contains(c)) {
            return;
        }
        r.shown = None;
        if let Some(w) = &waiting {
            drop_waiting(w);
        }
    })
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
    let (code, id, body) = new_code(checked, &now, list.vault_key_epoch, version)?;
    // Without the record a restart couldn't say what became of the code, so it isn't shown.
    let before = change(&now, |r| r.shown.replace(id.clone())).map_err(RecoveryCodeStop::failed)?;
    *waiting_slot() = Some(Arc::new(Waiting {
        session: now,
        id,
        body,
        before,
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

type CodeAndRequest = (Zeroizing<[u8; 20]>, CodeId, Zeroizing<Vec<u8>>);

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
    let id = CodeId {
        version,
        wrap_hash: B64.encode(sha2::Sha256::digest(&wrap)),
    };
    Ok((code, id, Zeroizing::new(body)))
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
    let sent = change(&s, |r| {
        // Cancelled or signed out just now.
        if !is_waiting(&w) {
            return None;
        }
        let earlier = r.sent.contains(&w.id) || r.known == Known::Code(w.id.clone());
        if !earlier {
            r.sent.push(w.id.clone());
        }
        Some(earlier)
    });
    let earlier = match sent {
        Ok(Some(earlier)) => earlier,
        Ok(None) => return nothing_waits(&s),
        Err(e) => {
            return RecoveryCodeOutcome::NotActive {
                why: RecoveryCodeStop::failed(e),
                can_retry: true,
            }
        }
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
        // Only the relay's own answer names this code.
        if reply.status == 200 && reply.json().is_ok_and(|info| CodeId::of(&info) == w.id) {
            settle(&s, |r| {
                r.learned(w.id.clone());
                r.sent.clear();
                r.shown = None;
            });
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
    if unanswered || earlier {
        return RecoveryCodeOutcome::Unknown { why };
    }
    let mut can_retry = why.can_retry();
    settle(&s, |r| {
        can_retry &= is_waiting(&w);
        r.sent.retain(|c| *c != w.id);
        if !can_retry {
            r.put_back(w.before.as_ref());
        }
    });
    if !can_retry {
        drop_waiting(&w);
    }
    RecoveryCodeOutcome::NotActive { why, can_retry }
}

/// No code can be sent. Only a record that none was proves that the last one isn't active.
fn nothing_waits(s: &Session) -> RecoveryCodeOutcome {
    let why = RecoveryCodeStop::NoCode;
    match record(s).map(|r| r.last_code(None)) {
        Ok(Some(LastRecoveryCode::NeverSent)) => RecoveryCodeOutcome::NotActive {
            why,
            can_retry: false,
        },
        _ => RecoveryCodeOutcome::Unknown { why },
    }
}

/// The relay said that another code counts. That settles this one, whatever an earlier try did.
async fn replaced(s: &Session, w: &Arc<Waiting>) -> RecoveryCodeOutcome {
    drop_waiting(w);
    settle(s, |r| {
        r.sent.retain(|c| *c != w.id);
        r.shown = None;
    });
    let Ok(info) = info(s).await else {
        return RecoveryCodeOutcome::Replaced {
            device: None,
            this_device: false,
        };
    };
    let device = changed_by(s, &info).await;
    // Told here, so the notice needn't say it again.
    settle(s, |r| r.learned(CodeId::of(&info)));
    RecoveryCodeOutcome::Replaced {
        device,
        this_device: info.changed_by == Some(s.client_id),
    }
}

/// The person doesn't want the code that was shown. One that was sent stays on record, also while
/// the request is on its way.
pub(super) fn cancel() {
    let Some(w) = waiting_slot().take() else {
        return;
    };
    settle(&w.session, |r| {
        if !r.sent.contains(&w.id) && r.shown.as_ref() == Some(&w.id) {
            r.put_back(w.before.as_ref());
        }
    });
}
