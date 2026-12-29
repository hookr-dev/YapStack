// SPDX-License-Identifier: AGPL-3.0-only
//! This install's own signing key and id (CRYPTO_SPEC §7.1).

use base64::Engine as _;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::cache::{load_identity, load_session, store_identity};
use crate::secrets::{SecretStore, SessionStore, KEYCHAIN_ACCOUNT_IDENTITY};
use crate::B64;

/// This install's persistent device identity (§7.1), held in its OWN keychain entry so it
/// SURVIVES sign-out. `client_id` is the stable §7.1 UUIDv4; `device_sk_b64` is the private
/// Ed25519 signing seed — kept in the keychain, NEVER transmitted (only the public key is
/// listed in the roster, §7.5). The session entry may still carry a convenience copy, but
/// THIS entry is the single source of truth for identity. No `Debug` (holds the seed).
#[derive(Clone, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub client_id: Uuid,
    /// base64 of this device's 32-byte Ed25519 signing seed (§7.1).
    pub device_sk_b64: String,
}

impl DeviceIdentity {
    pub fn seed(&self) -> Result<[u8; 32], String> {
        let bytes = B64
            .decode(self.device_sk_b64.as_bytes())
            .map_err(|_| "corrupt device_sk in keychain".to_string())?;
        bytes
            .try_into()
            .map_err(|_| "device_sk wrong length".to_string())
    }
}

pub fn load_identity_from_store(
    store: &impl SecretStore,
) -> Result<Option<DeviceIdentity>, String> {
    match store.get(KEYCHAIN_ACCOUNT_IDENTITY)? {
        Some(json) => serde_json::from_str(&json)
            .map(Some)
            .map_err(|e| e.to_string()),
        None => Ok(None),
    }
}

/// The same, but an entry that was read and can't be used counts as none: the next sign-in
/// replaces it. Only a read that failed is an error, since the entry may be fine.
pub fn load_identity_or_none_if_damaged(
    store: &impl SecretStore,
) -> Result<Option<DeviceIdentity>, String> {
    let entry = store.get(KEYCHAIN_ACCOUNT_IDENTITY)?;
    Ok(entry.and_then(|json| {
        serde_json::from_str(&json)
            .map_err(|_| tracing::warn!("sync: the device identity entry is damaged"))
            .ok()
    }))
}

pub fn store_identity_to_store(
    store: &impl SecretStore,
    id: &DeviceIdentity,
) -> Result<(), String> {
    let json = serde_json::to_string(id).map_err(|e| e.to_string())?;
    store.set(KEYCHAIN_ACCOUNT_IDENTITY, &json)
}

/// The SINGLE SOURCE OF TRUTH for this install's device identity (§7.1) — used by signup,
/// login, recovery, the roster, and the drain. Returns `(ed25519_seed, client_id)`.
///
/// Resolution order:
///  1. the persistent IDENTITY keychain entry, if present (survives sign-out);
///  2. MIGRATION — an existing session entry's identity (a pre-upgrade install whose id
///     lived only in the session), promoted into and persisted as the identity entry;
///  3. a freshly minted `client_id` + Ed25519 seed, PERSISTED to the identity entry before
///     returning so it is stable from now on.
///
/// A store that couldn't be read is an error at every step, and nothing is made or saved.
///
/// Because the identity survives sign-out, a re-login on the SAME install presents the SAME
/// `client_id` and is recognised as the existing device — NOT re-enrolled as PENDING. A
/// genuinely NEW install has neither entry, so it mints a fresh id and DOES enrol as a
/// PENDING device (§7.5) — the approval flow for a new machine (e.g. a Windows join) is
/// unaffected.
pub fn load_or_create_device_identity(
    store: &impl SessionStore,
) -> Result<([u8; 32], Uuid), String> {
    // Before anything is sent: signing in reads both, and saves over both.
    let session = load_session(store)?;
    // 1. Authoritative identity entry.
    if let Some(id) = load_identity(store)? {
        if let Ok(seed) = id.seed() {
            return Ok((seed, id.client_id));
        }
        // Corrupt identity entry — fall through and re-mint below.
    }
    // 2. Migrate a pre-upgrade session-only identity into the identity entry.
    if let Some(s) = session {
        if !s.device_sk_b64.is_empty() {
            let id = DeviceIdentity {
                client_id: s.client_id,
                device_sk_b64: s.device_sk_b64,
            };
            if let Ok(seed) = id.seed() {
                store_identity(store, &id)?;
                return Ok((seed, id.client_id));
            }
        }
    }
    // 3. Fresh install: mint + persist so the id is stable across sign-out from now on.
    let mut seed = [0u8; 32];
    OsRng.fill_bytes(&mut seed);
    let id = DeviceIdentity {
        client_id: Uuid::new_v4(),
        device_sk_b64: B64.encode(seed),
    };
    store_identity(store, &id)?;
    Ok((seed, id.client_id))
}
