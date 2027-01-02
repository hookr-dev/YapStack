// SPDX-License-Identifier: AGPL-3.0-only
//! N's staged pairing (CRYPTO_SPEC §15.4 "What N stages"). After step 12 the new session, its
//! account anchor, the number, the device name, and an id and key made for this pairing are
//! one sealed record, apart from the normal session, identity and anchors. Start-up, sync and
//! older apps see a signed-out device. Only the question in step 14 reads the record.
//!
//! The record is sealed like the session (`seal_standard` under a wrapping key kept in the
//! credential store) and written to its own file next to the session file, so one write
//! replaces it whole.

use base64::Engine;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use yapstack_crypto::pairing::RelayAddress;
use yapstack_crypto::roster::SignedRoster;
use yapstack_crypto::rotation::RotationError;
use zeroize::Zeroizing;

use crate::cache::*;
use crate::device_list::LIST_OF_ANOTHER_ACCOUNT;
use crate::identity::{load_identity_or_none_if_damaged, DeviceIdentity};
use crate::key_follow::{follow_for_pairing, FollowError};
use crate::pairing::*;
use crate::relay::base_url;
use crate::remembered::{anchor_account_name, clear_refusals, note_added};
use crate::saved_list::*;
use crate::secrets::*;
use crate::session_file::*;
use crate::types::Session;
use crate::B64;

const STAGED_KEY_ENTRY: &str = "pairing-staged-key-v1";
pub const STAGED_FILENAME: &str = "pairing-staged.enc";
const STAGED_DOMAIN: &[u8] = b"yapstack.pairing.staged.v1";
/// The relay's sign-in lasts 30 days from its last renewal (§15.4 "Not now").
const STAGED_LIFETIME_SECS: i64 = 30 * 24 * 60 * 60;

pub const SIGN_IN_AGAIN: &str =
    "Your Relay refused this device's sign-in. Sign in again, or make a new code.";
pub const OFFLINE: &str = "Couldn't reach your Relay. Try again when you're online.";
pub const PAIR_AGAIN: &str =
    "This pairing can't be finished any more. Make a new code on your other computer.";
pub const KNOWS_ANOTHER_ACCOUNT: &str = "This device knows another account at this address.";

/// Has no `Debug`: it holds the session's keys and tokens.
#[derive(Serialize, Deserialize)]
pub struct StagedRecord {
    /// The new session, not published. `sync_enabled` is false.
    pub session: Session,
    /// For the anchor: the list from the grant, and once confirmed the account's current one.
    pub roster: SignedRoster,
    pub number: String,
    pub name: String,
    /// The device id N had when the pairing began, or `None` if it had none. N was signed out
    /// then: reading a code needs that.
    pub started_with: Option<Uuid>,
    /// The id and key in `session` were made for this pairing and are copied on Yes.
    pub new_identity: bool,
    /// Yes saved the account's current key and list here: the point of no return.
    pub confirmed: bool,
    /// When the sign-in was made or last renewed, in Unix seconds.
    pub renewed_at: i64,
}

/// The question in step 14, for the screen.
#[derive(Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StagedQuestionDto {
    pub number: String,
    pub name: String,
    pub email: String,
    pub relay: String,
    /// The address the account is saved under, for "Forget that account".
    pub server_url: String,
}

/// A Yes that was refused, for the screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PairedYesRefusedDto {
    pub reason: String,
    /// This device knows another account at this address: forgetting it here is the way on,
    /// because a new code would stop at the same place.
    pub forget_first: bool,
}

/// Why the question couldn't be answered with Yes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YesStopped {
    /// The relay couldn't be reached, or didn't say what the account's key is. The question stays.
    Offline,
    /// The relay refused the sign-in (a password change, a removal). The record is gone.
    SignInAgain,
    /// A saved anchor names another account at this address. The record is gone.
    KnowsAnotherAccount,
    /// The record is gone, or was never there. Pair again.
    PairAgain,
    /// The device's storage couldn't be read or written. The question stays.
    StorageUnreadable,
}

