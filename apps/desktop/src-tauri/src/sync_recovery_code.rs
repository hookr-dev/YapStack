//! A new recovery code (CRYPTO_SPEC §16.7, A14), made on any approved device after the owner
//! check. Three steps:
//!
//! 1. [`make`]: check the owner, check that this device holds the account's key, and return a
//!    new code. It isn't active: the old one still is.
//! 2. The person says they saved it.
//! 3. [`activate`]: the relay replaces the old code with it.
//!
//! The code waits in memory only. A stored marker says that one was shown, without the code, so
//! after a restart the app can say whether it became the active one.

use super::pairing::{capped_body, pair_http, shown_device_name, MAX_REPLY_BYTES};
use super::pairing_check::{
    biometrics_count, check_biometrics, check_password_wrap, password_keys, BiometricCheck,
    OwnerChecked, PasswordRefused,
};
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Why something didn't happen. Unless said otherwise, the old code still works.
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
    /// No code waits to be made active, for example after a restart. Make a new one.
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
    /// When the code was last replaced (RFC 3339). `None` for the code from sign-up.
    pub changed_at: Option<String>,
    /// A code was shown in this run of the app and still waits to be made active.
    pub waiting: bool,
    pub notice: Option<RecoveryCodeNotice>,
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
    /// The last code shown here is the active one, though its confirmation never arrived.
    LastCodeActive { version: u32 },
    /// The last code shown here is not active. The one before it still is.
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
    /// The new code isn't active, the old one still works. With `can_retry` the shown code can
    /// be tried again; otherwise it is void.
    #[serde(rename_all = "camelCase")]
    NotActive {
        why: RecoveryCodeStop,
        can_retry: bool,
    },
    /// The relay may have accepted the new code, but no answer arrived. Keep both codes, and
    /// try again: that is safe and settles it.
    Unknown { why: RecoveryCodeStop },
}

// ----- What is remembered -----

/// The last code shown here: its version, and the device it was made on. Not the code.
const SHOWN_PREFIX: &str = "recovery-code-shown-v1:";
/// The highest version the person knows about.
const KNOWN_PREFIX: &str = "recovery-code-known-v1:";

fn stored_version(prefix: &str, s: &Session) -> Result<Option<u64>, String> {
    Ok(store_get(&account_entry(prefix, &s.server_url, &s.email))?.and_then(|v| v.parse().ok()))
}

fn store_version(prefix: &str, s: &Session, version: u64) -> Result<(), String> {
    store_set(
        &account_entry(prefix, &s.server_url, &s.email),
        &version.to_string(),
    )
}

fn forget_version(prefix: &str, server_url: &str, email: &str) -> Result<(), String> {
    let name = account_entry(prefix, server_url, email);
    if store_get(&name)?.is_none() {
        return Ok(());
    }
    store_delete(&name, DELETE_REASON_OVERWRITE)
}

fn forget_shown(s: &Session) {
    if let Err(e) = forget_version(SHOWN_PREFIX, &s.server_url, &s.email) {
        tracing::warn!("recovery code: couldn't clear the marker: {e}");
    }
}

/// The waiting code is void: it was refused, or never sent.
fn unmark(w: &Waiting) {
    match w.shown_before {
        Some(before) => {
            if let Err(e) = store_version(SHOWN_PREFIX, &w.session, before) {
                tracing::warn!("recovery code: couldn't restore the marker: {e}");
            }
        }
        None => forget_shown(&w.session),
    }
}

/// Part of forgetting an account on this device.
pub(super) fn forget_recovery_code_notices(server_url: &str, email: &str) -> Result<(), String> {
    forget_version(SHOWN_PREFIX, server_url, email)?;
    forget_version(KNOWN_PREFIX, server_url, email)
}

fn shown_as(version: u64) -> u32 {
    u32::try_from(version).unwrap_or(u32::MAX)
}

/// A code that was shown and isn't active yet: the request that makes it so. The code itself
/// is not kept. No `Debug`: the request holds the code's `recovery_auth_key`.
struct Waiting {
    session: Session,
    version: u64,
    body: Zeroizing<Vec<u8>>,
    /// The marker that was there before, for an earlier code nobody was told about yet.
    shown_before: Option<u64>,
    /// The request was sent at least once without an answer, so the relay may have it.
    unanswered: AtomicBool,
}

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

/// Signing out. What was sent without an answer stays marked.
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
    offered(&s).await?;
    let info = info(&s).await?;
    let waiting = waiting_for(&s).is_some();
    Ok(RecoveryCodeStatusDto {
        biometrics: biometrics_count(),
        changed_at: info.changed_at.clone(),
        waiting,
        notice: notice(&s, &info, waiting).await?,
    })
}

