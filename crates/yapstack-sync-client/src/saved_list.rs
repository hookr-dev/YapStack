// SPDX-License-Identifier: AGPL-3.0-only
//! What this install remembers about an account's signed device list (CRYPTO_SPEC §7.4): the
//! highest counter it has checked, and which list had it. It is kept in the session and, so
//! that it survives signing out, in the account's anchor. It only moves forward.

use std::collections::BTreeSet;
use std::sync::Mutex;

use serde::Serialize;
use uuid::Uuid;
use yapstack_crypto::roster::{canonical_bytes, SignedRoster};
use yapstack_crypto::rotation::Keyring;

use base64::Engine as _;

use crate::cache::{cred_cache, load_session, STORAGE_UNREADABLE};
use crate::device_list::*;
use crate::key_follow::{follow_key_change, FollowError, Followed, RemovedDevices, SavedLists};
use crate::key_stop::{clear_key_stop, key_stop, note_not_followed, KeyStopKind};
use crate::recovery_record::note_joined;
use crate::relay::{http_get_roster, refusal_code};
use crate::remembered::*;
use crate::renewal::UNREACHABLE;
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
            Self::OtherEpoch => LIST_DOESNT_FIT_KEY,
        }
    }

    /// For commands of a signed-in device, where signing in again is the way out.
    fn while_signed_in(self) -> String {
        if self == Self::OtherEpoch {
            return self.sentence().to_string();
        }
        format!(
            "{} Nothing was changed. If you restored the Relay from a backup, sign in again.",
            self.sentence()
        )
    }
}

/// Signing in over a sign-in that holds newer keys: the account's key isn't this device's, and the
/// relay's earlier keys don't contain it either (CRYPTO_SPEC §16.2, step 6 of §16.12).
pub const OTHER_KEY_IN_PLACE: &str = "The account on your Relay has a different key from this \
     computer's. Nothing was changed. Update YapStack to go on.";

/// There too: only step 7 of §16.12 lets the person accept such a list.
pub const REMOVED_DEVICE_BACK_IN_PLACE: &str = "The device list on your Relay brings back a \
     device that was removed. Nothing was changed. Update YapStack to go on.";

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

/// Whether one of `keys` signed the lists that `list_key` stands for.
fn holds(keys: &Keyring, list_key: &str) -> bool {
    let key: Option<[u8; 32]> = B64.decode(list_key).ok().and_then(|k| k.try_into().ok());
    key.is_some_and(|key| keys.has_key_of_list(&key))
}

/// CRYPTO_SPEC §16.2, for one anchor. Without a `list_key` there is nothing to compare.
/// `served` is what the relay's keyring holds: an earlier key in it proves the new one, whatever
/// their numbers are.
fn check_key(a: &AccountAnchor, s: &Session, served: &Keyring) -> Result<(), ListRefused> {
    check_saved_key(a.list_key.as_deref(), a.epoch, s, served)
}

fn check_saved_key(
    saved: Option<&str>,
    epoch: u32,
    s: &Session,
    served: &Keyring,
) -> Result<(), ListRefused> {
    match saved {
        Some(key) if Some(key) == list_key(s).as_deref() => {
            if epoch == s.epoch {
                Ok(())
            } else {
                Err(ListRefused::OtherEpoch)
            }
        }
        Some(key) if !holds(served, key) => Err(ListRefused::OtherKey),
        _ => Ok(()),
    }
}

/// Whether the key of `s`, or an earlier one in `served`, is known from another account: from its
/// anchor, forgotten or not, or from the sign-in `live`. Each account has keys of its own, so that is
/// never right (CRYPTO_SPEC §16.2).
fn has_key_of_another_account(
    anchors: &[AccountAnchor],
    live: Option<&Session>,
    s: &Session,
    served: &Keyring,
) -> bool {
    let own = list_key(s);
    anchors
        .iter()
        .map(|a| (a.tenant_id, a.list_key.clone()))
        .chain(live.map(|l| (l.tenant_id, list_key(l))))
        .filter(|(tenant, _)| *tenant != s.tenant_id)
        .filter_map(|(_, key)| key)
        .any(|key| own.as_ref() == Some(&key) || holds(served, &key))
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

pub(crate) fn members_of(roster: &SignedRoster) -> Vec<AnchorMember> {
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

/// Every device a saved list lost, in any account at this address and email, forgotten or not.
fn removed_devices(anchors: &[AccountAnchor]) -> Vec<AnchorMember> {
    let mut removed: Vec<AnchorMember> = Vec::new();
    for d in anchors.iter().flat_map(|a| &a.removed) {
        if !removed.iter().any(|r| r.fingerprint == d.fingerprint) {
            removed.push(d.clone());
        }
    }
    removed
}

/// The same for the device that is signed in with `s`, where nobody can accept such a list
/// (CRYPTO_SPEC §7.4): without those on the furthest list it saved for the account, because it has
/// already taken that list.
fn still_removed(anchors: &[AccountAnchor], s: &Session) -> Result<Vec<AnchorMember>, String> {
    let removed = removed_devices(anchors);
    Ok(match furthest_taken(anchors, s)? {
        Some(members) => without(removed, members),
        None => removed,
    })
}

/// The devices on the furthest list saved for the account of `s`. `None` if they aren't known for
/// certain: only the sign-in has that counter, two lists contradict each other there, or the list
/// was saved without its devices, or without a key that `s` holds.
fn furthest_taken<'a>(
    anchors: &'a [AccountAnchor],
    s: &Session,
) -> Result<Option<&'a [AnchorMember]>, String> {
    let saved = saved_of_account(anchors, s);
    if saved.fingerprints.len() > 1 {
        return Ok(None);
    }
    let (own, earlier) = (list_key(s), s.keyring()?);
    let verified = |a: &&AccountAnchor| {
        a.roster_fingerprint.is_some()
            && a.list_key
                .as_ref()
                .is_some_and(|key| own.as_ref() == Some(key) || holds(&earlier, key))
    };
    Ok(anchors
        .iter()
        .filter(|a| a.tenant_id == s.tenant_id && a.roster_counter == saved.counter)
        .filter(verified)
        .find_map(|a| a.members.as_deref()))
}

