// SPDX-License-Identifier: AGPL-3.0-only
//! What a device remembers about each account outside the sign-in, by entry in the app's store:
//! the names of the entries, the type of the account's anchor, whether this device was declined or
//! removed, and the devices it noticed being added (CRYPTO_SPEC §15.9, §15.10).

use crate::cache::load_session;
use crate::recovery_record::forget_recovery_code_notices;
use crate::relay::base_url;
use crate::secrets::{SecretStore, SessionStore, DELETE_REASON_OVERWRITE};
use crate::session_file::session_store_lock;
use crate::types::{AddedDevice, Session};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// ----- Anchors, and the spellings they may be saved under -----

/// Account-name PREFIX (same service) for the per-account anchor entries (item 1). The full
/// account name appends a SHA-256 of (server_url, email) — see [`anchor_account_name`]. These
/// entries SURVIVE sign-out (only `sync_forget_account` clears them) and hold the tenant
/// binding + §3.2-C3 / §7.4 anti-substitution baselines.
pub const KEYCHAIN_ACCOUNT_ANCHOR_PREFIX: &str = "account-anchor-v1:";

/// Per-account anchor (item 1), held in its OWN keychain entry keyed by (server_url, email) so
/// it SURVIVES sign-out — unlike the sealed session, which is deleted on sign-out. It records
/// the account's tenant binding plus the two LOCKED anti-substitution baselines
/// (`salt_enc_b64`, §3.2-C3; `roster_counter`, §7.4) so a routine sign-out → sign-in on the
/// SAME install no longer reverts a known device to TOFU. Multiple accounts each get their own
/// anchor entry; `sync_forget_account` is the ONLY path that clears one. NEVER stores key or
/// token material — only the public tenant id, epoch, salt, and roster metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountAnchor {
    pub tenant_id: Uuid,
    pub epoch: u32,
    #[serde(default)]
    pub salt_enc_b64: Option<String>,
    #[serde(default)]
    pub roster_counter: i64,
    #[serde(default)]
    pub roster_fingerprint: Option<String>,
    /// The public key that list was signed with (§7.2, base64), which stands for the vault key
    /// (§16.2). Missing in anchors saved by earlier versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_key: Option<String>,
    /// The devices on that list. Missing in anchors saved by earlier versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<AnchorMember>>,
    /// Devices that were on a list this install saved and left a later one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<AnchorMember>,
    /// The person chose "Forget this account on this device". The anchor no longer flags a
    /// different salt, but it still counts for a sign-in that returns the same tenant or salt,
    /// because a relay that was really set up again has neither.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forgotten: bool,
}