impl YesStopped {
    pub fn refused(&self) -> PairedYesRefusedDto {
        PairedYesRefusedDto {
            reason: self.sentence().to_string(),
            forget_first: *self == Self::KnowsAnotherAccount,
        }
    }

    pub fn sentence(&self) -> &'static str {
        match self {
            Self::Offline => OFFLINE,
            Self::SignInAgain => SIGN_IN_AGAIN,
            Self::KnowsAnotherAccount => KNOWS_ANOTHER_ACCOUNT,
            Self::PairAgain => PAIR_AGAIN,
            Self::StorageUnreadable => STORAGE_UNREADABLE,
        }
    }
}

pub fn unix_now() -> i64 {
    let skew = clock_skew().as_secs() as i64;
    chrono::Utc::now().timestamp() + skew
}

// ----- Storage -----

fn staged_aad() -> Vec<u8> {
    yapstack_crypto::aead::lp(&[&[yapstack_crypto::VERSION], STAGED_DOMAIN])
}

fn staged_key(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
    let Some(b64) = app
        .renewal
        .store
        .get(STAGED_KEY_ENTRY)
        .map_err(unreadable)?
    else {
        return Ok(None);
    };
    let bytes = Zeroizing::new(
        B64.decode(b64.as_bytes())
            .map_err(|_| "The pairing record's key couldn't be read.".to_string())?,
    );
    let key: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| "The pairing record's key couldn't be read.".to_string())?;
    Ok(Some(Zeroizing::new(key)))
}

fn unreadable(why: String) -> String {
    tracing::warn!("sync: couldn't read what pairing needs: {why}");
    STORAGE_UNREADABLE.to_string()
}

/// The staged record, if there is one. [`STORAGE_UNREADABLE`] says nothing about the record; any
/// other error means it is there and can't be opened.
fn load_staged(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
) -> Result<Option<StagedRecord>, String> {
    let (Some(key), Some(blob)) = (
        staged_key(app)?,
        read_session_blob(&(app.staged_path)()?).map_err(unreadable)?,
    ) else {
        return Ok(None);
    };
    let json = Zeroizing::new(
        yapstack_crypto::aead::open_standard(&key, &blob, &staged_aad())
            .map_err(|_| "The pairing record couldn't be opened.".to_string())?,
    );
    serde_json::from_slice(&json)
        .map(Some)
        .map_err(|_| "The pairing record couldn't be read.".to_string())
}

/// Write the record whole, replacing any earlier one.
fn write_staged(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
    record: &StagedRecord,
) -> Result<(), String> {
    let key = match staged_key(app)? {
        Some(key) => key,
        None => {
            let key = Zeroizing::new(new_wrap_key());
            app.renewal.store.set(STAGED_KEY_ENTRY, &B64.encode(*key))?;
            key
        }
    };
    let json = Zeroizing::new(serde_json::to_vec(record).map_err(|e| e.to_string())?);
    write_sealed(&(app.staged_path)()?, &key, &json, &staged_aad())
}

fn delete_staged(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
) -> Result<(), String> {
    remove_session_blob(&(app.staged_path)()?, DELETE_REASON_PAIRING_RECORD)?;
    app.renewal
        .store
        .delete(STAGED_KEY_ENTRY, DELETE_REASON_PAIRING_RECORD)
}

/// Test seam: the record without the checks of [`stage`].
#[cfg(any(test, feature = "test-support"))]
pub mod unchecked {
    use super::*;

    pub fn load_staged(
        app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
    ) -> Result<Option<StagedRecord>, String> {
        super::load_staged(app)
    }

    pub fn write_staged(
        app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
        record: &StagedRecord,
    ) -> Result<(), String> {
        super::write_staged(app, record)
    }

    pub fn delete_staged(
        app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
    ) -> Result<(), String> {
        super::delete_staged(app)
    }
}

/// Test seam: a record that can't be opened.
#[cfg(any(test, feature = "test-support"))]
pub fn write_unreadable_staged(app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>) {
    let path = (app.staged_path)().unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"not a sealed record").unwrap();
    app.renewal
        .store
        .set(STAGED_KEY_ENTRY, &B64.encode([7u8; 32]))
        .unwrap();
}

