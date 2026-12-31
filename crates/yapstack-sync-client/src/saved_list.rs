// SPDX-License-Identifier: AGPL-3.0-only
//! What this install remembers about an account's signed device list (CRYPTO_SPEC §7.4): the
//! highest counter it has checked, and which list had it. It is kept in the session and, so
//! that it survives signing out, in the account's anchor. It only moves forward.

use std::collections::BTreeSet;
use std::sync::Mutex;

use serde::Serialize;
use uuid::Uuid;
use yapstack_crypto::roster::SignedRoster;

use base64::Engine as _;

use crate::cache::{cred_cache, load_session, STORAGE_UNREADABLE};
use crate::device_list::*;
use crate::recovery_record::note_joined;
use crate::relay::http_get_roster;
use crate::remembered::*;
use crate::secrets::*;
use crate::session_file::session_store_lock;
use crate::types::{same_account, Session};
use crate::B64;

/// Why a correctly signed list is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListRefused {
    /// Its counter is lower than the saved one.
    Older,
    /// It has the saved counter and other contents.
    Different,
    /// It has a device that a list this install saved for this address and email no longer
    /// had, in any account, forgotten or not.
    BringsBackRemoved,
    /// It is signed with another vault key than the saved one (CRYPTO_SPEC §16.2).
    OtherKey,
    /// It is signed with the saved key and names another epoch. A key has one epoch, so no
    /// backup explains this and nobody is asked to accept it.
    OtherEpoch,
}

impl ListRefused {
    /// Shown as it is, and recognised by `isDeviceListRefused` in `lib/sync.ts`.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::Older => {
                "The device list on your Relay is older than the one this device last \
                 checked."
            }
            Self::Different => {
                "The device list on your Relay doesn't match the one this device last \
                 checked."
            }
            Self::BringsBackRemoved => {
                "The device list on your Relay brings back a device that was removed \
                 from this account."
            }
            Self::OtherKey => {
                "The account on your Relay has a different key from the one this device last \
                 used."
            }
            Self::OtherEpoch => {
                "The device list on your Relay doesn't fit this account's key. Nothing was \
                 changed. Ask whoever runs the Relay."
            }
        }
    }

    /// For commands of a signed-in device, where signing in again is the way out.
    fn while_signed_in(self) -> String {
        if self == Self::OtherEpoch {
            return self.sentence().to_string();
        }
        format!(
            "{} Nothing was changed. If you restored the Relay from a backup, sign out and \
             sign in again.",
            self.sentence()
        )
    }
}

/// The furthest list known from every place it may be saved in.
#[derive(Debug, PartialEq, Eq)]
struct SavedList {
    counter: i64,
    /// Of the lists saved with that counter. Two of them can't both be right, so then no list
    /// with this counter is accepted.
    fingerprints: BTreeSet<String>,
}

impl SavedList {
    fn none() -> Self {
        Self {
            counter: -1,
            fingerprints: BTreeSet::new(),
        }
    }

    fn include(&mut self, counter: i64, fingerprint: Option<&str>) {
        if counter > self.counter {
            self.counter = counter;
            self.fingerprints.clear();
        }
        if counter == self.counter {
            self.fingerprints.extend(fingerprint.map(str::to_owned));
        }
    }

    fn check(&self, counter: i64, fingerprint: &str) -> Result<(), ListRefused> {
        if counter < self.counter {
            return Err(ListRefused::Older);
        }
        if counter == self.counter && self.fingerprints.iter().any(|f| f != fingerprint) {
            return Err(ListRefused::Different);
        }
        Ok(())
    }
}

// ----- Anchors, and the spellings they may be saved under -----

/// What stands for the vault key of `s` in an anchor: the public key of its device lists.
fn list_key(s: &Session) -> Option<String> {
    let key = zeroize::Zeroizing::new(s.vault_key().ok()?);
    Some(B64.encode(roster_verifying_pub(&key)))
}

/// CRYPTO_SPEC §16.2, for one anchor. Without a `list_key` there is nothing to compare.
fn check_key(a: &AccountAnchor, s: &Session) -> Result<(), ListRefused> {
    check_saved_key(a.list_key.as_deref(), a.epoch, s)
}

fn check_saved_key(saved: Option<&str>, epoch: u32, s: &Session) -> Result<(), ListRefused> {
    match saved {
        Some(key) if Some(key) != list_key(s).as_deref() => Err(ListRefused::OtherKey),
        Some(_) if epoch != s.epoch => Err(ListRefused::OtherEpoch),
        _ => Ok(()),
    }
}

/// At start, on a signed-in install: give the account's anchors the key of the session, if an
/// earlier version saved them without one.
pub fn fill_list_key(store: &impl SessionStore) -> Result<(), String> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(s) = store.load_session_from_store()? else {
        return Ok(());
    };
    for name in anchor_names(&s.server_url, &s.email) {
        let Some(json) = store.get(&name)? else {
            continue;
        };
        let mut a: AccountAnchor = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        if a.tenant_id == s.tenant_id && a.list_key.is_none() {
            a.list_key = list_key(&s);
            a.epoch = s.epoch;
            let json = serde_json::to_string(&a).map_err(|e| e.to_string())?;
            store.set(&name, &json)?;
        }
    }
    Ok(())
}