/// Write the canonical anchor from `s`. With the list it saves, the members are kept and a
/// device that left them is remembered as removed. Without, both stay as they were.
pub fn store_anchor(
    store: &impl SecretStore,
    s: &Session,
    roster: Option<&SignedRoster>,
) -> Result<(), String> {
    store_anchor_with(store, s, roster, &[])
}

/// `also_removed` were on other lists this install took: saved for other accounts or under other
/// spellings, or staged by a pairing. Those on `roster` don't count as removed.
pub(crate) fn store_anchor_with(
    store: &impl SecretStore,
    s: &Session,
    roster: Option<&SignedRoster>,
    also_removed: &[AnchorMember],
) -> Result<(), String> {
    let (old_members, mut old_removed) =
        saved_members(store, &s.server_url, &s.email, Some(s.tenant_id))?;
    old_removed.extend(without(also_removed.to_vec(), &old_removed));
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
    replace_anchor_keeping(store, s, roster, &[])
}

/// `removed` stay remembered, though the anchors they were in go.
fn replace_anchor_keeping(
    store: &impl SecretStore,
    s: &Session,
    roster: &SignedRoster,
    removed: &[AnchorMember],
) -> Result<(), String> {
    store_anchor_with(store, s, Some(roster), removed)?;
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
    let anchors = load_anchors(store, &s.server_url, &s.email)?;
    Ok(saved_of_account(&anchors, s))
}

fn saved_of_account(anchors: &[AccountAnchor], s: &Session) -> SavedList {
    let mut saved = SavedList::none();
    saved.include(s.roster_counter, s.roster_fingerprint.as_deref());
    for a in anchors.iter().filter(|a| a.tenant_id == s.tenant_id) {
        saved.include(a.roster_counter, a.roster_fingerprint.as_deref());
    }
    saved
}

/// What following a key change compares the new list with (CRYPTO_SPEC §16.5).
///
/// # Errors
/// If an anchor can't be read, if a device in one can't, or if there is no anchor: then the record
/// of removed devices is lost, which doesn't mean that nobody was removed.
pub fn saved_lists(store: &impl SecretStore, s: &Session) -> Result<SavedLists, String> {
    let anchors = load_anchors(store, &s.server_url, &s.email)?;
    if anchors.is_empty() {
        return Err("nothing is saved about the account's device lists".to_string());
    }
    let removed = still_removed(&anchors, s)?;
    to_compare(&anchors, s, &removed)
}

/// The same for a pairing that waits for Yes (CRYPTO_SPEC §15.4). Its first list came from the
/// other device, so there may be no anchor, and it has taken no list, so every removed device
/// counts.
pub(crate) fn saved_lists_for_pairing(
    store: &impl SecretStore,
    s: &Session,
) -> Result<SavedLists, String> {
    let anchors = load_anchors(store, &s.server_url, &s.email)?;
    to_compare(&anchors, s, &removed_devices(&anchors))
}

fn to_compare(
    anchors: &[AccountAnchor],
    s: &Session,
    removed: &[AnchorMember],
) -> Result<SavedLists, String> {
    let removed = removed
        .iter()
        .map(|d| d.fingerprint.parse())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "a saved removed device can't be read".to_string())?;
    Ok(SavedLists {
        counter: saved_of_account(anchors, s).counter,
        removed: if removed.is_empty() {
            RemovedDevices::Nobody
        } else {
            RemovedDevices::These(removed)
        },
    })
}

/// [`follow_key_change`] with what this device saved. The list it returns still has to be saved:
/// [`save_followed_list`], which also ends a stop. Why it failed is kept for the status
/// ([`crate::key_stop`]).
pub async fn follow_with_saved_lists(store: &impl SessionStore) -> Result<Followed, FollowError> {
    let followed = follow_key_change(store, |s| saved_lists(store, s)).await;
    if let Err(e) = &followed {
        note_not_followed(e);
    }
    followed
}

enum ListSource {
    /// Read from the relay.
    Served,
    /// Signed by this device and accepted by the relay.
    Uploaded,
}

/// Why [`save_list`] didn't save a list.
#[derive(Debug, PartialEq, Eq)]
enum NotSaved {
    Refused(ListRefused),
    /// The device took a new account key since the list was checked with the one before.
    KeyChanged,
}

impl From<ListRefused> for NotSaved {
    fn from(refused: ListRefused) -> Self {
        Self::Refused(refused)
    }
}

impl NotSaved {
    fn while_signed_in(self) -> String {
        match self {
            Self::Refused(refused) => refused.while_signed_in(),
            Self::KeyChanged => CHANGED_MEANWHILE.to_string(),
        }
    }
}

pub(crate) const CHANGED_MEANWHILE: &str = "The sign-in changed meanwhile. Try again.";

/// Compare a verified list with what is saved at this moment and save it, in one step under
/// the session lock. `account` is the session whose key the list was checked with. Returns the
/// session as it is now, and why the list wasn't saved if it wasn't.
fn save_list(
    store: &impl SessionStore,
    account: &Session,
    roster: &SignedRoster,
    fingerprint: &str,
    source: ListSource,
) -> Result<(Session, Result<(), NotSaved>), String> {
    let counter = roster.counter as i64;
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut s = store
        .load_session_from_store()?
        .filter(|s| same_account(s, account))
        .ok_or_else(|| CHANGED_MEANWHILE.to_string())?;
    if s.vault_key_b64 != account.vault_key_b64 {
        return Ok((s, Err(NotSaved::KeyChanged)));
    }
    if roster.vault_key_epoch != s.epoch {
        return Ok((s, Err(ListRefused::OtherEpoch.into())));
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
        (Err(refused), _) => Ok((s, Err(refused.into()))),
    }
}

