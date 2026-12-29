// SPDX-License-Identifier: AGPL-3.0-only
//! This install's own signing key and id (CRYPTO_SPEC §7.1).

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::secrets::{SecretStore, KEYCHAIN_ACCOUNT_IDENTITY};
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

pub fn store_identity_to_store(
    store: &impl SecretStore,
    id: &DeviceIdentity,
) -> Result<(), String> {
    let json = serde_json::to_string(id).map_err(|e| e.to_string())?;
    store.set(KEYCHAIN_ACCOUNT_IDENTITY, &json)
}
