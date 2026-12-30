// SPDX-License-Identifier: AGPL-3.0-only
//! For tests only, here and in the apps: secrets kept in memory, a sample sign-in, and
//! the steps of turning on sync, where a test can inject a failure. Built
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

pub use crate::cutover::*;

/// What the lanes report is process-wide. A test that sets it holds this.
#[cfg(test)]
pub static SESSION_SLOT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

/// A small library made by the migrations, closed, with the rows of the desktop's own fixture.
#[cfg(test)]
pub fn library() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("yapstack.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    yapstack_schema::run_migrations(
        &conn,
        &yapstack_schema::migrations(),
        &|_, _| Ok(()),
        |_, e| Err(e),
    )
    .unwrap();
    yapstack_sync::schema::apply_out_of_band_alters(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO sessions (id, title, source) VALUES ('s1','First','Mic'), ('s2','Second','Mic'); \
         INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds) \
         VALUES ('g1','s1','Mic','hello searchable world',0,1), ('g2','s1','Mic','another segment here',1,1);",
    )
    .unwrap();
    (dir, path)
}