/// Test seam: where Yes stops as if the app ended or a write failed.
#[cfg(any(test, feature = "test-support"))]
pub static FAIL_AT: std::sync::Mutex<Option<&'static str>> = std::sync::Mutex::new(None);

fn fails_at(point: &str) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    {
        *FAIL_AT.lock().unwrap_or_else(|e| e.into_inner()) == Some(point)
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        let _ = point;
        false
    }
}

/// Whether a record is staged. A record that can't be read counts, so that it isn't
/// silently replaced.
pub fn has_staged(app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>) -> bool {
    !matches!(load_staged(app), Ok(None))
}

// ----- The rules -----

/// §15.4: N goes on only if no session is signed in and its device id is the starting or the
/// staged one. An error means that couldn't be read, so the record has to stay. The caller
/// holds `session_store_lock`.
fn starting_point_holds_locked(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
    r: &StagedRecord,
) -> Result<bool, String> {
    if app
        .renewal
        .store
        .load_session_from_store()
        .map_err(unreadable)?
        .is_some()
    {
        return Ok(false);
    }
    let current = load_identity_or_none_if_damaged(&app.renewal.store)
        .map_err(unreadable)?
        .map(|id| id.client_id);
    Ok(current == r.started_with || current == Some(r.session.client_id))
}

fn expired(r: &StagedRecord) -> bool {
    unix_now().saturating_sub(r.renewed_at) >= STAGED_LIFETIME_SECS
}

fn refused(why: PairedAccountRefused) -> String {
    match why {
        PairedAccountRefused::OtherAccount => KNOWS_ANOTHER_ACCOUNT.to_string(),
        PairedAccountRefused::KeyOfAnotherAccount => LIST_OF_ANOTHER_ACCOUNT.to_string(),
        PairedAccountRefused::Mismatch => PAIR_AGAIN.to_string(),
        PairedAccountRefused::List(list) => format!("{} {PAIR_AGAIN}", list.sentence()),
    }
}

/// Step 12: stage the record, after the anchor check against what is saved now. An earlier
/// record is never replaced. Returns why it wasn't staged.
pub fn stage(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
    record: &StagedRecord,
) -> Result<(), StageRefused> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if has_staged(app) {
        return Err(StageRefused::Stop(PAIR_AGAIN.to_string()));
    }
    match check_paired_account_locked(&app.renewal.store, &record.session, &record.roster) {
        Ok(()) => {}
        Err(PairedAccountRefused::OtherAccount) => return Err(StageRefused::KnowsAnotherAccount),
        Err(why) => return Err(StageRefused::Stop(refused(why))),
    }
    write_staged(app, record).map_err(StageRefused::Stop)
}

#[derive(Debug, PartialEq, Eq)]
pub enum StageRefused {
    KnowsAnotherAccount,
    Stop(String),
}

/// The question to ask, if a record is staged and not yet confirmed. The error is
/// [`STORAGE_UNREADABLE`]: a question may be waiting. A damaged record has none.
pub fn staged_question(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
) -> Result<Option<StagedQuestionDto>, String> {
    let staged = match load_staged(app) {
        Err(e) if e == STORAGE_UNREADABLE => return Err(e),
        staged => staged.ok().flatten(),
    };
    Ok(staged.filter(|r| !r.confirmed).map(|r| StagedQuestionDto {
        number: r.number.clone(),
        name: r.name.clone(),
        email: r.session.email.clone(),
        relay: RelayAddress::from_saved(&r.session.server_url)
            .map(|a| a.shown().to_string())
            .unwrap_or_default(),
        server_url: r.session.server_url.clone(),
    }))
}

/// A sign-in to end at the relay. Erased on drop.
struct SignInToEnd {
    server_url: String,
    refresh_token: Zeroizing<String>,
}

impl SignInToEnd {
    fn of(r: &StagedRecord) -> Option<Self> {
        Some(Self {
            server_url: r.session.server_url.clone(),
            refresh_token: Zeroizing::new(r.session.refresh_token.clone()?),
        })
    }