fn load_anchors(
    store: &impl SecretStore,
    server_url: &str,
    email: &str,
) -> Result<Vec<AccountAnchor>, String> {
    let mut anchors = Vec::new();
    for name in anchor_names(server_url, email) {
        // The first thing a sign-in reads, so the person is told in words.
        let entry = store.get(&name).map_err(|e| {
            tracing::warn!("sync: couldn't read a saved account: {e}");
            STORAGE_UNREADABLE.to_string()
        })?;
        if let Some(json) = entry {
            anchors.push(serde_json::from_str(&json).map_err(|e| e.to_string())?);
        }
    }
    Ok(anchors)
}

/// Whether this device has a saved anchor, not a forgotten one, for the session's account.
pub fn knows_account(store: &impl SecretStore, s: &Session) -> Result<bool, String> {
    Ok(load_anchors(store, &s.server_url, &s.email)?
        .iter()
        .any(|a| !a.forgotten && a.tenant_id == s.tenant_id))
}

/// Mark every anchor of the account forgotten, in every spelling. Routine sign-out MUST NOT.
pub fn forget_account_anchor(
    store: &impl SecretStore,
    server_url: &str,
    email: &str,
) -> Result<(), String> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for name in anchor_names(server_url, email) {
        if let Some(json) = store.get(&name)? {
            let mut anchor: AccountAnchor =
                serde_json::from_str(&json).map_err(|e| e.to_string())?;
            anchor.forgotten = true;
            let json = serde_json::to_string(&anchor).map_err(|e| e.to_string())?;
            store.set(&name, &json)?;
        }
    }
    // What this device noted about the account goes with it.
    forget_notices(store, server_url, email)
}

/// Whether a forgotten anchor belongs to the account `s` signed in to: the same tenant, or the
/// same salt. This holds for a password sign-in only: there a relay that serves an old list
/// must serve the old salt, or the vault key that signed it would not unwrap. A recovery code
/// unwraps the vault key without the salt, so there the relay can choose both, and only a
/// list that names its tenant ties the sign-in to one account.
fn forgotten_matches(a: &AccountAnchor, s: &Session) -> bool {
    let salt = |b64: &Option<String>| b64.as_deref().and_then(|v| B64.decode(v).ok());
    a.tenant_id == s.tenant_id
        || salt(&a.salt_enc_b64).is_some_and(|v| Some(v) == salt(&s.salt_enc_b64))
}

fn members_of(roster: &SignedRoster) -> Vec<AnchorMember> {
    roster
        .devices
        .iter()
        .map(|d| AnchorMember {
            fingerprint: B64
                .decode(d.ed25519_pub.as_bytes())
                .map(|key| sha256_fingerprint(&key))
                .unwrap_or_else(|_| d.ed25519_pub.clone()),
            label: d.label.clone(),
        })
        .collect()
}

/// The members and removed devices of the furthest saved list of `tenant`, if they are known.
pub fn saved_members(
    store: &impl SecretStore,
    server_url: &str,
    email: &str,
    tenant: Option<Uuid>,
) -> Result<(Option<Vec<AnchorMember>>, Vec<AnchorMember>), String> {
    let anchors = load_anchors(store, server_url, email)?
        .into_iter()
        .filter(|a| tenant.is_none_or(|t| a.tenant_id == t));
    Ok(furthest_members(anchors))
}

fn furthest_members(
    anchors: impl Iterator<Item = AccountAnchor>,
) -> (Option<Vec<AnchorMember>>, Vec<AnchorMember>) {
    let best = anchors.max_by_key(|a| (a.roster_counter, a.members.is_some()));
    best.map(|a| (a.members, a.removed)).unwrap_or_default()
}

fn without(list: Vec<AnchorMember>, members: &[AnchorMember]) -> Vec<AnchorMember> {
    list.into_iter()
        .filter(|d| !members.iter().any(|m| m.fingerprint == d.fingerprint))
        .collect()
}

/// Write the canonical anchor from `s`. With the list it saves, the members are kept and a
/// device that left them is remembered as removed. Without, both stay as they were.
pub fn store_anchor(
    store: &impl SecretStore,
    s: &Session,
    roster: Option<&SignedRoster>,
) -> Result<(), String> {
    let (old_members, old_removed) =
        saved_members(store, &s.server_url, &s.email, Some(s.tenant_id))?;
    let (members, removed) = match roster {
        Some(roster) => {
            let members = members_of(roster);
            let mut removed = old_removed;
            for d in without(old_members.unwrap_or_default(), &members) {
                if !removed.iter().any(|r| r.fingerprint == d.fingerprint) {
                    removed.push(d);
                }
            }
            let removed = without(removed, &members);
            (Some(members), removed)
        }
        None => (old_members, old_removed),
    };
    let anchor = AccountAnchor {
        tenant_id: s.tenant_id,
        epoch: s.epoch,
        salt_enc_b64: s.salt_enc_b64.clone(),
        roster_counter: s.roster_counter,
        roster_fingerprint: s.roster_fingerprint.clone(),
        list_key: list_key(s),
        members,
        removed,
        forgotten: false,
    };
    let json = serde_json::to_string(&anchor).map_err(|e| e.to_string())?;
    store.set(&anchor_account_name(&s.server_url, &s.email), &json)
}

