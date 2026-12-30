// SPDX-License-Identifier: AGPL-3.0-only
//! The names of the saved entries, why one may be deleted, and the stores an app provides.

use crate::types::Session;

/// Where an app keeps its few small secrets, by name: the system's secret store. Each app brings
/// its own, and nothing in this crate chooses one.
pub trait SecretStore {
    fn get(&self, account: &str) -> Result<Option<String>, String>;
    fn set(&self, account: &str, value: &str) -> Result<(), String>;
    /// `reason` says why the entry goes, for the log line the store writes.
    fn delete(&self, account: &str, reason: &str) -> Result<(), String>;
}

/// Where an app saves the sign-in, which holds the vault key and is too large for some secret
/// stores. An implementation must seal what it saves, as [`crate::session_file`] does, and keep
/// the key in its [`SecretStore`]. It must never write a readable copy.
///
/// Saves are kept apart by [`crate::session_file::session_store_lock`], which a thread can't take
/// twice. [`Self::store_session_to_store`] takes it. [`Self::store_session_to_store_locked`] is
/// for a caller that holds it already, to read, change and save with no other save in between: it
/// must not take the lock, or that caller waits for itself for ever.
pub trait SessionStore: SecretStore {
    /// `Ok(None)` means nobody is signed in. A store that couldn't be read is an `Err`: the cache
    /// passes it on, so that nobody acts on it as if signed out, and reads again at the next
    /// call.
    fn load_session_from_store(&self) -> Result<Option<Session>, String>;
    fn store_session_to_store(&self, s: &Session) -> Result<(), String>;
    fn store_session_to_store_locked(&self, s: &Session) -> Result<(), String>;
    /// Sign-out: removes the saved sign-in and its key. The device's identity stays.
    fn clear_session_from_store(&self) -> Result<(), String>;
    /// The one log line per start that says what was found, and where. Called on every read of
    /// the cache, so an implementation writes it once.
    fn log_session_boot_trace(&self, read_error: bool);
}

/// Session wrapping-key account (T029). Holds ONLY a base64-encoded random 32-byte
/// XChaCha20-Poly1305 key (~44 chars — far under every platform's credential limit). The
/// session JSON itself is encrypted under this key and written to `session_enc_path()`; the
/// keychain never again stores the oversized session BLOB. Same service as the session/identity
/// entries; distinct account so sign-out clears the key + file without touching `identity-v1`.
pub const KEYCHAIN_ACCOUNT_SESSION_KEY: &str = "session-key-v1";

/// A DISTINCT keychain account (same service) holding ONLY this install's persistent
/// device identity (§7.1): `client_id` + the Ed25519 signing seed. Deliberately separate
/// from the session entry so sign-out — which deletes the session entry — never destroys
/// the identity. If the two shared one entry, sign-out→sign-in on the SAME machine would
/// lose the id, mint a fresh one, and re-enrol as a phantom PENDING device (§7.5). This
/// entry survives sign-out; only the session entry is cleared.
pub const KEYCHAIN_ACCOUNT_IDENTITY: &str = "identity-v1";

// ----- Deletion-reason vocabulary (R10 fix 5) -----
//
// Every credential / sealed-file removal (or replacement) carries an explicit REASON that is
// logged at the delete site. After R10 fix 1 (non-destructive reads) the ONLY two reasons a
// production build may ever remove or replace either session component are an explicit user
// sign-out and a successful overwrite by a fresh sign-in — nothing on a read/boot path may
// delete. These are the exhaustive production inventory; any third reason appearing in a log
// is a regression. The staged pairing record (CRYPTO_SPEC §15.4) is not a session component
// and has its own reason, `pairing_record`.

/// Reason: the user explicitly signed out (`clear_session_wrapped`). Removes BOTH the sealed
/// file and the wrapping-key entry.
pub const DELETE_REASON_SIGN_OUT: &str = "user_sign_out";

/// Reason: a fresh sign-in overwrote an existing wrapped session (`store_session_wrapped`) —
/// the sealed file is replaced via atomic rename and the wrapping-key entry via `set_key`.
pub const DELETE_REASON_OVERWRITE: &str = "overwrite";

/// Reason: a staged pairing record was answered, dropped or replaced (CRYPTO_SPEC §15.4). It
/// is never the session itself.
pub const DELETE_REASON_PAIRING_RECORD: &str = "pairing_record";