    /// Ends it in the background, for callers that can't wait.
    fn end_later(self, app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>) {
        (app.spawn)(Box::pin(async move {
            end_sign_in(&self.server_url, &self.refresh_token).await;
        }));
    }
}

/// Drops the record and returns its sign-in. The caller holds `session_store_lock`.
fn drop_staged_locked(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
) -> Option<SignInToEnd> {
    let r = load_staged(app).ok().flatten();
    let _ = delete_staged(app);
    r.as_ref().and_then(SignInToEnd::of)
}

/// Drops the record and ends its sign-in. The caller holds `session_store_lock`.
fn drop_and_end_locked(app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>) {
    if let Some(s) = drop_staged_locked(app) {
        s.end_later(app);
    }
}

/// Answers serialised, so that one refresh token is never sent twice.
static ANSWERING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The relay's answer to a renewal.
#[derive(Deserialize)]
struct Renewed {
    access_token: Zeroizing<String>,
    refresh_token: Zeroizing<String>,
}

enum Renewal {
    Renewed(Renewed),
    Refused,
    Offline,
}

async fn renew(server_url: &str, refresh_token: &str) -> Renewal {
    let Ok(http) = pair_http() else {
        return Renewal::Offline;
    };
    let sent = http
        .post(format!("{}/auth/refresh", base_url(server_url)))
        .json(&serde_json::json!({ "refresh_token": refresh_token }))
        .send()
        .await;
    let Ok(resp) = sent else {
        return Renewal::Offline;
    };
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Renewal::Refused;
    }
    if !resp.status().is_success() {
        return Renewal::Offline;
    }
    match capped_body(resp, MAX_REPLY_BYTES).await {
        Some(body) => serde_json::from_slice(&body)
            .map(Renewal::Renewed)
            .unwrap_or(Renewal::Offline),
        None => Renewal::Offline,
    }
}

/// The account's key and list as they are now, for the record that was staged as `session` with
/// `roster` and shown under `name` (CRYPTO_SPEC §15.4). A relay that can't change keys leaves them.
async fn follow_since_pairing(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
    session: Session,
    roster: SignedRoster,
    name: &str,
) -> Result<(Session, SignedRoster), FollowError> {
    let lists =
        saved_lists_for_pairing(&app.renewal.store, &session).map_err(FollowError::Storage)?;
    let Some((now, list)) = follow_for_pairing(&session, &lists).await? else {
        return Ok((session, roster));
    };
    // The question named this device, and Yes answers what was shown.
    let still_named = list
        .devices
        .iter()
        .any(|d| d.client_id == now.client_id && shown_device_name(&d.label) == name);
    if !still_named {
        return Err(RotationError::NotListed.into());
    }
    Ok((now, list))
}

/// The record as it is now, if it still has this refresh token. Otherwise it was dropped, or is
/// another pairing's. The caller holds `session_store_lock`.
fn staged_with(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
    refresh_token: &str,
) -> Result<StagedRecord, YesStopped> {
    match load_staged(app) {
        Ok(Some(r)) if r.session.refresh_token.as_deref() == Some(refresh_token) => Ok(r),
        Err(e) if e == STORAGE_UNREADABLE => Err(YesStopped::StorageUnreadable),
        _ => Err(YesStopped::PairAgain),
    }
}