/// Save `s` as the only baseline of its account: a new account, or one whose list the person
/// accepted after a restore.
pub fn replace_account_anchor(
    store: &impl SecretStore,
    s: &Session,
    roster: &SignedRoster,
) -> Result<(), String> {
    store_anchor(store, s, Some(roster))?;
    for name in anchor_names(&s.server_url, &s.email).iter().skip(1) {
        store.delete(name, DELETE_REASON_OVERWRITE)?;
    }
    Ok(())
}

/// Whether `served` is not the salt this device knows for the account (§3.2-C3). `false` on a
/// device that knows none. A relay that was set up again has another account under the same
/// address and email, so one of several is enough, but one account has one salt.
pub fn salt_is_unexpected(
    store: &impl SessionStore,
    server_url: &str,
    email: &str,
    served: &[u8],
) -> Result<bool, String> {
    let mut known: Vec<(Uuid, Vec<u8>)> = load_anchors(store, server_url, email)?
        .into_iter()
        .filter(|a| !a.forgotten)
        .filter_map(|a| Some((a.tenant_id, B64.decode(a.salt_enc_b64?).ok()?)))
        .collect();
    if known.is_empty() {
        let session = load_session(store)?.filter(|s| is_account(s, server_url, email));
        known.extend(session.and_then(|s| Some((s.tenant_id, B64.decode(s.salt_enc_b64?).ok()?))));
    }
    let contradictory = known
        .iter()
        .any(|(tenant, salt)| known.iter().any(|(t, s)| t == tenant && s != salt));
    Ok(contradictory || (!known.is_empty() && !known.iter().any(|(_, s)| s == served)))
}

fn is_account(s: &Session, server_url: &str, email: &str) -> bool {
    anchor_account_name(&s.server_url, &s.email) == anchor_account_name(server_url, email)
}

pub fn store_session_and_cache_locked(
    store: &impl SessionStore,
    s: &Session,
) -> Result<(), String> {
    store.store_session_to_store_locked(s)?;
    let mut g = cred_cache().write().unwrap_or_else(|e| e.into_inner());
    g.session = Some(s.clone());
    g.loaded = true;
    Ok(())
}

// ----- Moving forward -----

/// Everything saved about the account `s` is signed in to. The session names its account, so
/// an anchor of another one, from before the relay was set up again, says nothing about it.
fn saved_for_session(store: &impl SecretStore, s: &Session) -> Result<SavedList, String> {
    let mut saved = SavedList::none();
    saved.include(s.roster_counter, s.roster_fingerprint.as_deref());
    for a in load_anchors(store, &s.server_url, &s.email)? {
        if a.tenant_id == s.tenant_id {
            saved.include(a.roster_counter, a.roster_fingerprint.as_deref());
        }
    }
    Ok(saved)
}

enum ListSource {
    /// Read from the relay.
    Served,
    /// Signed by this device and accepted by the relay.
    Uploaded,
}

/// Compare a verified list with what is saved at this moment and save it, in one step under
/// the session lock. `account` is the session the command started with. Returns the session
/// as it is now, and why the list was refused if it was.
fn save_list(
    store: &impl SessionStore,
    account: &Session,
    roster: &SignedRoster,
    fingerprint: &str,
    source: ListSource,
) -> Result<(Session, Result<(), ListRefused>), String> {
    let counter = roster.counter as i64;
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut s = store
        .load_session_from_store()?
        .filter(|s| same_account(s, account))
        .ok_or_else(|| "The sign-in changed meanwhile. Try again.".to_string())?;
    if roster.vault_key_epoch != s.epoch {
        return Ok((s, Err(ListRefused::OtherEpoch)));
    }
    match (
        saved_for_session(store, &s)?.check(counter, fingerprint),
        source,
    ) {
        (Ok(()), source) => {
            let (before, _) = saved_members(store, &s.server_url, &s.email, Some(s.tenant_id))?;
            s.roster_counter = counter;
            s.roster_fingerprint = Some(fingerprint.to_owned());
            store_session_and_cache_locked(store, &s)?;
            store_anchor(store, &s, Some(roster))?;
            // Only a list read from the relay can name a device another device added
            // (CRYPTO_SPEC §15.9).
            if matches!(source, ListSource::Served) {
                note_added(store, &s, before.as_deref(), &members_of(roster))?;
            }
            Ok((s, Ok(())))
        }
        // Another command has already saved a newer one.
        (Err(ListRefused::Older), ListSource::Uploaded) => Ok((s, Ok(()))),
        (Err(refused), _) => Ok((s, Err(refused))),
    }
}