/// GET the current list, verify it, and move what is saved forward before anything is signed
/// on top of it (§5.4 approval, §5.7 removal; CRYPTO_SPEC §7.5 step 2 and §7.4). Fails if the
/// relay's plain counter disagrees with the signed one. The returned counter is the signed one.
///
/// `session` is then the sign-in as it is now. Its key signed the list, and may be another one
/// than before.
pub async fn reanchor_roster(
    store: &impl SessionStore,
    session: &mut Session,
) -> Result<SignedRoster, String> {
    read_and_save_list(store, session)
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
) -> Result<SignedRoster, ListNotRead> {
    let (mut overtaken, mut key_changed) = (false, false);
    loop {
        let before = saved_for_session(store, session)?.counter;
        let fetched = http_get_roster(session)
            .await
            .map_err(ListNotRead::NoAnswer)?;
        let vault_key = zeroize::Zeroizing::new(session.vault_key()?);
        let (roster, fingerprint) = verify_roster_signed(
            Some(&fetched.device_list),
            Some(&fetched.signature),
            &vault_key,
        )?;
        check_relay_counter_matches_signed(fetched.counter, roster.counter)?;
        let counter = roster.counter as i64;
        let (now, result) = save_list(store, session, &roster, &fingerprint, ListSource::Served)?;
        *session = now;
        match result {
            Ok(()) => return Ok(roster),
            // Another command saved a newer list while this answer was on its way.
            Err(NotSaved::Refused(ListRefused::Older)) if !overtaken && counter >= before => {
                overtaken = true;
            }
            Err(NotSaved::KeyChanged) if !key_changed => key_changed = true,
            Err(refused) => return Err(refused.while_signed_in().into()),
        }
    }
}

/// [`reanchor_roster`] for a command that signs with the account's key: if another device changed
/// that key, this one follows first (CRYPTO_SPEC §16.5). Where it can't, the error says why sync
/// stopped. If the key wasn't changed, it is the one about the list.
///
/// While stopped, a list that fits this device's key isn't enough to go on: the relay's answer
/// about the keys has to pass its checks too, which ends the stop. The command doesn't wait for it.
pub async fn reanchor_following(
    store: &impl SessionStore,
    session: &mut Session,
) -> Result<SignedRoster, String> {
    let read = reanchor_roster(store, session).await;
    if read.is_ok() && key_stop().is_some() {
        return match follow_for_command(store, session).await {
            Ok(true) => reanchor_roster(store, session).await,
            Ok(false) => read,
            Err(e) => {
                tracing::warn!("sync: still stopped: {e}");
                read
            }
        };
    }
    // Another key signed it: only then can the account's key be another one.
    if !matches!(&read, Err(e) if e == LIST_NOT_SIGNED_BY_KEY) {
        return read;
    }
    if follow_for_command(store, session).await? {
        return reanchor_roster(store, session).await;
    }
    read
}

/// Whether the relay refused a request because it was made for another account key.
pub(crate) fn is_key_epoch_stale(status: reqwest::StatusCode, body: &str) -> bool {
    status == reqwest::StatusCode::CONFLICT
        && refusal_code(body).as_deref() == Some("key_epoch_stale")
}

/// Follow a key change in the middle of a command. `session` is then the sign-in as it is now.
/// `false` if there was no change this device can follow: nothing changed.
///
/// # Errors
/// What to say if that isn't known, or the command can't go on for another reason.
pub(crate) async fn follow_for_command(
    store: &impl SessionStore,
    session: &mut Session,
) -> Result<bool, String> {
    let (mut now, list) = match follow_with_saved_lists(store).await {
        Ok(Followed::Changed(s, list) | Followed::Current(s, list)) => (s, list),
        Ok(Followed::Unsupported(_)) => return Ok(false),
        Err(FollowError::TryLater(e)) => {
            tracing::warn!("sync: couldn't ask for the account's key: {e}");
            return Err(UNREACHABLE.to_string());
        }
        // As the relay's other refusals reach the callers.
        Err(FollowError::Unauthorized) => return Err("relay error 401: unauthorized".to_string()),
        Err(FollowError::NotAllowed) => return Err("relay error 403: forbidden".to_string()),
        Err(FollowError::NotSignedIn) => return Err("Sign in first.".to_string()),
        Err(FollowError::Storage(e)) => return Err(e),
        Err(FollowError::NoChange(e)) => {
            tracing::warn!("sync: the device list doesn't fit the account's key: {e:?}");
            return Ok(false);
        }
        Err(e @ (FollowError::RelayWentBack { .. } | FollowError::Refused(_))) => {
            tracing::warn!("sync: this device can't take the account's key: {e:?}");
            let stop = note_not_followed(&e).unwrap_or(KeyStopKind::NotConfirmed);
            return Err(stop.sentence().to_string());
        }
    };
    if !same_account(&now, session) {
        return Err(CHANGED_MEANWHILE.to_string());
    }
    save_followed_list(store, &mut now, &list)?;
    // Another command may have followed the same change just before.
    let changed = now.vault_key_b64 != session.vault_key_b64;
    *session = now;
    Ok(changed)
}

/// Save the list that came with [`Followed`], and note the devices that were added
/// (CRYPTO_SPEC §15.9). `session` is the sign-in that came with it. Key and list are both confirmed
/// then, so it ends a stop ([`crate::key_stop`]).
pub fn save_followed_list(
    store: &impl SessionStore,
    session: &mut Session,
    roster: &SignedRoster,
) -> Result<(), String> {
    let fingerprint = sha256_fingerprint(&canonical_bytes(roster)?);
    let (now, result) = save_list(store, session, roster, &fingerprint, ListSource::Served)?;
    *session = now;
    result.map_err(NotSaved::while_signed_in)?;
    clear_key_stop();
    Ok(())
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
    match result {
        // The new key came with a newer list, which is saved.
        Err(NotSaved::KeyChanged) => Ok(()),
        result => result.map_err(NotSaved::while_signed_in),
    }
}