/// **Yes, start sync.** Renews the sign-in and saves the new tokens into the record, then asks for
/// the account's key and list and saves them into it with the confirmation. Under that lock it
/// checks the anchor, copies the identity, moves the anchor forward, and publishes the session last,
/// in the same locked step as deleting the record. The caller then starts sync as after any sign-in.
pub async fn answer_yes(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
) -> Result<(), YesStopped> {
    let _one = ANSWERING.lock().await;
    let first = {
        let _guard = session_store_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let r = match load_staged(app) {
            Ok(Some(r)) if !r.confirmed => r,
            Err(e) if e == STORAGE_UNREADABLE => return Err(YesStopped::StorageUnreadable),
            _ => return Err(YesStopped::PairAgain),
        };
        let holds =
            starting_point_holds_locked(app, &r).map_err(|_| YesStopped::StorageUnreadable)?;
        if expired(&r) || !holds {
            drop_and_end_locked(app);
            return Err(YesStopped::PairAgain);
        }
        r
    };
    let presented = first.session.refresh_token.clone().unwrap_or_default();
    let renewed = match renew(&first.session.server_url, &presented).await {
        Renewal::Renewed(r) => r,
        Renewal::Offline => return Err(YesStopped::Offline),
        Renewal::Refused => {
            let _guard = session_store_lock()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            staged_with(app, &presented)?;
            let _ = delete_staged(app);
            return Err(YesStopped::SignInAgain);
        }
    };
    let end_renewed = || {
        SignInToEnd {
            server_url: first.session.server_url.clone(),
            refresh_token: renewed.refresh_token.clone(),
        }
        .end_later(app);
    };
    // Without its record (a password sign-in drops it) the new sign-in has nowhere to go.
    let record_with = |refresh_token: &str| {
        let r = staged_with(app, refresh_token);
        if matches!(r, Err(YesStopped::PairAgain)) {
            end_renewed();
        }
        r
    };

    // The first write: the tokens, before the relay is asked anything more.
    let renewed_record = {
        let _guard = session_store_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // If it can't be read, it has the old token, which the relay answers again (§5.8).
        let mut r = record_with(&presented)?;
        r.session.bearer = renewed.access_token.to_string();
        r.session.refresh_token = Some(renewed.refresh_token.to_string());
        r.renewed_at = unix_now();
        if write_staged(app, &r).is_err() {
            // The old refresh token is spent, so the record can't be used again.
            end_renewed();
            let _ = delete_staged(app);
            return Err(YesStopped::PairAgain);
        }
        r
    };
    let StagedRecord {
        session,
        roster: staged_list,
        name,
        ..
    } = renewed_record;
    let followed = follow_since_pairing(app, session, staged_list.clone(), &name).await;

    let _guard;
    let (session, roster) = match followed {
        Ok(now) => {
            _guard = session_store_lock()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            now
        }
        Err(FollowError::TryLater(_)) => return Err(YesStopped::Offline),
        Err(FollowError::Storage(_)) => return Err(YesStopped::StorageUnreadable),
        Err(why) => {
            tracing::warn!("sync: the pairing can't be finished: {why:?}");
            let _guard = session_store_lock()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            record_with(&renewed.refresh_token)?;
            drop_and_end_locked(app);
            return Err(match why {
                // The relay's 403 here: the device was removed, which ends its sign-ins too.
                FollowError::Unauthorized | FollowError::NotAllowed => YesStopped::SignInAgain,
                _ => YesStopped::PairAgain,
            });
        }
    };
    let mut r = record_with(&renewed.refresh_token)?;
    if !starting_point_holds_locked(app, &r).map_err(|_| YesStopped::StorageUnreadable)? {
        drop_and_end_locked(app);
        return Err(YesStopped::PairAgain);
    }
    // The second write, and the point of no return.
    r.session = session;
    r.roster = roster;
    r.confirmed = true;
    if fails_at("confirm") || write_staged(app, &r).is_err() {
        return Err(YesStopped::StorageUnreadable);
    }
    if let Err(why) = check_paired_account_locked(&app.renewal.store, &r.session, &r.roster) {
        drop_and_end_locked(app);
        return Err(match why {
            PairedAccountRefused::OtherAccount => YesStopped::KnowsAnotherAccount,
            _ => YesStopped::PairAgain,
        });
    }
    let published = (|| -> Result<(), String> {
        if r.new_identity {
            store_identity(
                &app.renewal.store,
                &DeviceIdentity {
                    client_id: r.session.client_id,
                    device_sk_b64: r.session.device_sk_b64.clone(),
                },
            )?;
            forget_pairing_identity(&app.renewal.store);
        }
        if fails_at("anchor") {
            return Err("stopped".to_string());
        }
        if !knows_account(&app.renewal.store, &r.session)? {
            crate::recovery_record::note_joined(&app.renewal.store, &r.session);
        }
        store_anchor_with(
            &app.renewal.store,
            &r.session,
            Some(&r.roster),
            &members_of(&staged_list),
        )?;
        // The person answered without knowing of these.
        note_added(
            &app.renewal.store,
            &r.session,
            Some(&members_of(&staged_list)),
            &members_of(&r.roster),
        )?;
        if fails_at("publish") {
            return Err("stopped".to_string());
        }
        // Publishing is the last step.
        store_session_and_cache_locked(&app.renewal.store, &r.session)
    })();
    if published.is_err() {
        // The start-up rules settle a confirmed record that wasn't published: they drop it
        // and end its sign-in.
        return Err(YesStopped::PairAgain);
    }
    if fails_at("before-delete") {
        return Ok(());
    }
    // Signed in now. A record that can't be deleted is deleted at the next start, because its
    // session is the live one.
    let _ = delete_staged(app);
    // A new device that joined is a new request, not a declined or removed one (§15.10).
    let _ = clear_refusals(&app.renewal.store, &r.session.server_url, &r.session.email);
    (app.after_yes)();
    Ok(())
}