/// GET the current list, verify it, and move what is saved forward before anything is signed
/// on top of it (§5.4 approval, §5.7 removal; CRYPTO_SPEC §7.5 step 2 and §7.4). Fails if the
/// relay's plain counter disagrees with the signed one. The returned counter is the signed one.
pub async fn reanchor_roster(
    store: &impl SessionStore,
    session: &mut Session,
    vault_key: &[u8; 32],
) -> Result<SignedRoster, String> {
    read_and_save_list(store, session, vault_key)
        .await
        .map_err(|e| match e {
            ListNotRead::NoAnswer(e) | ListNotRead::Refused(e) => e,
        })
}

/// Why [`read_and_save_list`] failed.
pub enum ListNotRead {
    /// The relay didn't serve a list. The error is [`http_get_roster`]'s, not for the screen.
    NoAnswer(String),
    /// The list, or what is saved, was refused, and this says why.
    Refused(String),
}

impl From<String> for ListNotRead {
    fn from(why: String) -> Self {
        Self::Refused(why)
    }
}

/// [`reanchor_roster`], for a caller that has its own words for a relay that doesn't answer.
pub async fn read_and_save_list(
    store: &impl SessionStore,
    session: &mut Session,
    vault_key: &[u8; 32],
) -> Result<SignedRoster, ListNotRead> {
    let mut retried = false;
    loop {
        let before = saved_for_session(store, session)?.counter;
        let fetched = http_get_roster(session)
            .await
            .map_err(ListNotRead::NoAnswer)?;
        let (roster, fingerprint) = verify_roster_signed(
            Some(&fetched.device_list),
            Some(&fetched.signature),
            vault_key,
        )?;
        check_relay_counter_matches_signed(fetched.counter, roster.counter)?;
        let counter = roster.counter as i64;
        let (now, result) = save_list(store, session, &roster, &fingerprint, ListSource::Served)?;
        *session = now;
        match result {
            Ok(()) => return Ok(roster),
            // Another command saved a newer list while this answer was on its way.
            Err(ListRefused::Older) if !retried && counter >= before => retried = true,
            Err(refused) => return Err(refused.while_signed_in().into()),
        }
    }
}

/// Save the list this device signed, once the relay has accepted it.
pub fn save_uploaded_list(
    store: &impl SessionStore,
    session: &mut Session,
    roster: &SignedRoster,
    fingerprint: &str,
) -> Result<(), String> {
    let (now, result) = save_list(store, session, roster, fingerprint, ListSource::Uploaded)?;
    *session = now;
    result.map_err(ListRefused::while_signed_in)
}

/// Write the anchor from a session, without moving it back.
pub fn persist_account_anchor(store: &impl SecretStore, s: &Session) -> Result<(), String> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let saved = saved_for_session(store, s)?;
    let mut s = s.clone();
    s.roster_counter = saved.counter;
    let mut fingerprints = saved.fingerprints.into_iter();
    s.roster_fingerprint = fingerprints.next();
    if fingerprints.next().is_some() {
        return Ok(()); // Two that contradict each other stay as they are.
    }
    store_anchor(store, &s, None)
}

/// Before signing out: an anchor that exists only under an older spelling gets its current
/// name, because the spelling it was saved with is known for certain only now.
pub fn rename_account_anchor(store: &impl SecretStore, s: &Session) -> Result<(), String> {
    let current = anchor_account_name(&s.server_url, &s.email);
    if store.get(&current)?.is_some() || load_anchors(store, &s.server_url, &s.email)?.is_empty() {
        return Ok(());
    }
    persist_account_anchor(store, s)
}

// ----- Signing in -----

/// How a device on a refused list compares with the list this install saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ServedDeviceMark {
    /// On the saved list too.
    Known,
    /// Not on the saved list, and not known as removed.
    New,
    /// It left a list this install saved, and this list brings it back.
    Removed,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServedDevice {
    pub name: String,
    pub fingerprint: String,
    pub mark: ServedDeviceMark,
}

/// The list a sign-in was refused for, compared with the saved one, for the person to decide.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RefusedDeviceListDto {
    pub devices: Vec<ServedDevice>,
    /// Names on the saved list that are not on this one.
    pub missing: Vec<String>,
    /// False when the saved list's devices are not known (saved by an earlier version). Then
    /// every device is marked `known` and nothing is `missing`.
    pub saved_members_known: bool,
    pub brings_back_removed: bool,
    /// It is signed with another vault key than the saved list.
    pub other_key: bool,
}

/// The list a sign-in was refused for. The person can accept exactly that one.
struct RefusedList {
    account: String,
    fingerprint: String,
    list_key: Option<String>,
    accepted: bool,
    shown: RefusedDeviceListDto,
}