/// Write the anchor from a session, without moving it back. An anchor that knows the devices of
/// its list keeps that list: with the counter of one that only the sign-in got, its devices would
/// pass for those of the newer list. The next list check saves that one whole.
pub fn persist_account_anchor(store: &impl SecretStore, s: &Session) -> Result<(), String> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let anchors = load_anchors(store, &s.server_url, &s.email)?;
    let of_account = || anchors.iter().filter(|a| a.tenant_id == s.tenant_id);
    let mut saved = saved_of_account(&anchors, s);
    let behind = of_account().all(|a| a.roster_counter < saved.counter);
    if behind && of_account().any(|a| a.members.is_some()) {
        saved = SavedList::none();
        for a in of_account() {
            saved.include(a.roster_counter, a.roster_fingerprint.as_deref());
        }
    }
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
/// `session` holds the account's key and, as its earlier keys, exactly what the relay's keyring
/// holds. A saved key that is among them proves the new one (CRYPTO_SPEC §16.2). Over a sign-in of
/// the same account the keys of both are kept, and the result is what was stored.
///
/// Over a sign-in that holds newer keys than that of epoch 0, the prompt is only about the list:
/// another key without that proof, or a removed device that is back, leaves everything as it is
/// (step 6 of §16.12).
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
) -> Result<Session, String> {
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
    let anchors = load_anchors(store, &session.server_url, &session.email)?;
    let live = store
        .load_session_from_store()?
        .filter(|s| is_account(s, &session.server_url, &session.email));
    let served = session.keyring()?;
    if has_key_of_another_account(&anchors, live.as_ref(), session, &served) {
        return Err(LIST_OF_ANOTHER_ACCOUNT.to_string());
    }
    let holds_newer_keys = live
        .as_ref()
        .is_some_and(|s| s.epoch > 0 || s.keyring_b64.is_some());
    if let Some(s) = live.as_ref().filter(|_| holds_newer_keys) {
        // Compared with the sign-in itself, because the person can have forgotten its anchor.
        let known = list_key(s);
        match check_saved_key(known.as_deref(), s.epoch, session, &served) {
            Err(ListRefused::OtherEpoch) => {
                return Err(ListRefused::OtherEpoch.sentence().to_string())
            }
            Ok(()) if known.is_some() => {}
            _ => return Err(OTHER_KEY_IN_PLACE.to_string()),
        }
    }
    let live_here = live.as_ref().filter(|s| s.tenant_id == session.tenant_id);
    // Above epoch 0 and with the key proven, as §7.4 has it.
    let proven = |s: &Session| {
        let known = list_key(s);
        known.is_some() && check_saved_key(known.as_deref(), s.epoch, session, &served).is_ok()
    };
    let mut removed = match live_here {
        Some(s) if (holds_newer_keys || session.epoch > 0) && proven(s) => {
            still_removed(&anchors, s)?
        }
        _ => removed_devices(&anchors),
    };
    // This device's own key coming back is a recovery, not a threat.
    removed.retain(|d| session.device_fingerprint.as_ref() != Some(&d.fingerprint));
    let brings_back_removed = members_of(roster)
        .iter()
        .any(|d| removed.iter().any(|r| r.fingerprint == d.fingerprint));
    if brings_back_removed && holds_newer_keys {
        return Err(REMOVED_DEVICE_BACK_IN_PLACE.to_string());
    }
    let mut stored = session.clone();
    if let Some(s) = live_here {
        keep_keys_of(&mut stored, s)?;
    }
    if accepted {
        store_session_and_cache_locked(store, &stored)?;
        replace_anchor_keeping(store, &stored, roster, &removed_devices(&anchors))?;
        if !knew_account {
            note_joined(store, &stored);
        }
        note_added(store, &stored, before.as_deref(), &members_of(roster))?;
        after();
        clear_refusals(store, &stored.server_url, &stored.email)?;
        clear_key_stop();
        return Ok(stored);
    }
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
    if let Some(s) = live
        .as_ref()
        .filter(|s| first_list || s.tenant_id == session.tenant_id)
    {
        saved.include(s.roster_counter, s.roster_fingerprint.as_deref());
    }
    let mut keys: Vec<ListRefused> = counting
        .iter()
        .chain(&others)
        .filter_map(|a| check_key(a, session, &served).err())
        .collect();
    // An anchor that couldn't be completed at start has no key. The session it belongs to does.
    if let Some(s) = live.filter(|s| !settled.contains(&s.tenant_id)) {
        keys.extend(check_saved_key(list_key(&s).as_deref(), s.epoch, session, &served).err());
    }
    if keys.contains(&ListRefused::OtherEpoch) {
        return Err(ListRefused::OtherEpoch.sentence().to_string());
    }
    let other_key = !keys.is_empty();
    if other_key && holds_newer_keys {
        return Err(OTHER_KEY_IN_PLACE.to_string());
    }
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
    store_session_and_cache_locked(store, &stored)?;
    store_anchor(store, &stored, Some(roster))?;
    if !knew_account {
        note_joined(store, &stored);
    }
    note_added(store, &stored, before.as_deref(), &members_of(roster))?;
    after();
    // A new sign-in is a new request to join (CRYPTO_SPEC §15.10).
    clear_refusals(store, &stored.server_url, &stored.email)?;
    clear_key_stop();
    Ok(stored)
}

/// Add every key of `live` to the earlier keys of `new` (CRYPTO_SPEC §16.3).
fn keep_keys_of(new: &mut Session, live: &Session) -> Result<(), String> {
    let current = zeroize::Zeroizing::new(new.vault_key()?);
    let mut held = live.keyring()?;
    // One that can't be read opens nothing, and signing in again is the way out of that.
    if let Ok(key) = live.vault_key().map(zeroize::Zeroizing::new) {
        held.add(live.epoch, &key);
    }
    let mut keyring = new.keyring()?;
    for (epoch, key) in held.newest_first().filter(|(_, key)| **key != *current) {
        keyring.add(epoch, key);
    }
    new.set_keyring(&keyring);
    Ok(())
}

