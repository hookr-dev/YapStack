//! What this install remembers about an account's signed device list (CRYPTO_SPEC §7.4): the
//! highest counter it has checked, and which list had it. It is kept in the session and, so
//! that it survives signing out, in the account's anchor. It only moves forward.

use std::collections::BTreeSet;

use super::*;

/// Why a correctly signed list is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListRefused {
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
    pub(super) fn sentence(self) -> &'static str {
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
pub(super) struct SavedList {
    counter: i64,
    /// Of the lists saved with that counter. Two of them can't both be right, so then no list
    /// with this counter is accepted.
    fingerprints: BTreeSet<String>,
}

impl SavedList {
    pub(super) fn none() -> Self {
        Self {
            counter: -1,
            fingerprints: BTreeSet::new(),
        }
    }

    pub(super) fn include(&mut self, counter: i64, fingerprint: Option<&str>) {
        if counter > self.counter {
            self.counter = counter;
            self.fingerprints.clear();
        }
        if counter == self.counter {
            self.fingerprints.extend(fingerprint.map(str::to_owned));
        }
    }

    pub(super) fn check(&self, counter: i64, fingerprint: &str) -> Result<(), ListRefused> {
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

/// One address for one relay: scheme and host in lower case, the host in its ASCII form,
/// without a final dot, a default port or a final slash.
fn canonical_address(server_url: &str) -> String {
    let typed = base_url(server_url);
    let Ok(url) = reqwest::Url::parse(&typed) else {
        return typed;
    };
    let plain = matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    let Some(host) = url.host_str().filter(|_| plain) else {
        return typed;
    };
    address(&url, host.strip_suffix('.').unwrap_or(host), url.port())
}

fn address(url: &reqwest::Url, host: &str, port: Option<u16>) -> String {
    let port = port.map(|p| format!(":{p}")).unwrap_or_default();
    let path = url.path().trim_end_matches('/');
    format!("{}://{host}{port}{path}", url.scheme())
}

/// The name of an account's anchor.
pub(super) fn anchor_account_name(server_url: &str, email: &str) -> String {
    anchor_name(&canonical_address(server_url), &email.to_lowercase())
}

fn anchor_name(address: &str, email: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(address.as_bytes());
    h.update([0u8]); // domain separator between the two fields
    h.update(email.as_bytes());
    let digest: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("{KEYCHAIN_ACCOUNT_ANCHOR_PREFIX}{digest}")
}

/// Every name an anchor of this account may have, the current one first. Earlier versions
/// used the address and email almost as typed, so the same account typed another way had
/// another anchor. An email with several accented capitals is found in the spelling given,
/// and all in lower or upper case, but not in a mixture.
fn anchor_names(server_url: &str, email: &str) -> Vec<String> {
    let typed = base_url(server_url);
    let canonical = canonical_address(server_url);
    let mut addresses = vec![canonical.clone(), typed];
    if let Ok(url) = reqwest::Url::parse(&canonical) {
        if let Some(host) = url.host_str() {
            let readable = idna::domain_to_unicode(host).0;
            for host in [host, readable.as_str()] {
                for host in [host.to_owned(), format!("{host}.")] {
                    for port in [url.port(), url.port_or_known_default()] {
                        addresses.push(address(&url, &host, port));
                    }
                }
            }
        }
    }
    let accented_upper: String = email
        .chars()
        .flat_map(|c| {
            let upper: Vec<char> = if c.is_ascii() {
                vec![c.to_ascii_lowercase()]
            } else {
                c.to_uppercase().collect()
            };
            upper
        })
        .collect();
    let emails = [
        email.to_lowercase(),
        email.to_ascii_lowercase(),
        accented_upper,
    ];
    let mut names = Vec::new();
    for address in &addresses {
        for email in &emails {
            let name = anchor_name(address, email);
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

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
pub(super) fn fill_list_key() -> Result<(), String> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(s) = load_session_from_store()? else {
        return Ok(());
    };
    for name in anchor_names(&s.server_url, &s.email) {
        let Some(json) = store_get(&name)? else {
            continue;
        };
        let mut a: AccountAnchor = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        if a.tenant_id == s.tenant_id && a.list_key.is_none() {
            a.list_key = list_key(&s);
            a.epoch = s.epoch;
            let json = serde_json::to_string(&a).map_err(|e| e.to_string())?;
            store_set(&name, &json)?;
        }
    }
    Ok(())
}

fn load_anchors(server_url: &str, email: &str) -> Result<Vec<AccountAnchor>, String> {
    let mut anchors = Vec::new();
    for name in anchor_names(server_url, email) {
        // The first thing a sign-in reads, so the person is told in words.
        let entry = store_get(&name).map_err(|e| {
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
pub(super) fn knows_account(s: &Session) -> Result<bool, String> {
    Ok(load_anchors(&s.server_url, &s.email)?
        .iter()
        .any(|a| !a.forgotten && a.tenant_id == s.tenant_id))
}

/// Mark every anchor of the account forgotten, in every spelling. Routine sign-out MUST NOT.
pub(super) fn forget_account_anchor(server_url: &str, email: &str) -> Result<(), String> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for name in anchor_names(server_url, email) {
        if let Some(json) = store_get(&name)? {
            let mut anchor: AccountAnchor =
                serde_json::from_str(&json).map_err(|e| e.to_string())?;
            anchor.forgotten = true;
            let json = serde_json::to_string(&anchor).map_err(|e| e.to_string())?;
            store_set(&name, &json)?;
        }
    }
    // What this device noted about the account goes with it.
    forget_notices(server_url, email)
}

/// Delete every anchor of the account, for tests that start from nothing.
#[cfg(test)]
pub(super) fn clear_account_anchor(server_url: &str, email: &str) -> Result<(), String> {
    for name in anchor_names(server_url, email) {
        store_delete(&name, DELETE_REASON_SIGN_OUT)?;
    }
    Ok(())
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

pub(super) fn members_of(roster: &SignedRoster) -> Vec<AnchorMember> {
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
pub(super) fn saved_members(
    server_url: &str,
    email: &str,
    tenant: Option<Uuid>,
) -> Result<(Option<Vec<AnchorMember>>, Vec<AnchorMember>), String> {
    let anchors = load_anchors(server_url, email)?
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
pub(super) fn store_anchor(s: &Session, roster: Option<&SignedRoster>) -> Result<(), String> {
    let (old_members, old_removed) = saved_members(&s.server_url, &s.email, Some(s.tenant_id))?;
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
    store_set(&anchor_account_name(&s.server_url, &s.email), &json)
}

/// Save `s` as the only baseline of its account: a new account, or one whose list the person
/// accepted after a restore.
pub(super) fn replace_account_anchor(s: &Session, roster: &SignedRoster) -> Result<(), String> {
    store_anchor(s, Some(roster))?;
    for name in anchor_names(&s.server_url, &s.email).iter().skip(1) {
        store_delete(name, DELETE_REASON_OVERWRITE)?;
    }
    Ok(())
}

/// Whether `served` is not the salt this device knows for the account (§3.2-C3). `false` on a
/// device that knows none. A relay that was set up again has another account under the same
/// address and email, so one of several is enough, but one account has one salt.
pub(super) fn salt_is_unexpected(
    server_url: &str,
    email: &str,
    served: &[u8],
) -> Result<bool, String> {
    let mut known: Vec<(Uuid, Vec<u8>)> = load_anchors(server_url, email)?
        .into_iter()
        .filter(|a| !a.forgotten)
        .filter_map(|a| Some((a.tenant_id, B64.decode(a.salt_enc_b64?).ok()?)))
        .collect();
    if known.is_empty() {
        let session = load_session()?.filter(|s| is_account(s, server_url, email));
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

pub(super) fn store_session_and_cache_locked(s: &Session) -> Result<(), String> {
    store_session_to_store_locked(s)?;
    let mut g = cred_cache().write().unwrap_or_else(|e| e.into_inner());
    g.session = Some(s.clone());
    g.loaded = true;
    Ok(())
}

#[cfg(test)]
pub(super) fn store_account_anchor(
    server_url: &str,
    email: &str,
    anchor: &AccountAnchor,
) -> Result<(), String> {
    let json = serde_json::to_string(anchor).map_err(|e| e.to_string())?;
    store_set(&anchor_account_name(server_url, email), &json)
}

#[cfg(test)]
pub(super) fn load_account_anchor(
    server_url: &str,
    email: &str,
) -> Result<Option<AccountAnchor>, String> {
    store_get(&anchor_account_name(server_url, email))?
        .map(|json| serde_json::from_str(&json).map_err(|e| e.to_string()))
        .transpose()
}

// ----- Moving forward -----

/// Everything saved about the account `s` is signed in to. The session names its account, so
/// an anchor of another one, from before the relay was set up again, says nothing about it.
fn saved_for_session(s: &Session) -> Result<SavedList, String> {
    let mut saved = SavedList::none();
    saved.include(s.roster_counter, s.roster_fingerprint.as_deref());
    for a in load_anchors(&s.server_url, &s.email)? {
        if a.tenant_id == s.tenant_id {
            saved.include(a.roster_counter, a.roster_fingerprint.as_deref());
        }
    }
    Ok(saved)
}

pub(super) enum ListSource {
    /// Read from the relay.
    Served,
    /// Signed by this device and accepted by the relay.
    Uploaded,
}

/// Compare a verified list with what is saved at this moment and save it, in one step under
/// the session lock. `account` is the session the command started with. Returns the session
/// as it is now, and why the list was refused if it was.
pub(super) fn save_list(
    account: &Session,
    roster: &SignedRoster,
    fingerprint: &str,
    source: ListSource,
) -> Result<(Session, Result<(), ListRefused>), String> {
    let counter = roster.counter as i64;
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut s = load_session_from_store()?
        .filter(|s| same_account(s, account))
        .ok_or_else(|| "The sign-in changed meanwhile. Try again.".to_string())?;
    if roster.vault_key_epoch != s.epoch {
        return Ok((s, Err(ListRefused::OtherEpoch)));
    }
    match (saved_for_session(&s)?.check(counter, fingerprint), source) {
        (Ok(()), source) => {
            let (before, _) = saved_members(&s.server_url, &s.email, Some(s.tenant_id))?;
            s.roster_counter = counter;
            s.roster_fingerprint = Some(fingerprint.to_owned());
            store_session_and_cache_locked(&s)?;
            store_anchor(&s, Some(roster))?;
            // Only a list read from the relay can name a device another device added
            // (CRYPTO_SPEC §15.9).
            if matches!(source, ListSource::Served) {
                note_added(&s, before.as_deref(), &members_of(roster))?;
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
pub(super) async fn reanchor_roster(
    session: &mut Session,
    vault_key: &[u8; 32],
) -> Result<SignedRoster, String> {
    let mut retried = false;
    loop {
        let before = saved_for_session(session)?.counter;
        let fetched = http_get_roster(session).await?;
        let (roster, fingerprint) = verify_roster_signed(
            Some(&fetched.device_list),
            Some(&fetched.signature),
            vault_key,
        )?;
        check_relay_counter_matches_signed(fetched.counter, roster.counter)?;
        let counter = roster.counter as i64;
        let (now, result) = save_list(session, &roster, &fingerprint, ListSource::Served)?;
        *session = now;
        match result {
            Ok(()) => return Ok(roster),
            // Another command saved a newer list while this answer was on its way.
            Err(ListRefused::Older) if !retried && counter >= before => retried = true,
            Err(refused) => return Err(refused.while_signed_in()),
        }
    }
}

/// Save the list this device signed, once the relay has accepted it.
pub(super) fn save_uploaded_list(
    session: &mut Session,
    roster: &SignedRoster,
    fingerprint: &str,
) -> Result<(), String> {
    let (now, result) = save_list(session, roster, fingerprint, ListSource::Uploaded)?;
    *session = now;
    result.map_err(ListRefused::while_signed_in)
}

/// Write the anchor from a session, without moving it back.
pub(super) fn persist_account_anchor(s: &Session) -> Result<(), String> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let saved = saved_for_session(s)?;
    let mut s = s.clone();
    s.roster_counter = saved.counter;
    let mut fingerprints = saved.fingerprints.into_iter();
    s.roster_fingerprint = fingerprints.next();
    if fingerprints.next().is_some() {
        return Ok(()); // Two that contradict each other stay as they are.
    }
    store_anchor(&s, None)
}

/// Before signing out: an anchor that exists only under an older spelling gets its current
/// name, because the spelling it was saved with is known for certain only now.
pub(super) fn rename_account_anchor(s: &Session) -> Result<(), String> {
    let current = anchor_account_name(&s.server_url, &s.email);
    if store_get(&current)?.is_some() || load_anchors(&s.server_url, &s.email)?.is_empty() {
        return Ok(());
    }
    persist_account_anchor(s)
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

pub(super) fn compare_with_saved(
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
pub(super) fn refused_device_list() -> Option<RefusedDeviceListDto> {
    REFUSED_LIST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|r| r.shown.clone())
}

/// The person says the relay was restored from a backup. The next sign-in takes the list the
/// last one was refused for, and no other. A list that brings back a removed device or has
/// another key needs `bring_back_removed`, so that is the person's own choice.
pub(super) fn accept_refused_list(bring_back_removed: bool) -> Result<(), String> {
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
pub(super) fn store_signed_in(
    session: &Session,
    roster: &SignedRoster,
    first_list: bool,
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
    let (before, _) = saved_members(&session.server_url, &session.email, Some(session.tenant_id))?;
    // Remembered before anything is stored: whether this device ever knew the account.
    let knew_account = knows_account(session)?;
    if accepted {
        store_session_and_cache_locked(session)?;
        replace_account_anchor(session, roster)?;
        if !knew_account {
            super::recovery_code::note_joined(session);
        }
        note_added(session, before.as_deref(), &members_of(roster))?;
        drop_staged_for_sign_in();
        super::pairing_check::save_enrolled_set();
        return clear_refusals(&session.server_url, &session.email);
    }
    let anchors = load_anchors(&session.server_url, &session.email)?;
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
    let live =
        load_session_from_store()?.filter(|s| is_account(s, &session.server_url, &session.email));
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
    store_session_and_cache_locked(session)?;
    store_anchor(session, Some(roster))?;
    if !knew_account {
        super::recovery_code::note_joined(session);
    }
    note_added(session, before.as_deref(), &members_of(roster))?;
    // A staged pairing doesn't survive a sign-in (CRYPTO_SPEC §15.4).
    drop_staged_for_sign_in();
    // A password or recovery sign-in saves the enrolled set (CRYPTO_SPEC PD1).
    super::pairing_check::save_enrolled_set();
    // A new sign-in is a new request to join (CRYPTO_SPEC §15.10).
    clear_refusals(&session.server_url, &session.email)
}

// ----- Pairing -----

/// Why an account handed over by pairing doesn't fit what this install saved for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PairedAccountRefused {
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
pub(super) fn check_paired_account_locked(
    session: &Session,
    roster: &SignedRoster,
) -> Result<(), PairedAccountRefused> {
    let anchors = load_anchors(&session.server_url, &session.email)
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