static REFUSED_LIST: Mutex<Option<RefusedList>> = Mutex::new(None);

fn compare_with_saved(
    roster: &SignedRoster,
    saved: Option<Vec<AnchorMember>>,
    removed: &[AnchorMember],
    other_key: bool,
) -> RefusedDeviceListDto {
    let served = members_of(roster);
    let known = saved.is_some();
    let saved = saved.unwrap_or_default();
    let has = |list: &[AnchorMember], d: &AnchorMember| {
        list.iter().any(|m| m.fingerprint == d.fingerprint)
    };
    let devices: Vec<ServedDevice> = served
        .iter()
        .map(|d| ServedDevice {
            name: d.label.clone(),
            fingerprint: d.fingerprint.clone(),
            mark: if has(removed, d) {
                ServedDeviceMark::Removed
            } else if !known || has(&saved, d) {
                ServedDeviceMark::Known
            } else {
                ServedDeviceMark::New
            },
        })
        .collect();
    RefusedDeviceListDto {
        brings_back_removed: devices.iter().any(|d| d.mark == ServedDeviceMark::Removed),
        missing: without(saved, &served)
            .into_iter()
            .map(|d| d.label)
            .collect(),
        saved_members_known: known,
        other_key,
        devices,
    }
}

/// The list the last sign-in was refused for, if there is one.
pub fn refused_device_list() -> Option<RefusedDeviceListDto> {
    REFUSED_LIST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|r| r.shown.clone())
}

/// The person says the relay was restored from a backup. The next sign-in takes the list the
/// last one was refused for, and no other. A list that brings back a removed device or has
/// another key needs `bring_back_removed`, so that is the person's own choice.
pub fn accept_refused_list(bring_back_removed: bool) -> Result<(), String> {
    let mut refused = REFUSED_LIST.lock().unwrap_or_else(|e| e.into_inner());
    let refused = refused.as_mut().ok_or("Sign in first.")?;
    if refused.shown.brings_back_removed && !bring_back_removed {
        return Err("This list brings back a removed device. Confirm that first.".to_string());
    }
    if refused.shown.other_key && !bring_back_removed {
        return Err("This account has a different key. Confirm that first.".to_string());
    }
    refused.accepted = true;
    Ok(())
}