/// A device on a saved list: its key's fingerprint (§7.5.5) and its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnchorMember {
    pub fingerprint: String,
    pub label: String,
}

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
pub fn anchor_account_name(server_url: &str, email: &str) -> String {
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
pub fn anchor_names(server_url: &str, email: &str) -> Vec<String> {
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

pub fn account_entry(prefix: &str, server_url: &str, email: &str) -> String {
    let anchor = anchor_account_name(server_url, email);
    format!(
        "{prefix}{}",
        anchor
            .strip_prefix(KEYCHAIN_ACCOUNT_ANCHOR_PREFIX)
            .unwrap_or(&anchor)
    )
}

// ----- A declined device -----

/// Remembers that the relay refused this device's renewal because its request was declined,
/// so that the page still says so once the sign-in is gone, and after a restart.
pub fn mark_declined(store: &impl SecretStore, s: &Session) -> Result<(), String> {
    store.set(
        &account_entry(DECLINED_PREFIX, &s.server_url, &s.email),
        &s.client_id.to_string(),
    )
}

pub fn was_declined(store: &impl SecretStore, s: &Session) -> Result<bool, String> {
    Ok(store
        .get(&account_entry(DECLINED_PREFIX, &s.server_url, &s.email))?
        .is_some_and(|id| id == s.client_id.to_string()))
}

/// A new sign-in is a new request.
fn clear_declined(store: &impl SecretStore, server_url: &str, email: &str) -> Result<(), String> {
    store.delete(
        &account_entry(DECLINED_PREFIX, server_url, email),
        DELETE_REASON_OVERWRITE,
    )
}

const DECLINED_PREFIX: &str = "declined-v1:";

// ----- A removed device -----

/// Remembers that this device was removed by another device (SYNC_SPEC §15.D), so that the
/// page still says so once its sign-in can't be renewed, and after a restart.
pub fn mark_removed(store: &impl SecretStore, s: &Session) -> Result<(), String> {
    store.set(
        &account_entry(REMOVED_PREFIX, &s.server_url, &s.email),
        &s.client_id.to_string(),
    )
}

pub fn was_removed(store: &impl SecretStore, s: &Session) -> Result<bool, String> {
    Ok(store
        .get(&account_entry(REMOVED_PREFIX, &s.server_url, &s.email))?
        .is_some_and(|id| id == s.client_id.to_string()))
}

pub fn clear_removed(
    store: &impl SecretStore,
    server_url: &str,
    email: &str,
) -> Result<(), String> {
    store.delete(
        &account_entry(REMOVED_PREFIX, server_url, email),
        DELETE_REASON_OVERWRITE,
    )
}

const REMOVED_PREFIX: &str = "removed-v1:";

/// A new sign-in is a new request: it was neither declined nor removed.
pub fn clear_refusals(
    store: &impl SecretStore,
    server_url: &str,
    email: &str,
) -> Result<(), String> {
    clear_declined(store, server_url, email)?;
    clear_removed(store, server_url, email)
}

/// Forgetting an account on this device also forgets that it was declined or removed there
/// which devices it noticed, and what it knew of the recovery code.
pub fn forget_notices(
    store: &impl SecretStore,
    server_url: &str,
    email: &str,
) -> Result<(), String> {
    clear_refusals(store, server_url, email)?;
    forget_recovery_code_notices(store, server_url, email)?;
    store.delete(
        &account_entry(ADDED_PREFIX, server_url, email),
        DELETE_REASON_OVERWRITE,
    )
}

// ----- A device was added -----

const ADDED_PREFIX: &str = "added-devices-v1:";

pub fn added_devices(store: &impl SecretStore, s: &Session) -> Result<Vec<AddedDevice>, String> {
    store
        .get(&account_entry(ADDED_PREFIX, &s.server_url, &s.email))?
        .map(|json| serde_json::from_str(&json).map_err(|e| e.to_string()))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn store_added(store: &impl SecretStore, s: &Session, added: &[AddedDevice]) -> Result<(), String> {
    let name = account_entry(ADDED_PREFIX, &s.server_url, &s.email);
    if added.is_empty() {
        return store.delete(&name, DELETE_REASON_OVERWRITE);
    }
    store.set(
        &name,
        &serde_json::to_string(added).map_err(|e| e.to_string())?,
    )
}

/// After a list read from the relay was verified and saved: every member that the list saved
/// before it didn't have gets a notice. With no members saved before, as on the first read after
/// an update and on a new device's own first read, nothing is shown. Lists this device signed
/// itself don't come here.
pub fn note_added(
    store: &impl SecretStore,
    s: &Session,
    before: Option<&[AnchorMember]>,
    now: &[AnchorMember],
) -> Result<(), String> {
    let Some(before) = before else {
        return Ok(());
    };
    let mut added = added_devices(store, s)?;
    let len = added.len();
    for m in now {
        let new = !before.iter().any(|b| b.fingerprint == m.fingerprint);
        let own = s.device_fingerprint.as_deref() == Some(m.fingerprint.as_str());
        if new && !own && !added.iter().any(|a| a.fingerprint == m.fingerprint) {
            added.push(AddedDevice {
                name: m.label.clone(),
                fingerprint: m.fingerprint.clone(),
            });
        }
    }
    if added.len() == len {
        return Ok(());
    }
    store_added(store, s, &added)
}

pub fn dismiss_added(store: &impl SessionStore, fingerprint: &str) -> Result<(), String> {
    let s = load_session(store)?.ok_or_else(|| "Sign in first.".to_string())?;
    // Under the lock that saving a list takes, so a notice noted meanwhile isn't lost.
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut added = added_devices(store, &s)?;
    added.retain(|a| a.fingerprint != fingerprint);
    store_added(store, &s, &added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recovery_record::{note_joined, record, Known};
    use crate::test_support::{sample_session, MemoryStore};

    /// Installed apps have entries under these names.
    #[test]
    fn an_account_keeps_its_name_however_it_is_typed() {
        let name = anchor_account_name("https://relay.example.com", "owner@example.com");
        assert_eq!(
            name,
            "account-anchor-v1:416083273ab2e24c51d21b0a12dc128c75209a1510445be1caa3ee16d34eaeeb"
        );
        for (url, email) in [
            ("HTTPS://Relay.Example.com:443/", "Owner@Example.com"),
            ("https://relay.example.com.", "owner@example.com"),
        ] {
            assert_eq!(anchor_account_name(url, email), name, "{url}");
            assert_eq!(anchor_names(url, email)[0], name, "{url}");
        }
    }

    #[test]
    fn what_is_remembered_belongs_to_one_account_and_goes_when_it_is_forgotten() {
        let store = MemoryStore::default();
        let s = sample_session();
        let mut other = s.clone();
        other.email = "other@example.com".into();
        for s in [&s, &other] {
            mark_declined(&store, s).unwrap();
            mark_removed(&store, s).unwrap();
            note_joined(&store, s);
            let new = AnchorMember {
                fingerprint: "NEW".into(),
                label: "New Mac".into(),
            };
            note_added(&store, s, Some(&[]), &[new]).unwrap();
        }
        forget_notices(&store, &s.server_url, &s.email).unwrap();
        for (s, kept) in [(&s, false), (&other, true)] {
            assert_eq!(was_declined(&store, s).unwrap(), kept);
            assert_eq!(was_removed(&store, s).unwrap(), kept);
            assert_eq!(added_devices(&store, s).unwrap().len(), usize::from(kept));
            assert_eq!(record(&store, s).unwrap().known == Known::Joined, kept);
        }
    }

    /// A record that can't be read must not pass as an empty one: the notices in it would be lost
    /// the next time it is saved.
    #[test]
    fn a_damaged_record_is_not_taken_for_an_empty_one() {
        let s = sample_session();
        let entry = |prefix| account_entry(prefix, &s.server_url, &s.email);

        let store = MemoryStore::default();
        store.set(&entry(ADDED_PREFIX), "[{").unwrap();
        assert!(added_devices(&store, &s).is_err());
        let new = AnchorMember {
            fingerprint: "NEW".into(),
            label: "New Mac".into(),
        };
        assert!(note_added(&store, &s, Some(&[]), &[new]).is_err());
        let kept = store.get(&entry(ADDED_PREFIX)).unwrap();
        assert_eq!(kept.as_deref(), Some("[{"));

        store.set(&entry("recovery-code-v1:"), "{").unwrap();
        assert!(record(&store, &s).is_err());
        note_joined(&store, &s);
        let kept = store.get(&entry("recovery-code-v1:")).unwrap();
        assert_eq!(kept.as_deref(), Some("{"));
    }
}