// ----- Pairing -----

/// Why an account handed over by pairing doesn't fit what this install saved for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairedAccountRefused {
    /// A saved anchor at this address and email names another account (CRYPTO_SPEC §15.4).
    OtherAccount,
    /// The vault key or an earlier one is known from another account (§16.2).
    KeyOfAnotherAccount,
    /// The salt or the vault key isn't the saved one.
    Mismatch,
    List(ListRefused),
}

/// CRYPTO_SPEC §15.4 and §15.7: a paired session and its list against the anchors saved for
/// its address and email, as they are now. The caller holds `session_store_lock`, so this
/// compares with the anchor as it was before the caller writes anything.
///
/// - A key known from another account stops it, also from a forgotten one. This comes first, because
///   forgetting an account can't help there.
/// - An anchor that isn't forgotten counts. If it names another tenant, pairing stops.
/// - A forgotten anchor counts only for its own tenant (the list from a grant always names
///   the real tenant, so the first-list case doesn't arise).
/// - For an anchor that counts: the salt is the same, the vault key is the same or its key is one of
///   the session's earlier keys (§16.2), and the list isn't older or different at the same counter.
/// - A device that any anchor saw removed, forgotten or not, may not come back. This
///   device's own key is a recovery, not a threat.
pub fn check_paired_account_locked(
    store: &impl SecretStore,
    session: &Session,
    roster: &SignedRoster,
) -> Result<(), PairedAccountRefused> {
    let anchors = load_anchors(store, &session.server_url, &session.email)
        .map_err(|_| PairedAccountRefused::Mismatch)?;
    let earlier = session
        .keyring()
        .map_err(|_| PairedAccountRefused::Mismatch)?;
    if has_key_of_another_account(&anchors, None, session, &earlier) {
        return Err(PairedAccountRefused::KeyOfAnotherAccount);
    }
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
        if salt_differs || check_key(a, session, &earlier).is_err() {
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

    /// A sign-in at epoch 0 with a list of `devices` at `counter`. This device is the first.
    fn signed(counter: u64, devices: &[u8]) -> (Session, SignedRoster) {
        signed_with([9; 32], 0, &[], counter, devices)
    }

    /// The same with `key` at `epoch`, and a relay whose keyring holds `earlier`.
    fn signed_with(
        key: [u8; 32],
        epoch: u32,
        earlier: &[(u32, u8)],
        counter: u64,
        devices: &[u8],
    ) -> (Session, SignedRoster) {
        let mut s = sample_session();
        (s.vault_key_b64, s.epoch) = (B64.encode(key), epoch);
        let mut keyring = Keyring::new();
        for (epoch, key) in earlier {
            keyring.add(*epoch, &[*key; 32]);
        }
        s.set_keyring(&keyring);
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

    /// Epoch and first byte of every earlier key, newest first.
    fn earlier(s: &Session) -> Vec<(u32, u8)> {
        let keyring = s.keyring().unwrap();
        keyring.newest_first().map(|(e, k)| (e, k[0])).collect()
    }

    type NewSignIn = (Session, SignedRoster);

    fn takes(store: &Flaky, (s, list): &NewSignIn) -> Result<Session, String> {
        let stored = store_signed_in(store, s, list, false, || ())?;
        let saved = store.load_session_from_store().unwrap().unwrap();
        assert_eq!(saved.keyring_b64, stored.keyring_b64);
        assert_eq!(saved.vault_key_b64, stored.vault_key_b64);
        Ok(stored)
    }

    /// The sign-in is refused with `why`, everything saved stays, and `asks` says whether the
    /// person can accept the list.
    fn stops(store: &Flaky, new: &NewSignIn, why: &str, asks: bool) {
        let everything = || {
            let names = anchor_names(&new.0.server_url, &new.0.email);
            let anchors: Vec<_> = names.iter().map(|n| store.get(n).unwrap()).collect();
            (store.get("session").unwrap(), anchors)
        };
        let before = everything();
        let told = store_signed_in(store, &new.0, &new.1, false, || panic!("it was refused"));
        assert_eq!(told.err().unwrap(), why);
        assert_eq!(refused_device_list().is_some(), asks, "{why}");
        assert!(everything() == before, "{why}");
    }

    const K5: [u8; 32] = [5; 32];
    /// The keys before [`K5`].
    const BEFORE: [(u32, u8); 2] = [(1, 1), (0, 9)];

    #[test]
    fn a_new_key_is_taken_in_place_only_if_the_keyring_proves_the_old_one() {
        let _turn = empty_cache();
        // The number of the new key is lower than, the same as or higher than the old one's.
        for epoch in [4, 5, 6] {
            let store = Flaky::default();
            let own = [(1, 1), (1, 77), (0, 9)];
            takes(&store, &signed_with(K5, 5, &own, 7, &[1, 2])).unwrap();

            let new = |earlier: &[(u32, u8)]| signed_with([6; 32], epoch, earlier, 8, &[1, 2]);
            // Without a keyring entry for the key, and with one that only has its number.
            stops(&store, &new(&BEFORE), OTHER_KEY_IN_PLACE, false);
            stops(&store, &new(&[(5, 55), (1, 1)]), OTHER_KEY_IN_PLACE, false);
            // Forgetting the account doesn't let the newer key go either.
            let s = sample_session();
            forget_account_anchor(&store, &s.server_url, &s.email).unwrap();
            stops(&store, &new(&BEFORE), OTHER_KEY_IN_PLACE, false);
            // Nor does another account at the same address.
            let mut another = new(&BEFORE);
            another.0.tenant_id = Uuid::from_u128(1);
            another.0.salt_enc_b64 = Some(B64.encode([1; 16]));
            stops(&store, &another, OTHER_KEY_IN_PLACE, false);

            let stored = takes(&store, &new(&[(5, 5), (1, 1), (0, 9)])).unwrap();
            assert_eq!(stored.epoch, epoch);
            assert_eq!(earlier(&stored), [(5, 5), (1, 77), (1, 1), (0, 9)]);
            let anchors = load_anchors(&store, &s.server_url, &s.email).unwrap();
            assert_eq!(
                (anchors[0].epoch, &anchors[0].list_key),
                (epoch, &list_key(&stored))
            );
        }
    }

    #[test]
    fn a_signed_out_device_asks_about_another_key_unless_it_is_proven() {
        let _turn = empty_cache();
        let store = Flaky::default();
        takes(&store, &signed_with(K5, 5, &BEFORE, 7, &[1])).unwrap();
        store.clear_session_from_store().unwrap();
        *cred_cache().write().unwrap() = Default::default();
        let new = |earlier: &[(u32, u8)]| signed_with([6; 32], 6, earlier, 8, &[1]);
        stops(
            &store,
            &new(&BEFORE),
            ListRefused::OtherKey.sentence(),
            true,
        );
        let stored = takes(&store, &new(&[(5, 5), (0, 9)])).unwrap();
        // Signing out deleted its own earlier keys.
        assert_eq!(earlier(&stored), [(5, 5), (0, 9)]);
    }

    /// The relay was restored from a backup that is younger than the last key change.
    #[test]
    fn under_the_same_key_the_person_can_take_an_older_list_in_place() {
        let _turn = empty_cache();
        let store = Flaky::default();
        for (counter, devices) in [(5, &[1, 2, 3][..]), (6, &[1, 2])] {
            takes(&store, &signed_with(K5, 5, &BEFORE, counter, devices)).unwrap();
        }
        // Another account at this address lost device 4.
        let s = sample_session();
        let names = anchor_names(&s.server_url, &s.email);
        let mut other = load_anchors(&store, &s.server_url, &s.email)
            .unwrap()
            .remove(0);
        (other.tenant_id, other.forgotten) = (Uuid::from_u128(1), true);
        other.list_key = Some(B64.encode([1; 32]));
        other.salt_enc_b64 = Some(B64.encode([1; 16]));
        other.removed = members_of(&signed(1, &[4]).1);
        store
            .set(&names[1], &serde_json::to_string(&other).unwrap())
            .unwrap();

        // The relay lost its keyring's newest entries too, but not the key.
        let restored = |devices: &[u8]| signed_with(K5, 5, &[(0, 9)], 4, devices);
        for devices in [&[1, 2, 3][..], &[1, 4]] {
            stops(
                &store,
                &restored(devices),
                REMOVED_DEVICE_BACK_IN_PLACE,
                false,
            );
            assert!(accept_refused_list(true).is_err());
        }
        let mut other_number = restored(&[1]);
        other_number.0.epoch = 4;
        stops(
            &store,
            &other_number,
            ListRefused::OtherEpoch.sentence(),
            false,
        );

        stops(&store, &restored(&[1]), ListRefused::Older.sentence(), true);
        stops(&store, &restored(&[1]), ListRefused::Older.sentence(), true);
        accept_refused_list(false).unwrap();
        let stored = takes(&store, &restored(&[1])).unwrap();
        assert_eq!((stored.roster_counter, stored.epoch), (4, 5));
        assert_eq!(earlier(&stored), BEFORE);

        // Every removed device is still known, and the one that isn't on the taken list.
        for back in [2, 3, 4] {
            let list = signed_with(K5, 5, &BEFORE, 9, &[1, back]);
            stops(&store, &list, REMOVED_DEVICE_BACK_IN_PLACE, false);
        }
    }

    #[test]
    fn a_proven_key_with_an_older_list_is_asked_about() {
        let _turn = empty_cache();
        let store = Flaky::default();
        takes(&store, &signed_with(K5, 5, &BEFORE, 7, &[1, 2])).unwrap();
        let new = signed_with([6; 32], 4, &[(5, 5), (0, 9)], 6, &[1]);
        stops(&store, &new, ListRefused::Older.sentence(), true);
        accept_refused_list(false).unwrap();
        let stored = takes(&store, &new).unwrap();
        assert_eq!(earlier(&stored), [(5, 5), (1, 1), (0, 9)]);
    }

    /// Removed, and later approved again: the sign-in in place goes by the furthest list. Signed
    /// out, the person is asked, as ever.
    #[test]
    fn a_device_this_one_has_taken_back_does_not_stop_a_sign_in_in_place() {
        let _turn = empty_cache();
        let store = Flaky::default();
        for (counter, devices) in [(5, &[1, 2][..]), (6, &[1])] {
            takes(&store, &signed_with(K5, 5, &BEFORE, counter, devices)).unwrap();
        }
        let s = sample_session();
        let names = anchor_names(&s.server_url, &s.email);
        store
            .set(&names[1], &store.get(&names[0]).unwrap().unwrap())
            .unwrap();
        let (mut live, back) = signed_with(K5, 5, &BEFORE, 7, &[1, 2]);
        stops(
            &store,
            &(live.clone(), back.clone()),
            REMOVED_DEVICE_BACK_IN_PLACE,
            false,
        );
        save_followed_list(&store, &mut live, &back).unwrap();

        let new = signed_with([6; 32], 6, &[(5, 5)], 8, &[1, 2]);
        let session = store.get("session").unwrap().unwrap();
        store.clear_session_from_store().unwrap();
        *cred_cache().write().unwrap() = Default::default();
        stops(
            &store,
            &new,
            ListRefused::BringsBackRemoved.sentence(),
            true,
        );
        store.set("session", &session).unwrap();
        takes(&store, &new).unwrap();
    }

    /// A saved list under another spelling, as an earlier version left it.
    fn saved_under_another_spelling(
        store: &Flaky,
        counter: i64,
        change: impl FnOnce(&mut AccountAnchor),
    ) {
        let s = sample_session();
        let names = anchor_names(&s.server_url, &s.email);
        let mut a: AccountAnchor =
            serde_json::from_str(&store.get(&names[0]).unwrap().unwrap()).unwrap();
        (a.roster_counter, a.roster_fingerprint) = (counter, Some("another".into()));
        change(&mut a);
        store
            .set(&names[1], &serde_json::to_string(&a).unwrap())
            .unwrap();
    }

    fn sign_out(store: &Flaky) {
        store.clear_session_from_store().unwrap();
        *cred_cache().write().unwrap() = Default::default();
    }

    /// Accepting a list deletes the other spellings, and what they knew as removed stays known.
    #[test]
    fn an_accepted_list_forgets_no_removal() {
        let _turn = empty_cache();
        for signed_out in [false, true] {
            let store = Flaky::default();
            takes(&store, &signed(9, &[1, 3])).unwrap();
            saved_under_another_spelling(&store, 5, |a| {
                a.removed = members_of(&signed(1, &[2]).1);
            });
            if signed_out {
                sign_out(&store);
            }
            let restored = signed(7, &[1, 3]);
            stops(&store, &restored, ListRefused::Older.sentence(), true);
            accept_refused_list(false).unwrap();
            takes(&store, &restored).unwrap();

            let back = signed(8, &[1, 2, 3]);
            stops(
                &store,
                &back,
                ListRefused::BringsBackRemoved.sentence(),
                true,
            );
            assert!(accept_refused_list(false).is_err(), "asks separately");
        }
    }

    /// A pairing that waits for Yes has taken no list, so a device on the saved one counts as
    /// removed too, if it was removed before.
    #[test]
    fn a_waiting_pairing_compares_with_every_removed_device() {
        let store = Flaky::default();
        let (s, list) = signed(3, &[1, 2]);
        let nothing_saved = saved_lists_for_pairing(&store, &s).unwrap();
        assert_eq!(nothing_saved.counter, 3);
        assert!(matches!(nothing_saved.removed, RemovedDevices::Nobody));

        store_anchor(&store, &s, Some(&list)).unwrap();
        let name = anchor_names(&s.server_url, &s.email).remove(0);
        let mut a: AccountAnchor =
            serde_json::from_str(&store.get(&name).unwrap().unwrap()).unwrap();
        let gone = members_of(&signed(1, &[2]).1).remove(0);
        a.removed = vec![gone.clone()];
        store
            .set(&name, &serde_json::to_string(&a).unwrap())
            .unwrap();
        let RemovedDevices::These(removed) = saved_lists_for_pairing(&store, &s).unwrap().removed
        else {
            panic!("a device was removed");
        };
        assert_eq!(removed, [gone.fingerprint.parse().unwrap()]);
        let signed_in = saved_lists(&store, &s).unwrap();
        assert!(matches!(signed_in.removed, RemovedDevices::Nobody));
    }

    /// What a pairing checks, and then saves after Yes. Nobody is signed in.
    fn pairs(store: &Flaky, (s, list): &NewSignIn) -> Result<(), PairedAccountRefused> {
        check_paired_account_locked(store, s, list)?;
        store_anchor(store, s, Some(list)).unwrap();
        Ok(())
    }

    /// One saved key that the keyring doesn't prove is enough to stop, in either order.
    #[test]
    fn a_pairing_needs_the_proof_for_every_saved_key() {
        let _turn = empty_cache();
        let other = Some(B64.encode([1; 32]));
        for unproven_first in [false, true] {
            let store = Flaky::default();
            pairs(&store, &signed(5, &[1, 2])).unwrap();
            saved_under_another_spelling(&store, 4, |_| ());
            let new = signed_with([6; 32], 1, &[(0, 9)], 6, &[1, 2]);
            let (s, list) = &new;
            assert_eq!(check_paired_account_locked(&store, s, list), Ok(()));

            let name = &anchor_names(&s.server_url, &s.email)[usize::from(!unproven_first)];
            let mut a: AccountAnchor =
                serde_json::from_str(&store.get(name).unwrap().unwrap()).unwrap();
            a.list_key = other.clone();
            store
                .set(name, &serde_json::to_string(&a).unwrap())
                .unwrap();
            assert_eq!(pairs(&store, &new), Err(PairedAccountRefused::Mismatch));
        }
    }

    /// A proven key says nothing about the list that comes with it.
    #[test]
    fn a_pairing_with_a_proven_key_and_an_older_list_stops() {
        let _turn = empty_cache();
        let store = Flaky::default();
        pairs(&store, &signed(5, &[1, 2])).unwrap();
        let new = |counter| signed_with([6; 32], 1, &[(0, 9)], counter, &[1, 2]);
        for (counter, why) in [(4, ListRefused::Older), (5, ListRefused::Different)] {
            let told = pairs(&store, &new(counter));
            assert_eq!(told, Err(PairedAccountRefused::List(why)));
        }
        pairs(&store, &new(6)).unwrap();
    }

    /// CRYPTO_SPEC §16.2: a removed computer (3) added this one (1) with an account of its making.
    /// Then the person pairs with their own computer (2), or signs in with the password.
    #[test]
    fn after_a_removed_computer_added_this_one_the_real_account_is_checked() {
        let _turn = empty_cache();
        use ListRefused::{BringsBackRemoved, Older, OtherKey};
        let own_key = || signed_with([7; 32], 1, &[(0, 9)], 6, &[1, 2, 3]);
        let with_it = || signed(6, &[1, 2, 3]);
        let without_it = || signed(6, &[1, 3]);
        // The made-up account, the counter of the real list, why it stops, and whether the person
        // must confirm separately.
        type Case = (fn() -> NewSignIn, u64, Option<(ListRefused, bool)>);
        let cases: [Case; 6] = [
            (own_key, 5, Some((OtherKey, true))),
            (own_key, 9, Some((OtherKey, true))),
            (with_it, 5, Some((Older, false))),
            (with_it, 9, None),
            (without_it, 5, Some((Older, true))),
            (without_it, 9, Some((BringsBackRemoved, true))),
        ];
        for (n, (made_up, counter, stop)) in cases.into_iter().enumerate() {
            let store = Flaky::default();
            pairs(&store, &signed(4, &[1, 2])).unwrap();
            pairs(&store, &made_up()).unwrap();
            let real = signed_with(K5, 1, &[(0, 9)], counter, &[1, 2]);
            let Some((why, separately)) = stop else {
                let (s, list) = &real;
                assert_eq!(check_paired_account_locked(&store, s, list), Ok(()));
                takes(&store, &real).unwrap();
                sign_out(&store);
                continue;
            };
            let refused = match why {
                OtherKey => PairedAccountRefused::Mismatch,
                why => PairedAccountRefused::List(why),
            };
            assert_eq!(pairs(&store, &real), Err(refused), "case {n}");
            stops(&store, &real, why.sentence(), true);
            assert_eq!(accept_refused_list(false).is_err(), separately, "case {n}");
            accept_refused_list(true).unwrap();
            takes(&store, &real).unwrap();
            sign_out(&store);
        }
    }

    /// The device is on the furthest list this install took, so it doesn't count as removed there.
    /// That holds for a proven key only: with another one the person sees it marked.
    #[test]
    fn a_device_taken_back_is_marked_as_removed_under_an_unproven_key() {
        let _turn = empty_cache();
        let store = Flaky::default();
        takes(&store, &signed(9, &[1, 2])).unwrap();
        saved_under_another_spelling(&store, 5, |a| {
            a.removed = members_of(&signed(1, &[2]).1);
        });
        let new = |earlier: &[(u32, u8)]| signed_with([6; 32], 1, earlier, 10, &[1, 2]);
        stops(&store, &new(&[]), ListRefused::OtherKey.sentence(), true);
        let shown = refused_device_list().unwrap().devices;
        let marks: Vec<_> = shown.iter().map(|d| d.mark).collect();
        assert_eq!(marks, [ServedDeviceMark::Known, ServedDeviceMark::Removed]);
        takes(&store, &new(&[(0, 9)])).unwrap();
    }

    /// After a restore the relay's number can be 0 again, while this device still has other keys.
    #[test]
    fn earlier_keys_count_as_newer_ones_at_epoch_0_too() {
        let _turn = empty_cache();
        let store = Flaky::default();
        takes(&store, &signed_with([9; 32], 0, &[(1, 1)], 7, &[1, 2])).unwrap();
        let other = signed_with([6; 32], 0, &[], 8, &[1, 2]);
        stops(&store, &other, OTHER_KEY_IN_PLACE, false);
        // Without them the person is asked.
        let store = Flaky::default();
        takes(&store, &signed(7, &[1, 2])).unwrap();
        stops(&store, &other, ListRefused::OtherKey.sentence(), true);
    }

    /// Every account makes a key of its own.
    #[test]
    fn a_key_known_from_another_account_is_never_taken() {
        let _turn = empty_cache();
        for signed_out in [false, true] {
            let store = Flaky::default();
            takes(&store, &signed(5, &[1])).unwrap();
            if signed_out {
                store.clear_session_from_store().unwrap();
                *cred_cache().write().unwrap() = Default::default();
            }
            for mut new in [signed(6, &[1]), signed_with([6; 32], 1, &[(0, 9)], 6, &[1])] {
                new.0.tenant_id = Uuid::from_u128(1);
                stops(&store, &new, LIST_OF_ANOTHER_ACCOUNT, false);
            }
        }
    }

    /// Also when only the sign-in knows that key: an earlier version saved the anchor without one.
    #[test]
    fn a_key_known_from_the_sign_in_of_another_account_is_never_taken() {
        let _turn = empty_cache();
        let store = Flaky::default();
        takes(&store, &signed(5, &[1])).unwrap();
        let s = sample_session();
        let name = &anchor_names(&s.server_url, &s.email)[0];
        let mut a: AccountAnchor =
            serde_json::from_str(&store.get(name).unwrap().unwrap()).unwrap();
        a.list_key = None;
        store
            .set(name, &serde_json::to_string(&a).unwrap())
            .unwrap();
        for mut new in [signed(6, &[1]), signed_with([6; 32], 1, &[(0, 9)], 6, &[1])] {
            new.0.tenant_id = Uuid::from_u128(1);
            stops(&store, &new, LIST_OF_ANOTHER_ACCOUNT, false);
        }
    }

    #[test]
    fn a_list_checked_under_the_key_before_is_not_saved_under_the_new_one() {
        let _turn = empty_cache();
        let store = Flaky::default();
        let (mut before, list) = signed_with(K5, 5, &BEFORE, 7, &[1, 2]);
        takes(&store, &(before.clone(), list.clone())).unwrap();
        takes(&store, &signed_with([6; 32], 6, &[(5, 5)], 9, &[1, 2])).unwrap();

        let (now, result) = save_list(&store, &before, &list, "8", ListSource::Served).unwrap();
        assert_eq!((now.epoch, result), (6, Err(NotSaved::KeyChanged)));
        // One that this device had uploaded just before the change is behind it.
        save_uploaded_list(&store, &mut before, &list, "8").unwrap();
        assert_eq!((before.epoch, before.roster_counter), (6, 9));
        assert_eq!(saved(&store), (Some(9), Some(9)));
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
            assert_eq!(told.err(), Some(why.sentence().to_string()));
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
            assert_eq!(told.err(), Some(why.sentence().to_string()));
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
                    assert!(store_signed_in(&store, &s, &list, false, || ()).is_err());
                    accept_refused_list(false).unwrap();
                }
                if damaged {
                    store.set(other, "{").unwrap();
                } else {
                    *store.fails_for.lock().unwrap() = Some(other.clone());
                }
                let told = store_signed_in(&store, &s, &list, false, || panic!("not stored"));
                let told = told.err().unwrap();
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
            (ListSource::Served, Err(ListRefused::Older.into())),
        ] {
            let (now, result) = save_list(&store, &s, &list, "older", source).unwrap();
            assert_eq!((now.roster_counter, result), (6, expected));
        }
    }
}