async fn notice(
    s: &Session,
    info: &RecoveryCodeInfo,
    waiting: bool,
) -> Result<Option<RecoveryCodeNotice>, RecoveryCodeStop> {
    let version = shown_as(info.version);
    let here = info.changed_by == Some(s.client_id);
    let known = stored_version(KNOWN_PREFIX, s).map_err(RecoveryCodeStop::failed)?;
    if info.version > known.unwrap_or(0) && !here {
        return Ok(Some(RecoveryCodeNotice::ChangedElsewhere {
            device: changed_by(s, info).await,
            version,
        }));
    }
    if waiting {
        return Ok(None);
    }
    let shown = stored_version(SHOWN_PREFIX, s).map_err(RecoveryCodeStop::failed)?;
    Ok(shown.map(|shown| {
        if here && info.version == shown {
            RecoveryCodeNotice::LastCodeActive { version }
        } else {
            RecoveryCodeNotice::LastCodeNotActive { version }
        }
    }))
}

/// The person read the notice that named `version`.
pub(super) fn dismiss_notice(version: u32) -> Result<(), String> {
    let s = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    let known = stored_version(KNOWN_PREFIX, &s)?.unwrap_or(0);
    if u64::from(version) > known {
        store_version(KNOWN_PREFIX, &s, u64::from(version))?;
    }
    if waiting_for(&s).is_none() {
        forget_version(SHOWN_PREFIX, &s.server_url, &s.email)?;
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
    let version =
        info(&s).await?.version.checked_add(1).ok_or_else(|| {
            RecoveryCodeStop::failed("Your Relay sent an answer that can't be read.")
        })?;
    let now = current(&s)?;
    if now.vault_key_b64 != s.vault_key_b64 {
        return Err(RecoveryCodeStop::KeyMismatch);
    }
    let (code, body) = new_code(checked, &now, list.vault_key_epoch, version)?;
    let shown_before = stored_version(SHOWN_PREFIX, &now).map_err(RecoveryCodeStop::failed)?;
    // Without the marker a restart couldn't say what became of the code, so it isn't shown.
    store_version(SHOWN_PREFIX, &now, version).map_err(RecoveryCodeStop::failed)?;
    *waiting_slot() = Some(Arc::new(Waiting {
        session: now,
        version,
        body,
        shown_before,
        unanswered: AtomicBool::new(false),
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
    let not_active = |why: RecoveryCodeStop| RecoveryCodeOutcome::NotActive {
        can_retry: why.can_retry(),
        why,
    };
    let s = match signed_in() {
        Ok(s) => s,
        Err(why) => return not_active(why),
    };
    let Some(w) = waiting_for(&s) else {
        return not_active(RecoveryCodeStop::NoCode);
    };
    let mut why = RecoveryCodeStop::Unreachable;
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
                w.unanswered.store(true, Ordering::SeqCst);
                why = RecoveryCodeStop::Unreachable;
                continue;
            }
        };
        if reply.status == 200 {
            drop_waiting(&w);
            forget_shown(&s);
            if let Err(e) = store_version(KNOWN_PREFIX, &s, w.version) {
                tracing::warn!("recovery code: couldn't remember its version: {e}");
            }
            return RecoveryCodeOutcome::Active;
        }
        if reply.status == 409 && reply.code().as_deref() == Some("recovery_code_changed") {
            return replaced(&s, &w).await;
        }
        why = reply.refusal();
        if reply.status >= 500 {
            // A proxy can answer this after the relay accepted it.
            w.unanswered.store(true, Ordering::SeqCst);
            continue;
        }
        break;
    }
    if w.unanswered.load(Ordering::SeqCst) {
        return RecoveryCodeOutcome::Unknown { why };
    }
    if !why.can_retry() {
        drop_waiting(&w);
        unmark(&w);
    }
    not_active(why)
}

/// Another code took the version. That settles it, whatever an earlier try did.
async fn replaced(s: &Session, w: &Arc<Waiting>) -> RecoveryCodeOutcome {
    drop_waiting(w);
    forget_shown(s);
    let Ok(info) = info(s).await else {
        return RecoveryCodeOutcome::Replaced {
            device: None,
            this_device: false,
        };
    };
    let device = changed_by(s, &info).await;
    // Told here, so the notice needn't say it again.
    if let Err(e) = store_version(KNOWN_PREFIX, s, info.version) {
        tracing::warn!("recovery code: couldn't remember its version: {e}");
    }
    RecoveryCodeOutcome::Replaced {
        device,
        this_device: info.changed_by == Some(s.client_id),
    }
}

/// The person doesn't want the code that was shown. One that was sent without an answer stays
/// marked, so the status can still say whether it is the active one.
pub(super) fn cancel() {
    let Some(w) = waiting_slot().take() else {
        return;
    };
    if !w.unanswered.load(Ordering::SeqCst) {
        unmark(&w);
    }
}