/// **No, it doesn't.** Ends the sign-in at the relay if it can, then deletes the record. If
/// the app stops before that, the question comes back.
pub async fn answer_no(app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>) {
    let _one = ANSWERING.lock().await;
    let Some(sign_in) = load_staged(app)
        .ok()
        .flatten()
        .as_ref()
        .and_then(SignInToEnd::of)
    else {
        let _ = delete_staged(app);
        return;
    };
    end_sign_in(&sign_in.server_url, &sign_in.refresh_token).await;
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // An id and key made for this pairing go with it; the next attempt makes new ones.
    if load_staged(app)
        .ok()
        .flatten()
        .is_some_and(|r| r.new_identity)
    {
        forget_pairing_identity(&app.renewal.store);
    }
    let _ = delete_staged(app);
}

/// At start (§15.4): a confirmed record is deleted if the live session is the one it
/// published, and otherwise dropped with its sign-in ended. An unconfirmed record stays only
/// while the starting point holds and its sign-in hasn't run out.
pub fn apply_start_rules(app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>) {
    let to_end = {
        let _guard = session_store_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let r = match load_staged(app) {
            Ok(Some(r)) => r,
            // Nothing staged: an id made for an attempt that stopped earlier stays for a retry.
            Ok(None) => return,
            // Asked again at the next start.
            Err(e) if e == STORAGE_UNREADABLE => return,
            Err(_) => {
                let _ = delete_staged(app);
                forget_pairing_identity(&app.renewal.store);
                return;
            }
        };
        if r.confirmed {
            // Without knowing who is signed in, ending the record's sign-in could end theirs.
            let Ok(live) = app
                .renewal
                .store
                .load_session_from_store()
                .map_err(unreadable)
            else {
                return;
            };
            let published = live.is_some_and(|s| {
                s.client_id == r.session.client_id
                    && s.tenant_id == r.session.tenant_id
                    && anchor_account_name(&s.server_url, &s.email)
                        == anchor_account_name(&r.session.server_url, &r.session.email)
            });
            let _ = delete_staged(app);
            forget_pairing_identity(&app.renewal.store);
            if published {
                return;
            }
            SignInToEnd::of(&r)
        } else if expired(&r) || matches!(starting_point_holds_locked(app, &r), Ok(false)) {
            let _ = delete_staged(app);
            // A dropped record's id isn't kept: the next attempt is a new device.
            forget_pairing_identity(&app.renewal.store);
            SignInToEnd::of(&r)
        } else {
            return;
        }
    };
    if let Some(s) = to_end {
        s.end_later(app);
    }
}

/// A sign-in with the password, a recovery or a new account replaces a staged pairing: the
/// record is dropped and its sign-in ended (§15.4). The device has its own id now, so an id
/// made for pairing goes too. Takes no lock, so it can be called with `session_store_lock`
/// held.
pub fn drop_staged_for_sign_in(app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>) {
    forget_pairing_identity(&app.renewal.store);
    if matches!(load_staged(app), Ok(None)) {
        return;
    }
    if let Some(s) = drop_staged_locked(app) {
        s.end_later(app);
    }
}
