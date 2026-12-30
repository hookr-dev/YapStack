// SPDX-License-Identifier: AGPL-3.0-only
//! For tests only, here and in the apps: secrets kept in memory, and a sample sign-in. Built
//! only for this crate's tests or with the `test-support` feature, which the apps turn on for
//! their tests and nowhere else.

pub mod proxy;
pub mod test_device;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use base64::Engine as _;
use uuid::Uuid;

use crate::secrets::SecretStore;
use crate::types::Session;
use crate::B64;

#[derive(Default)]
pub struct MemoryStore(Mutex<BTreeMap<String, String>>);

impl SecretStore for MemoryStore {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().get(account).cloned())
    }
    fn set(&self, account: &str, value: &str) -> Result<(), String> {
        self.0.lock().unwrap().insert(account.into(), value.into());
        Ok(())
    }
    fn delete(&self, account: &str, _reason: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

pub fn temp_enc_path() -> PathBuf {
    std::env::temp_dir().join(format!("yapstack-sess-test-{}.enc", Uuid::new_v4()))
}

/// A session with realistically LARGE token/key material — the exact payload that
/// overflowed the Windows keychain when stored inline.
pub fn sample_session() -> Session {
    Session {
        server_url: "https://relay.example.com".into(),
        email: "owner@example.com".into(),
        vault_key_b64: B64.encode([9u8; 32]),
        epoch: 3,
        tenant_id: Uuid::from_u128(77),
        // Two ~800-char JWT-shaped tokens: comfortably over the 2560-UTF-16 cap.
        bearer: "h.".to_string() + &"A".repeat(800) + ".sig",
        refresh_token: Some("r.".to_string() + &"B".repeat(800) + ".sig"),
        device_fingerprint: Some("AAAABBBBCCCCDDDD".into()),
        sync_enabled: true,
        client_id: Uuid::from_u128(1234),
        device_sk_b64: B64.encode([7u8; 32]),
        salt_enc_b64: Some(B64.encode([2u8; 16])),
        roster_counter: 5,
        roster_fingerprint: Some("EEEEFFFFGGGGHHHH".into()),
        keyring_b64: None,
    }
}