/// Store a new sign-in, with the verified list it came with, unless that list is older than
/// or different from what this install saved for the same account, has another key, or brings
/// back a device a saved list lost. Nothing is stored then, and the restore prompt can take
/// exactly that list.
///
/// The caller has checked that the list is signed for `session.tenant_id`, so an anchor of an
/// account that was on this address before the relay was set up again does not count for the
/// list. Its key does, until the person forgets that account. The first list of an account
/// names no tenant (`first_list`), so then every anchor counts.
///
/// `after` is what the app itself does once the sign-in is stored. It runs with
/// `session_store_lock` and the lock on the refused list held, so it must not take the first or
/// call `accept_refused_list`, `refused_device_list` or `store_signed_in`.
pub fn store_signed_in(
    store: &impl SessionStore,
    session: &Session,
    roster: &SignedRoster,
    first_list: bool,
    after: impl FnOnce(),
) -> Result<(), String> {
    let account = anchor_account_name(&session.server_url, &session.email);
    let fingerprint = session.roster_fingerprint.clone().unwrap_or_default();
    let mut refused_list = REFUSED_LIST.lock().unwrap_or_else(|e| e.into_inner());
    let accepted = refused_list.take().is_some_and(|r| {
        r.accepted
            && r.account == account
            && r.fingerprint == fingerprint
            && r.list_key == list_key(session)
    });

    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // What the list this device saved last for this account held, before this one replaces it:
    // a device added while it was signed out is noticed too (CRYPTO_SPEC §15.9).
    let (before, _) = saved_members(
        store,
        &session.server_url,
        &session.email,
        Some(session.tenant_id),
    )?;
    // Remembered before anything is stored: whether this device ever knew the account.
    let knew_account = knows_account(store, session)?;
    if accepted {
        store_session_and_cache_locked(store, session)?;
        replace_account_anchor(store, session, roster)?;
        if !knew_account {
            note_joined(store, session);
        }
        note_added(store, session, before.as_deref(), &members_of(roster))?;
        after();
        return clear_refusals(store, &session.server_url, &session.email);
    }
    let anchors = load_anchors(store, &session.server_url, &session.email)?;
    // Every device a saved list lost, in any account at this address and email, forgotten or
    // not. This device's own key coming back is a recovery, not a threat.
    let mut removed: Vec<AnchorMember> = Vec::new();
    for d in anchors.iter().flat_map(|a| a.removed.iter()) {
        let own = session.device_fingerprint.as_deref() == Some(d.fingerprint.as_str());
        if !own && !removed.iter().any(|r| r.fingerprint == d.fingerprint) {
            removed.push(d.clone());
        }
    }
    let brings_back_removed = members_of(roster)
        .iter()
        .any(|d| removed.iter().any(|r| r.fingerprint == d.fingerprint));
    let settled: Vec<Uuid> = anchors
        .iter()
        .filter(|a| a.forgotten || a.list_key.is_some())
        .map(|a| a.tenant_id)
        .collect();
    // A first list names no tenant, so every anchor counts for it, forgotten or not. A
    // forgotten anchor counts for another list of the same account (`forgotten_matches`).
    let (counting, others): (Vec<AccountAnchor>, Vec<AccountAnchor>) =
        anchors.into_iter().partition(|a| {
            first_list
                || if a.forgotten {
                    forgotten_matches(a, session)
                } else {
                    a.tenant_id == session.tenant_id
                }
        });
    // The relay chooses the tenant it names, so the key is compared with the other anchors too,
    // unless the person has forgotten them (CRYPTO_SPEC §16.2).
    let others: Vec<AccountAnchor> = others.into_iter().filter(|a| !a.forgotten).collect();
    let mut saved = SavedList::none();
    for a in &counting {
        saved.include(a.roster_counter, a.roster_fingerprint.as_deref());
    }
    let live = store
        .load_session_from_store()?
        .filter(|s| is_account(s, &session.server_url, &session.email));
    if let Some(s) = live
        .as_ref()
        .filter(|s| first_list || s.tenant_id == session.tenant_id)
    {
        saved.include(s.roster_counter, s.roster_fingerprint.as_deref());
    }
    let mut keys: Vec<ListRefused> = counting
        .iter()
        .chain(&others)
        .filter_map(|a| check_key(a, session).err())
        .collect();
    // An anchor that couldn't be completed at start has no key. The session it belongs to does.
    if let Some(s) = live.filter(|s| !settled.contains(&s.tenant_id)) {
        keys.extend(check_saved_key(list_key(&s).as_deref(), s.epoch, session).err());
    }
    if keys.contains(&ListRefused::OtherEpoch) {
        return Err(ListRefused::OtherEpoch.sentence().to_string());
    }
    let other_key = !keys.is_empty();
    let checked = saved.check(session.roster_counter, &fingerprint);
    let refused = match checked {
        _ if other_key => Some(ListRefused::OtherKey),
        Err(refused) => Some(refused),
        Ok(()) if brings_back_removed => Some(ListRefused::BringsBackRemoved),
        Ok(()) => None,
    };
    if let Some(refused) = refused {
        // The list this device saved, for the person to compare with.
        let known = if counting.is_empty() {
            others
        } else {
            counting
        };
        let (members, _) = furthest_members(known.into_iter());
        *refused_list = Some(RefusedList {
            account,
            fingerprint,
            list_key: list_key(session),
            accepted: false,
            shown: compare_with_saved(roster, members, &removed, other_key),
        });
        return Err(refused.sentence().to_string());
    }
    store_session_and_cache_locked(store, session)?;
    store_anchor(store, session, Some(roster))?;
    if !knew_account {
        note_joined(store, session);
    }
    note_added(store, session, before.as_deref(), &members_of(roster))?;
    after();
    // A new sign-in is a new request to join (CRYPTO_SPEC §15.10).
    clear_refusals(store, &session.server_url, &session.email)
}

// ----- Pairing -----

/// Why an account handed over by pairing doesn't fit what this install saved for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairedAccountRefused {
    /// A saved anchor at this address and email names another account (CRYPTO_SPEC §15.4).
    OtherAccount,
    /// The salt or the vault key isn't the saved one.
    Mismatch,
    List(ListRefused),
}

/// CRYPTO_SPEC §15.4 and §15.7: a paired session and its list against the anchors saved for
/// its address and email, as they are now. The caller holds `session_store_lock`, so this
/// compares with the anchor as it was before the caller writes anything.
///
/// - An anchor that isn't forgotten counts. If it names another tenant, pairing stops.
/// - A forgotten anchor counts only for its own tenant (the list from a grant always names
///   the real tenant, so the first-list case doesn't arise).
/// - For an anchor that counts: the salt and the vault key are the same (§16.2), and the list
///   isn't older or different at the same counter.
/// - A device that any anchor saw removed, forgotten or not, may not come back. This
///   device's own key is a recovery, not a threat.
pub fn check_paired_account_locked(
    store: &impl SecretStore,
    session: &Session,
    roster: &SignedRoster,
) -> Result<(), PairedAccountRefused> {
    let anchors = load_anchors(store, &session.server_url, &session.email)
        .map_err(|_| PairedAccountRefused::Mismatch)?;
    if anchors
        .iter()
        .any(|a| !a.forgotten && a.tenant_id != session.tenant_id)
    {
        return Err(PairedAccountRefused::OtherAccount);
    }
    let salt = |b64: &Option<String>| b64.as_deref().and_then(|v| B64.decode(v).ok());
    let mut saved = SavedList::none();
    for a in anchors.iter().filter(|a| a.tenant_id == session.tenant_id) {
        let salt_differs =
            a.salt_enc_b64.is_some() && salt(&a.salt_enc_b64) != salt(&session.salt_enc_b64);
        if salt_differs || check_key(a, session).is_err() {
            return Err(PairedAccountRefused::Mismatch);
        }
        saved.include(a.roster_counter, a.roster_fingerprint.as_deref());
    }
    let fingerprint = session.roster_fingerprint.as_deref().unwrap_or_default();
    saved
        .check(session.roster_counter, fingerprint)
        .map_err(PairedAccountRefused::List)?;
    let own = session.device_fingerprint.as_deref();
    let brings_back = members_of(roster).iter().any(|d| {
        own != Some(d.fingerprint.as_str())
            && anchors
                .iter()
                .flat_map(|a| a.removed.iter())
                .any(|r| r.fingerprint == d.fingerprint)
    });
    if brings_back {
        return Err(PairedAccountRefused::List(ListRefused::BringsBackRemoved));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_list_only_moves_forward() {
        let mut saved = SavedList::none();
        assert_eq!(
            saved.check(0, "a"),
            Ok(()),
            "nothing saved: the first list is taken"
        );
        saved.include(5, Some("a"));
        saved.include(3, Some("b"));
        assert_eq!(saved.check(4, "c"), Err(ListRefused::Older));
        assert_eq!(saved.check(5, "a"), Ok(()));
        assert_eq!(saved.check(5, "b"), Err(ListRefused::Different));
        assert_eq!(saved.check(6, "b"), Ok(()));
        // Two saved lists with one counter can't both be right: neither is taken again.
        saved.include(5, Some("b"));
        assert_eq!(saved.check(5, "a"), Err(ListRefused::Different));
        assert_eq!(saved.check(6, "a"), Ok(()));
    }

    use crate::cache::tests::{empty_cache, Flaky};
    use crate::recovery_record::{record, Known};
    use crate::test_support::sample_session;
    use yapstack_crypto::roster::RosterDeviceEntry;

    /// A sign-in with a list of `devices` at `counter`. This device is the first of them.
    fn signed(counter: u64, devices: &[u8]) -> (Session, SignedRoster) {
        let mut s = sample_session();
        let devices = devices.iter().map(|&n| RosterDeviceEntry {
            client_id: Uuid::from_u128(n.into()),
            ed25519_pub: B64.encode([n; 32]),
            label: format!("Device {n}"),
            added_at: "2026-01-01T00:00:00Z".into(),
        });
        let list = SignedRoster {
            version: 1,
            tenant_id: s.tenant_id,
            vault_key_epoch: s.epoch,
            counter,
            devices: devices.collect(),
        };
        let (_, _, fingerprint) = sign_roster_for_upload(&list, &s.vault_key().unwrap()).unwrap();
        s.device_fingerprint = Some(members_of(&list)[0].fingerprint.clone());
        s.roster_counter = counter as i64;
        s.roster_fingerprint = Some(fingerprint);
        (s, list)
    }

    /// The counter of the saved sign-in, and of the account's anchor.
    fn saved(store: &Flaky) -> (Option<i64>, Option<i64>) {
        let s = sample_session();
        let live = store.load_session_from_store().unwrap();
        let anchors = load_anchors(store, &s.server_url, &s.email).unwrap();
        (
            live.map(|s| s.roster_counter),
            anchors.first().map(|a| a.roster_counter),
        )
    }

    #[test]
    fn a_sign_in_is_saved_before_the_app_does_its_part() {
        let _turn = empty_cache();
        let store = Flaky::default();
        let (s, list) = signed(5, &[1, 2]);
        let mut ran = 0;
        store_signed_in(&store, &s, &list, false, || {
            ran += 1;
            assert_eq!(saved(&store), (Some(5), Some(5)));
            assert!(record(&store, &s).unwrap().known == Known::Joined);
            assert!(session_store_lock().try_lock().is_err());
        })
        .unwrap();
        assert_eq!(ran, 1);
        let cached = load_session(&store).unwrap().unwrap();
        assert_eq!(cached.roster_fingerprint, s.roster_fingerprint);
        let (members, removed) = saved_members(&store, &s.server_url, &s.email, None).unwrap();
        assert_eq!((members, removed), (Some(members_of(&list)), Vec::new()));
    }

    #[test]
    fn a_refused_sign_in_saves_nothing_until_exactly_that_list_is_accepted() {
        let _turn = empty_cache();
        let store = Flaky::default();
        let (s, list) = signed(5, &[1, 2]);
        store_signed_in(&store, &s, &list, false, || ()).unwrap();

        let refuse = |counter, devices: &[u8], why: ListRefused| {
            let (s, list) = signed(counter, devices);
            let told = store_signed_in(&store, &s, &list, false, || panic!("it was refused"));
            assert_eq!(told, Err(why.sentence().to_string()));
            assert_eq!(saved(&store), (Some(5), Some(5)));
        };
        refuse(5, &[1, 3], ListRefused::Different);
        refuse(4, &[1, 3], ListRefused::Older);
        let shown = refused_device_list().unwrap();
        let marks: Vec<_> = shown.devices.iter().map(|d| d.mark).collect();
        assert_eq!(marks, [ServedDeviceMark::Known, ServedDeviceMark::New]);
        assert_eq!(shown.missing, ["Device 2"]);

        // Another list than the one that was shown isn't taken.
        accept_refused_list(false).unwrap();
        refuse(3, &[1, 3], ListRefused::Older);
        refuse(4, &[1, 3], ListRefused::Older);
        accept_refused_list(false).unwrap();
        let (s, list) = signed(4, &[1, 3]);
        let mut ran = 0;
        store_signed_in(&store, &s, &list, false, || ran += 1).unwrap();
        assert_eq!((ran, saved(&store)), (1, (Some(4), Some(4))));
        assert!(refused_device_list().is_none());
    }

    #[test]
    fn a_removed_device_or_another_key_comes_back_only_if_the_person_says_so() {
        let _turn = empty_cache();
        let store = Flaky::default();
        for (counter, devices) in [(5, &[1, 2][..]), (6, &[1])] {
            let (s, list) = signed(counter, devices);
            store_signed_in(&store, &s, &list, false, || ()).unwrap();
        }
        let (back, back_list) = signed(7, &[1, 2]);
        let (mut other_key, other_list) = signed(7, &[1]);
        other_key.vault_key_b64 = B64.encode([8u8; 32]);
        for (s, list, why) in [
            (&back, &back_list, ListRefused::BringsBackRemoved),
            (&other_key, &other_list, ListRefused::OtherKey),
        ] {
            let told = store_signed_in(&store, s, list, false, || panic!("it was refused"));
            assert_eq!(told, Err(why.sentence().to_string()));
            assert!(accept_refused_list(false).is_err());
            assert_eq!(saved(&store), (Some(6), Some(6)));
        }
        accept_refused_list(true).unwrap();
        store_signed_in(&store, &other_key, &other_list, false, || ()).unwrap();
        assert_eq!(saved(&store), (Some(7), Some(7)));
    }

    /// Skipping such an anchor would skip what it says about the account.
    #[test]
    fn a_saved_account_that_cannot_be_read_stops_the_sign_in() {
        let _turn = empty_cache();
        let store = Flaky::default();
        let (s, list) = signed(5, &[1, 2]);
        store_signed_in(&store, &s, &list, false, || ()).unwrap();
        let names = anchor_names(&s.server_url, &s.email);
        let current = anchor_account_name(&s.server_url, &s.email);
        let other = names.iter().find(|name| **name != current).unwrap();

        // The second time, the person has accepted the list.
        for (counter, accept) in [(6, false), (4, true)] {
            for damaged in [true, false] {
                let (s, list) = signed(counter, &[1, 2]);
                if accept {
                    store_signed_in(&store, &s, &list, false, || ()).unwrap_err();
                    accept_refused_list(false).unwrap();
                }
                if damaged {
                    store.set(other, "{").unwrap();
                } else {
                    *store.fails_for.lock().unwrap() = Some(other.clone());
                }
                let told = store_signed_in(&store, &s, &list, false, || panic!("not stored"));
                let told = told.unwrap_err();
                assert!(damaged || told == STORAGE_UNREADABLE, "{told}");

                store.delete(other, "test").unwrap();
                *store.fails_for.lock().unwrap() = None;
                assert_eq!(saved(&store), (Some(5), Some(5)));
                let cached = load_session(&store).unwrap().unwrap();
                assert_eq!(cached.roster_counter, 5);
            }
        }
    }

    #[test]
    fn a_list_is_saved_only_for_the_sign_in_it_was_read_for() {
        let _turn = empty_cache();
        let store = Flaky::default();
        let (s, list) = signed(5, &[1, 2]);
        store_signed_in(&store, &s, &list, false, || ()).unwrap();
        let (_, newer) = signed(6, &[1, 2, 3]);
        let mut other = s.clone();
        other.tenant_id = Uuid::from_u128(1);
        assert!(save_list(&store, &other, &newer, "newer", ListSource::Served).is_err());
        assert_eq!(saved(&store), (Some(5), Some(5)));

        let (now, result) = save_list(&store, &s, &newer, "newer", ListSource::Served).unwrap();
        assert_eq!((now.roster_counter, result), (6, Ok(())));
        assert_eq!(saved(&store), (Some(6), Some(6)));

        // An upload that another command overtook is fine; the same from the relay isn't.
        for (source, expected) in [
            (ListSource::Uploaded, Ok(())),
            (ListSource::Served, Err(ListRefused::Older)),
        ] {
            let (now, result) = save_list(&store, &s, &list, "older", source).unwrap();
            assert_eq!((now.roster_counter, result), (6, expected));
        }
    }
}
