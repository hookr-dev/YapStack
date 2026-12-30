// SPDX-License-Identifier: AGPL-3.0-only
//! The saved sign-in: a sealed file, and the key that opens it in the app's secret store.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use base64::Engine as _;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::durable::*;
use crate::secrets::*;
use crate::types::Session;
use crate::B64;

/// AAD domain binding the at-rest session file envelope (T029). Distinct from every key-wrap /
/// changeset / setting domain so a session ciphertext can never be confused with another
/// surface (CRYPTO_SPEC §5 domain separation). Bound as the second AAD field after the
/// authenticated version byte.
///
/// R3 anti-rollback: bumped `v1 → v2` when `vault_key_epoch` was added as a THIRD AAD field
/// (`session_aad`). A `v1` blob (domain-only AAD, no epoch) can never open under the `v2` AAD,
/// so any file sealed by an older build fails cleanly → signed-out degrade. This is safe by
/// construction: there are ZERO production installs and dev builds use the plaintext debug
/// store, so no migration path is owed (T029 compatibility call).
const SESSION_STORE_DOMAIN: &[u8] = b"yapstack.session.store.v2";

/// The at-rest sealed-session filename, joined onto the resolved store directory.
pub const SESSION_ENC_FILENAME: &str = "sync-session.enc";

// ----- Key-wrapped session store (T029: Windows credential-blob overflow fix) -----
//
// The OS keychain caps credential blobs on Windows (`CRED_MAX_CREDENTIAL_BLOB_SIZE` = 2560
// UTF-16 chars); the full session JSON (tokens + vault key + roster metadata) blows past it,
// failing sign-in. macOS Keychain has no such cap, so this only ever surfaced on Windows —
// but the fix is UNIFORM across platforms (no Windows special-case): the keychain now holds
// ONLY a random 32-byte wrapping key (base64, ~44 chars); the session JSON is sealed under
// that key (XChaCha20-Poly1305, matching `yapstack-sync::crypto` conventions — version byte
// first, random 192-bit nonce, AAD = LP(version, domain)) and written to `sync-session.enc`.
// `identity-v1` is UNCHANGED (small, and its survives-sign-out semantics from T019 must hold).

/// The keychain / dev-store value backing the wrapped session: the random 32-byte wrapping
/// key (base64) AND the `vault_key_epoch` of the session currently sealed under it. The epoch
/// is bound into the sealed file's AAD (`session_aad`) and re-checked on open. This is the
/// anti-rollback binding (T029 Judge): an attacker with FILE access but NOT keychain access
/// cannot swap in an OLDER sealed session under the same wrapping key, because that older blob
/// was sealed at a lower epoch and its AAD no longer matches the keychain-recorded epoch → the
/// AEAD open fails → clean signed-out. The guarantee holds only against a file-only attacker;
/// a full keychain compromise is out of scope (that adversary already holds the wrapping key).
#[derive(Serialize, Deserialize)]
struct WrapKeyEntry {
    /// base64 of the 32-byte XChaCha20-Poly1305 wrapping key.
    k: String,
    /// `vault_key_epoch` of the session sealed under `k` (§7.4 anti-rollback binding).
    #[serde(default)]
    epoch: u32,
    /// The epoch of the session about to replace that one. Present only while a session of
    /// another epoch is being saved: if the app stops then, the file opens with one of the two
    /// (CRYPTO_SPEC §16.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next_epoch: Option<u32>,
}

/// AAD for the at-rest session envelope: `LP(version, SESSION_STORE_DOMAIN, epoch_u32)`. The
/// `epoch` is bound as the third field per the CRYPTO_SPEC `wrap.data` convention (§5) so a
/// session sealed at one epoch cannot be opened as another — the rollback binding. Domain is
/// `v2` (was `v1` without this field), so a `v1` blob fails to open here (clean degrade).
fn session_aad(epoch: u32) -> Vec<u8> {
    yapstack_crypto::aead::lp(&[
        &[yapstack_crypto::VERSION],
        SESSION_STORE_DOMAIN,
        &epoch.to_be_bytes(),
    ])
}

/// Seal the session JSON under the wrapping key. Standard envelope
/// (`0x01 || nonce24 || ct||tag`) via `yapstack-crypto::aead::seal_standard`, AAD =
/// `session_aad(epoch)` — same LP construction the changeset/setting surfaces use, now with
/// the session's `vault_key_epoch` bound in (anti-rollback).
fn seal_session(wrap_key: &[u8; 32], epoch: u32, plaintext: &[u8]) -> Result<Vec<u8>, String> {
    seal(wrap_key, plaintext, &session_aad(epoch))
}

fn seal(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
    let mut nonce = [0u8; 24];
    OsRng.fill_bytes(&mut nonce);
    yapstack_crypto::aead::seal_standard(key, &nonce, plaintext, aad).map_err(|e| e.to_string())
}

/// Seal `plaintext` (`seal_standard`, bound to `aad`) and replace the file with it, as a saved
/// sign-in is written. The apps' only way to write such a file, so none can hold readable data.
pub fn write_sealed(
    path: &Path,
    key: &[u8; 32],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<(), String> {
    write_session_blob(path, &seal(key, plaintext, aad)?)
}

/// Open a sealed session file, binding `expected_epoch` into the AAD. Any failure (wrong key,
/// tamper, truncation, version/domain skew, OR an epoch that does not match the one recorded
/// beside the wrapping key — i.e. a rollback) is a clean `Err` the caller degrades to
/// signed-out — never a panic.
fn open_session(wrap_key: &[u8; 32], expected_epoch: u32, blob: &[u8]) -> Result<Vec<u8>, String> {
    let aad = session_aad(expected_epoch);
    yapstack_crypto::aead::open_standard(wrap_key, blob, &aad).map_err(|e| e.to_string())
}

/// Parse the wrapping-key entry (key + recorded epoch) from its stored JSON form.
fn decode_wrap_entry(s: &str) -> Result<([u8; 32], u32), String> {
    let entry: WrapKeyEntry =
        serde_json::from_str(s).map_err(|_| "corrupt session wrapping-key entry".to_string())?;
    let bytes = B64
        .decode(entry.k.as_bytes())
        .map_err(|_| "corrupt session wrapping key".to_string())?;
    let key: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "session wrapping key wrong length".to_string())?;
    Ok((key, entry.epoch))
}

/// Serialize the wrapping-key entry (key + the epoch of the session sealed under it).
fn encode_wrap_entry(key: &[u8; 32], epoch: u32) -> Result<String, String> {
    encode_wrap_entry_with_next(key, epoch, None)
}

fn encode_wrap_entry_with_next(
    key: &[u8; 32],
    epoch: u32,
    next_epoch: Option<u32>,
) -> Result<String, String> {
    serde_json::to_string(&WrapKeyEntry {
        k: B64.encode(key),
        epoch,
        next_epoch,
    })
    .map_err(|e| e.to_string())
}

/// The epoch of the session in the file, for an entry left by a save that stopped halfway:
/// `next_epoch` if that opens it, else `epoch`. `None` when no save was under way.
fn epoch_after_stop(entry_str: &str, blob: Option<&[u8]>) -> Option<u32> {
    let (key, epoch) = decode_wrap_entry(entry_str).ok()?;
    let next = serde_json::from_str::<WrapKeyEntry>(entry_str)
        .ok()?
        .next_epoch?;
    let replaced = blob.is_some_and(|b| open_session(&key, next, b).is_ok());
    Some(if replaced { next } else { epoch })
}

pub fn new_wrap_key() -> [u8; 32] {
    let mut k = [0u8; 32];
    OsRng.fill_bytes(&mut k);
    k
}

/// Mockable seam over the wrapping key + legacy session blob, so the wrap/unwrap/migrate/
/// degrade logic is exercised in `cargo test` against an in-memory fake rather than the real
/// keychain. The production impl (`KeychainSessionKeyStore`) routes to the app's [`SecretStore`].
pub trait SessionKeyStore {
    fn get_key(&self) -> Result<Option<String>, String>;
    fn set_key(&self, b64: &str) -> Result<(), String>;
    /// Delete the wrapping-key entry. `reason` (R10 fix 5) names WHY — only ever
    /// `user_sign_out` or `overwrite` in production; logged at the backend delete site.
    fn delete_key(&self, reason: &str) -> Result<(), String>;
}

pub struct KeychainSessionKeyStore<S>(pub S);

impl<S: SecretStore> SessionKeyStore for KeychainSessionKeyStore<S> {
    fn get_key(&self) -> Result<Option<String>, String> {
        self.0.get(KEYCHAIN_ACCOUNT_SESSION_KEY)
    }
    fn set_key(&self, b64: &str) -> Result<(), String> {
        self.0.set(KEYCHAIN_ACCOUNT_SESSION_KEY, b64)
    }
    fn delete_key(&self, reason: &str) -> Result<(), String> {
        self.0.delete(KEYCHAIN_ACCOUNT_SESSION_KEY, reason)
    }
}

pub fn read_session_blob(path: &Path) -> Result<Option<Vec<u8>>, String> {
    // R6 item 4(b): make the sealed-session read outcome visible on disk — path + result +
    // ciphertext byte-length only (no plaintext, no key). A Windows boot can no longer be
    // silent about whether the file was even found, and the logged path is the direct check
    // for the write/read path-mismatch hypothesis (4c).
    match std::fs::read(path) {
        Ok(b) => {
            tracing::info!(
                sealed_path = %path.display(),
                bytes = b.len(),
                "sync: sealed session file read (found)"
            );
            Ok(Some(b))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tracing::info!(
                sealed_path = %path.display(),
                "sync: sealed session file read (not found)"
            );
            Ok(None)
        }
        Err(e) => {
            tracing::warn!(
                sealed_path = %path.display(),
                "sync: sealed session file read failed: {e}"
            );
            Err(e.to_string())
        }
    }
}

fn write_session_blob(path: &Path, blob: &[u8]) -> Result<(), String> {
    tracing::info!(
        sealed_path = %path.display(),
        bytes = blob.len(),
        "sync: sealed session file write"
    );
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Write-then-rename so a crash mid-write never leaves a torn FINAL file that would
    // decrypt-fail. R10.1 N1 fix 2: the tmp name is UNIQUE per write (`<final>.tmp.<pid>.<seq>`)
    // rather than a single fixed `enc.tmp`. `session_store_lock` already serializes writers, but
    // a private tmp per write means even a caller that somehow bypassed the lock cannot interleave
    // truncate/write on ONE shared tmp and publish a torn blob → next-boot AEAD failure. A crashed
    // write leaves a harmless stray tmp (never the final file); `cleanup_stale_session_tmp` sweeps
    // it on the next successful write.
    let seq = SESSION_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = session_tmp_path(path, seq);
    std::fs::write(&tmp, blob).map_err(|e| e.to_string())?;
    // Owner-only permissions on unix: the file holds the sealed session ciphertext, and even
    // ciphertext should not be world-readable (defence in depth against local snooping /
    // offline attack surface). Applied to the TEMP file too so there is never a window where
    // the pre-rename file is broader than 0600. Windows inherits the user-scoped AppData ACL,
    // so this is a unix-only no-op elsewhere.
    set_owner_only(&tmp)?;
    // R10 fix 4 — A3.1 journal discipline: fsync the temp file so its BYTES are durable on
    // disk BEFORE the rename publishes it. Without this, a crash/power-loss after the rename
    // could leave a zero-length or torn file that decrypt-fails, degrading a signed-in user to
    // signed-out on the next boot (the exact durability hole behind the session-loss reports).
    fsync_file(&tmp).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    // rename preserves the mode; re-assert on the final path in case it pre-existed with a
    // broader mode (e.g. an older build wrote it before this hardening landed).
    set_owner_only(path)?;
    // fsync the parent directory so the rename itself (the directory entry) is durable — a
    // crash after this point can never lose the newly-published session file.
    if let Some(parent) = path.parent() {
        fsync_dir(parent).map_err(|e| e.to_string())?;
    }
    // R10.1 N1 fix 2: best-effort sweep of stray tmp files (`<final>.tmp.*`) left by a prior
    // crashed write. Runs on a SUCCESSFUL write while holding `session_store_lock`, so no live
    // writer owns a tmp here — any match is pure litter. Errors are ignored; cleanup must never
    // fail an otherwise-durable write.
    cleanup_stale_session_tmp(path);
    Ok(())
}

/// Monotonic per-write counter feeding the unique session tmp name (R10.1 N1). Combined with
/// the process id it makes every in-flight session write own a private tmp file, so two writers
/// can never collide on one tmp even if the serializing lock were bypassed.
static SESSION_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// A UNIQUE tmp path for one session write: the FINAL file name + `.tmp.<pid>.<seq>` (R10.1
/// N1). `with_file_name` preserves the whole `sync-session.enc` name (not just its stem) so the
/// tmp is unambiguously a sibling of — and prefixed by — the final file, which is exactly what
/// `cleanup_stale_session_tmp` matches on.
fn session_tmp_path(final_path: &Path, seq: u64) -> PathBuf {
    let mut name = final_path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| SESSION_ENC_FILENAME.into());
    name.push(format!(".tmp.{}.{}", std::process::id(), seq));
    final_path.with_file_name(name)
}

/// Best-effort removal of leftover session tmp files (`<final>.tmp.*`) from prior crashed
/// writes (R10.1 N1). Called on a SUCCESSFUL write under `session_store_lock`, so no live writer
/// owns a tmp; every match is stale litter (a crash between write and rename). All errors are
/// swallowed — cleanup is hygiene, never a reason to fail a durable write.
fn cleanup_stale_session_tmp(final_path: &Path) {
    let Some(dir) = final_path.parent() else {
        return;
    };
    let Some(final_name) = final_path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let prefix = format!("{final_name}.tmp.");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            if name.starts_with(&prefix) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Serializes ALL wrapped-session store mutations (`store_session_wrapped` +
/// `clear_session_wrapped`) so the drain's token-refresh write can never interleave with a
/// UI-driven sign-in / enable / join write — or a sign-out — on the SAME sealed file +
/// wrapping-key pair (Judge R10 N1). Without it, two writers could publish a torn final file or
/// a file/key pair sealed under mismatched keys → AEAD open fails next boot → the observed
/// signed-out session loss. Poison-tolerant (same idiom as `cred_cache()`): a panic mid-write
/// must not wedge every future session write. This lock guards ONLY the store mutation; the
/// in-memory cache has its own `RwLock`, and the two are always taken in disjoint scopes (no
/// nesting), so there is no lock-ordering hazard.
pub fn session_store_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Restrict a file to `0600` (owner read/write only) on unix. No-op on other platforms —
/// Windows relies on the user-scoped AppData ACL and has no POSIX mode to set.
#[cfg(unix)]
fn set_owner_only(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn set_owner_only(_path: &Path) -> Result<(), String> {
    Ok(())
}

pub fn remove_session_blob(path: &Path, reason: &str) -> Result<(), String> {
    // R10 fix 5: name WHY the sealed file is being removed. For the session the only production
    // caller is sign-out (`user_sign_out`); no read/boot path removes it. The staged pairing
    // record uses this too, with `pairing_record`. No secrets.
    tracing::info!(sealed_path = %path.display(), reason, "sync: sealed session file remove");
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Read the session: keychain key + encrypted file → decrypt → session. Missing file OR
/// missing key OR decrypt failure → signed-out (clean degrade). Inconsistent components (a
/// stray key without a file, or vice versa) are cleaned up best-effort — steady-state
/// hygiene, then treated as signed-out.
pub fn load_session_wrapped(
    ks: &impl SessionKeyStore,
    enc_path: &Path,
) -> Result<Option<Session>, String> {
    match (ks.get_key()?, read_session_blob(enc_path)?) {
        (Some(entry_str), Some(blob)) => {
            let (key, expected_epoch) = match decode_wrap_entry(&entry_str) {
                Ok(v) => v,
                // decode-fail arm: the wrapping-key ENTRY exists but is unparseable (e.g. a
                // stale round-2 bare-base64 value from a pre-`WrapKeyEntry` build). R10 fix 1:
                // do NOT delete on a read/boot path. A transient store returning a stale/garbled
                // value is indistinguishable from a truly corrupt entry here, and deleting would
                // destroy a recoverable component. PRESERVE it and degrade signed-out; the next
                // successful sign-in overwrites the entry (`store_session_wrapped`, the ONLY
                // non-sign-out replacement). No secret is logged.
                Err(_) => {
                    tracing::warn!(
                        "sync boot: session wrapping-key entry present but undecodable (decode-fail) — PRESERVING entry + file (no deletion on a read path), degrading signed-out; a fresh sign-in overwrites it"
                    );
                    return Ok(None);
                }
            };
            let expected_epoch =
                epoch_after_stop(&entry_str, Some(&blob)).unwrap_or(expected_epoch);
            match open_session(&key, expected_epoch, &blob) {
                Ok(json) => match serde_json::from_slice::<Session>(&json) {
                    // Anti-rollback: the sealed session's own epoch MUST equal the epoch
                    // recorded beside the wrapping key. The AAD binding already enforces this
                    // cryptographically (we opened under `expected_epoch`; an older blob sealed
                    // at a lower epoch fails the AEAD tag), so reaching here with a mismatch is
                    // impossible for a file-only attacker — the explicit check is defence in
                    // depth and pins the invariant.
                    Ok(s) if s.epoch == expected_epoch => Ok(Some(s)),
                    // The AEAD opened but the plaintext is not a current-epoch Session (bad
                    // JSON or an epoch skew). Unusable, but we do NOT destroy the file: a fresh
                    // sign-in overwrites it. Log the arm (no secrets).
                    Ok(_) | Err(_) => {
                        tracing::warn!(
                            "sync boot: session opened but plaintext not a current-epoch Session (open-fail) — degrading signed-out, file preserved"
                        );
                        Ok(None)
                    }
                },
                // open-fail arm: AEAD open failed (wrong key / tamper / truncation / epoch
                // rollback). We do NOT delete: a genuinely tampered file is unrecoverable and
                // the next sign-in overwrites it, but a TRANSIENT keychain read returning a
                // stale/other key must never destroy the session file. Log the arm (no secrets).
                Err(_) => {
                    tracing::warn!(
                        "sync boot: session file AEAD open failed (open-fail) — degrading signed-out, file preserved"
                    );
                    Ok(None)
                }
            }
        }
        // file-missing arm: a wrapping key with no file. R10 fix 1: do NOT delete the key. A
        // transiently-missing file (an unsynced/rolled-back write, a path hiccup, AV quarantine)
        // presents identically to a truly orphaned key, and deleting the key would escalate a
        // recoverable transient into permanent session destruction. PRESERVE the key and degrade
        // signed-out; if the file returns next boot the session recovers, and a fresh sign-in
        // overwrites the key harmlessly otherwise. Log exactly what was found/missing.
        (Some(_), None) => {
            tracing::warn!(
                "sync boot: wrapping-key entry present but session file MISSING (file-missing) — PRESERVING key (possible transient/unsynced file), degrading signed-out; no deletion on a read path"
            );
            Ok(None)
        }
        // entry-missing arm: a session file with NO wrapping-key entry. Previously we DELETED
        // the file here — but a transient keychain miss (the exact Windows-persistence failure
        // R5 fixes) presents identically to a truly orphaned file, and deleting destroys the
        // ONLY recoverable artifact. Do NOT delete: leave the file, log, degrade signed-out.
        // If the entry comes back next boot (transient miss resolved), the session recovers; if
        // it was genuinely orphaned, a fresh sign-in overwrites the file harmlessly.
        (None, Some(_)) => {
            tracing::warn!(
                "sync boot: session file present but wrapping-key entry missing (entry-missing) — PRESERVING file (possible transient keychain miss), degrading signed-out"
            );
            Ok(None)
        }
        (None, None) => Ok(None),
    }
}

/// Persist the session under the wrapping scheme: load-or-create the 32-byte wrapping key
/// (generated on first persist), seal the JSON, and write the file.
pub fn store_session_wrapped(
    ks: &impl SessionKeyStore,
    enc_path: &Path,
    s: &Session,
) -> Result<(), String> {
    // R10.1 N1 fix 1: serialize the file+wrapping-key mutation against every other session
    // writer (a racing sign-out, or the drain's token-refresh write) so the sealed file and its
    // key entry are always committed as one consistent pair.
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    store_session_wrapped_locked(ks, enc_path, s)
}

/// The body of [`store_session_wrapped`] WITHOUT taking `session_store_lock`. Split out (item 4)
/// so [`update_session_wrapped`] can perform a read-modify-write of the sealed session while
/// HOLDING the lock across the whole operation — the low-level writer must not re-acquire the
/// (non-reentrant) lock. Callers MUST hold `session_store_lock`.
pub fn store_session_wrapped_locked(
    ks: &impl SessionKeyStore,
    enc_path: &Path,
    s: &Session,
) -> Result<(), String> {
    let json = serde_json::to_string(s).map_err(|e| e.to_string())?;
    // Reuse the existing wrapping key if present and valid; otherwise mint a fresh one. (A
    // corrupt existing entry would strand the new ciphertext, so we replace it.) The RECORDED
    // epoch is always overwritten below with THIS session's epoch.
    let (key, epoch_on_disk) = match ks.get_key()? {
        Some(entry_str) => {
            let after_stop = epoch_after_stop(&entry_str, read_session_blob(enc_path)?.as_deref());
            // R10 fix 5: a fresh sign-in over an existing wrapped session REPLACES both
            // components (the sealed file via atomic rename below, the wrapping-key entry via
            // `set_key`). This is the ONLY non-sign-out path allowed to remove/replace either
            // component; name the reason so a credential-lifecycle audit sees exactly the two
            // production reasons (`user_sign_out` + `overwrite`). No secret is logged.
            tracing::info!(
                reason = DELETE_REASON_OVERWRITE,
                "sync: overwriting existing wrapped session (fresh sign-in)"
            );
            decode_wrap_entry(&entry_str)
                .map(|(k, epoch)| (k, Some(after_stop.unwrap_or(epoch))))
                .unwrap_or_else(|_| (new_wrap_key(), None))
        }
        None => (new_wrap_key(), None),
    };
    // The file opens only with the epoch in the entry, and the two are saved one after the
    // other. So a session of another epoch is announced first (CRYPTO_SPEC §16.9): wherever the
    // app stops, the file on disk opens with one of the two epochs in the entry.
    let blob = seal_session(&key, s.epoch, json.as_bytes())?;
    if let Some(epoch) = epoch_on_disk.filter(|e| *e != s.epoch) {
        ks.set_key(&encode_wrap_entry_with_next(&key, epoch, Some(s.epoch))?)?;
    }
    write_session_blob(enc_path, &blob)?;
    ks.set_key(&encode_wrap_entry(&key, s.epoch)?)?;
    Ok(())
}

/// At start: record which session is in the file, if saving one of another epoch stopped halfway,
/// so that the other epoch opens nothing any more. Callers MUST hold `session_store_lock`.
pub fn settle_session_epoch(ks: &impl SessionKeyStore, enc_path: &Path) -> Result<(), String> {
    let (Some(entry_str), Some(blob)) = (ks.get_key()?, read_session_blob(enc_path)?) else {
        return Ok(());
    };
    let Some(epoch) = epoch_after_stop(&entry_str, Some(&blob)) else {
        return Ok(());
    };
    let (key, _) = decode_wrap_entry(&entry_str)?;
    ks.set_key(&encode_wrap_entry(&key, epoch)?)
}

/// Sign-out cleanup for the wrapped store: delete the file and the wrapping key. Best-effort
/// (a keychain/file hiccup must never block sign-out). `identity-v1` is untouched here — its
/// preservation is handled by the caller (`clear_session`, T019).
pub fn clear_session_wrapped(ks: &impl SessionKeyStore, enc_path: &Path) -> Result<(), String> {
    // R10.1 N1 fix 1: same serialization as `store_session_wrapped` — a sign-out must not
    // interleave with a concurrent token-refresh/sign-in write on the shared file+key pair.
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = remove_session_blob(enc_path, DELETE_REASON_SIGN_OUT);
    let _ = ks.delete_key(DELETE_REASON_SIGN_OUT);
    Ok(())
}

/// Field-merge update of the sealed session (item 4). Re-loads the CURRENT persisted session
/// UNDER `session_store_lock`, applies `f` to merge ONLY the caller-owned fields, and writes it
/// back — all while holding the lock, so a concurrent drain token-refresh (its own
/// load→rotate→store) cannot interleave a lost update. A command that captured the session at
/// entry, went to the network, then wrote the WHOLE stale record back would clobber the
/// drain's rotated `bearer`/`refresh_token`; merging under the lock re-reads them first.
/// Returns the merged session. Errors if no session is signed in.
pub fn update_session_wrapped<F: FnOnce(&mut Session)>(
    ks: &impl SessionKeyStore,
    enc_path: &Path,
    f: F,
) -> Result<Session, String> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut s = load_session_wrapped(ks, enc_path)?.ok_or_else(|| "not signed in".to_string())?;
    f(&mut s);
    store_session_wrapped_locked(ks, enc_path, &s)?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_sealed_file_holds_nothing_readable_and_opens_only_with_its_key_and_aad() {
        use super::*;
        use crate::test_support::temp_enc_path;

        let path = temp_enc_path();
        let secret = b"a refresh token";
        write_sealed(&path, &[1; 32], secret, b"aad").unwrap();
        let blob = read_session_blob(&path).unwrap().unwrap();
        assert!(!blob.windows(secret.len()).any(|w| w == secret));
        let open = yapstack_crypto::aead::open_standard;
        assert_eq!(open(&[1; 32], &blob, b"aad").unwrap(), secret);
        assert!(open(&[2; 32], &blob, b"aad").is_err());
        assert!(open(&[1; 32], &blob, b"other").is_err());
        std::fs::remove_file(&path).unwrap();
    }

    /// `fixtures/saved-sign-in` was written by the code of those versions, run from their own
    /// commits, for the sign-in in `test_support`.
    #[test]
    fn a_sign_in_saved_by_an_earlier_version_opens_unchanged() {
        use crate::identity::load_identity_from_store;
        use crate::secrets::*;
        use crate::test_support::{sample_session, temp_enc_path, MemoryStore};

        for version in ["alpha.14", "alpha.15", "main-63ab7dfe"] {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures/saved-sign-in")
                .join(version);
            let ks = super::KeychainSessionKeyStore(MemoryStore::default());
            for name in [KEYCHAIN_ACCOUNT_SESSION_KEY, KEYCHAIN_ACCOUNT_IDENTITY] {
                let value = std::fs::read_to_string(dir.join(name)).unwrap();
                ks.0.set(name, &value).unwrap();
            }
            let path = temp_enc_path();
            std::fs::copy(dir.join(super::SESSION_ENC_FILENAME), &path).unwrap();

            let session = super::load_session_wrapped(&ks, &path).unwrap();
            let json = |s| serde_json::to_string(s).unwrap();
            assert_eq!(
                json(&session.unwrap()),
                json(&sample_session()),
                "{version}"
            );
            let identity = load_identity_from_store(&ks.0).unwrap().unwrap();
            assert_eq!(identity.client_id, sample_session().client_id);
            assert_eq!(identity.seed().unwrap(), [7; 32]);
            let _ = std::fs::remove_file(&path);
        }
    }

    mod session_store {
        use super::super::*;
        use crate::identity::DeviceIdentity;
        use crate::test_support::{sample_session, temp_enc_path};
        use std::cell::RefCell;
        use uuid::Uuid;

        /// In-memory stand-in for the keychain (release) / dev file (debug): holds the tiny
        /// wrapping key.
        #[derive(Default)]
        struct FakeKeyStore {
            key: RefCell<Option<String>>,
        }

        impl SessionKeyStore for FakeKeyStore {
            fn get_key(&self) -> Result<Option<String>, String> {
                Ok(self.key.borrow().clone())
            }
            fn set_key(&self, b64: &str) -> Result<(), String> {
                *self.key.borrow_mut() = Some(b64.to_string());
                Ok(())
            }
            fn delete_key(&self, _reason: &str) -> Result<(), String> {
                *self.key.borrow_mut() = None;
                Ok(())
            }
        }

        /// Thread-safe stand-in for the wrapping-key store, for the concurrency test (the
        /// `RefCell`-backed `FakeKeyStore` is `!Sync` and cannot cross threads).
        #[derive(Default)]
        struct SyncFakeKeyStore {
            key: std::sync::Mutex<Option<String>>,
        }

        impl SessionKeyStore for SyncFakeKeyStore {
            fn get_key(&self) -> Result<Option<String>, String> {
                Ok(self.key.lock().unwrap_or_else(|e| e.into_inner()).clone())
            }
            fn set_key(&self, b64: &str) -> Result<(), String> {
                *self.key.lock().unwrap_or_else(|e| e.into_inner()) = Some(b64.to_string());
                Ok(())
            }
            fn delete_key(&self, _reason: &str) -> Result<(), String> {
                *self.key.lock().unwrap_or_else(|e| e.into_inner()) = None;
                Ok(())
            }
        }

        /// True if any tmp sibling of `final_path` (`<final>.tmp.*`, the R10.1 unique-tmp scheme)
        /// currently exists — a torn/leftover write. Used by the durability + cleanup tests.
        fn any_session_tmp_present(final_path: &Path) -> bool {
            let Some(dir) = final_path.parent() else {
                return false;
            };
            let Some(name) = final_path.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            let prefix = format!("{name}.tmp.");
            let Ok(entries) = std::fs::read_dir(dir) else {
                return false;
            };
            entries.flatten().any(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with(&prefix))
            })
        }

        fn json_of(s: &Session) -> String {
            serde_json::to_string(s).unwrap()
        }

        #[test]
        fn wrap_unwrap_roundtrip_through_file() {
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            let s = sample_session();
            store_session_wrapped(&ks, &path, &s).unwrap();

            // The on-disk bytes are ciphertext (version byte + nonce + AEAD ct), not plaintext.
            let raw = std::fs::read(&path).unwrap();
            assert_eq!(raw[0], yapstack_crypto::VERSION, "version byte first");
            assert!(!raw.windows(5).any(|w| w == b"owner"), "no plaintext email");
            assert!(!raw.windows(4).any(|w| w == b"relay"), "no plaintext URL");

            let loaded = load_session_wrapped(&ks, &path).unwrap().unwrap();
            assert_eq!(json_of(&loaded), json_of(&s));
            let _ = std::fs::remove_file(&path);
        }

        #[test]
        fn tampered_file_degrades_to_signed_out() {
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            store_session_wrapped(&ks, &path, &sample_session()).unwrap();

            // Flip one ciphertext byte (past the version byte) → AEAD open must fail cleanly.
            let mut raw = std::fs::read(&path).unwrap();
            let last = raw.len() - 1;
            raw[last] ^= 0x01;
            std::fs::write(&path, &raw).unwrap();

            assert!(
                load_session_wrapped(&ks, &path).unwrap().is_none(),
                "a tampered session file must degrade to signed-out, never a session"
            );
            let _ = std::fs::remove_file(&path);
        }

        #[test]
        fn missing_file_degrades_and_preserves_stray_key() {
            // R10 fix 1: a wrapping key with NO session file degrades signed-out but PRESERVES
            // the key. A transiently-missing file (unsynced/rolled-back write, path hiccup, AV
            // quarantine) is indistinguishable from a truly orphaned key here, and deleting the
            // key would escalate a recoverable transient into permanent session destruction.
            // Only sign-out / overwrite may delete — never a read/boot path.
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            store_session_wrapped(&ks, &path, &sample_session()).unwrap();
            std::fs::remove_file(&path).unwrap();

            assert!(load_session_wrapped(&ks, &path).unwrap().is_none());
            // The wrapping key is PRESERVED (previously this arm deleted it).
            assert!(
                ks.get_key().unwrap().is_some(),
                "the wrapping key must be preserved across a transiently-missing file"
            );
        }

        #[test]
        fn missing_key_degrades_but_preserves_the_file() {
            // R5: a session file with NO wrapping-key entry degrades signed-out — but the file
            // is PRESERVED, not deleted. A transient keychain miss (the Windows-persistence
            // failure R5 fixes) is indistinguishable from a truly orphaned file at this point,
            // and deleting would destroy the only recoverable artifact. If the key returns next
            // boot, the session recovers.
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            store_session_wrapped(&ks, &path, &sample_session()).unwrap();
            // Snapshot the entry so we can restore it (modelling a keychain miss that resolves).
            let saved_key = ks.get_key().unwrap().unwrap();
            ks.delete_key("test_reset").unwrap();

            assert!(load_session_wrapped(&ks, &path).unwrap().is_none());
            // The file must SURVIVE the key-miss degrade.
            assert!(
                read_session_blob(&path).unwrap().is_some(),
                "the session file must be preserved across a wrapping-key miss"
            );
            // And when the wrapping key comes back, the same file opens the session again.
            ks.set_key(&saved_key).unwrap();
            assert!(
                load_session_wrapped(&ks, &path).unwrap().is_some(),
                "the session recovers once the wrapping-key entry returns"
            );
            let _ = std::fs::remove_file(&path);
        }

        #[test]
        fn undecodable_wrap_entry_degrades_and_preserves() {
            // R10 fix 1 (reverses the old R5 cleanup): a wrapping-key ENTRY that no longer
            // parses degrades signed-out but is PRESERVED — no deletion on a read/boot path. A
            // transient store returning a stale/garbled value is indistinguishable from a truly
            // corrupt entry here, and deleting would destroy a recoverable component. A fresh
            // sign-in overwrites it (the ONLY non-sign-out replacement), un-wedging the store
            // without ever deleting on a read.
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            store_session_wrapped(&ks, &path, &sample_session()).unwrap();
            // Overwrite the entry with a bare base64 string (not the `WrapKeyEntry` JSON).
            ks.set_key(&B64.encode([4u8; 32])).unwrap();
            assert!(
                decode_wrap_entry(&ks.get_key().unwrap().unwrap()).is_err(),
                "precondition: the entry is genuinely undecodable"
            );

            assert!(load_session_wrapped(&ks, &path).unwrap().is_none());
            assert!(
                ks.get_key().unwrap().is_some(),
                "the undecodable wrapping-key entry must be PRESERVED (no delete on a read path)"
            );
            // A fresh sign-in overwrites the stale entry and the session opens again.
            store_session_wrapped(&ks, &path, &sample_session()).unwrap();
            assert!(
                load_session_wrapped(&ks, &path).unwrap().is_some(),
                "a fresh sign-in overwrites the stale entry and recovers the session"
            );
            let _ = std::fs::remove_file(&path);
        }

        #[test]
        fn keychain_payload_stays_tiny_and_identity_has_headroom() {
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            store_session_wrapped(&ks, &path, &sample_session()).unwrap();

            // What the keychain now holds for the session is ONLY the base64 wrapping key.
            let key_val = ks.get_key().unwrap().expect("wrapping key persisted");
            assert!(
                key_val.chars().count() < 200,
                "keychain session payload must be < 200 chars (was {})",
                key_val.chars().count()
            );

            // `identity-v1` is unchanged and must keep comfortable headroom under the Windows
            // 2560-UTF-16 credential cap.
            let identity = DeviceIdentity {
                client_id: Uuid::from_u128(1234),
                device_sk_b64: B64.encode([7u8; 32]),
            };
            let id_len = serde_json::to_string(&identity).unwrap().chars().count();
            assert!(
                id_len < 2560,
                "identity-v1 must stay under the Windows cap (was {id_len})"
            );
            let _ = std::fs::remove_file(&path);
        }

        #[cfg(unix)]
        #[test]
        fn sealed_file_is_owner_only_0600() {
            use std::os::unix::fs::PermissionsExt;
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            store_session_wrapped(&ks, &path, &sample_session()).unwrap();
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode, 0o600,
                "sealed session file must be owner read/write only"
            );
            let _ = std::fs::remove_file(&path);
        }

        #[test]
        fn two_seals_use_distinct_nonces_and_ciphertexts() {
            // T029 Judge (nonce uniqueness): every seal draws a fresh 192-bit nonce, so two
            // seals of the SAME session under the SAME key/epoch differ in the nonce region
            // AND the ciphertext — never a nonce reuse (which XChaCha20-Poly1305 forbids).
            let key = [5u8; 32];
            let pt = json_of(&sample_session());
            let a = seal_session(&key, 3, pt.as_bytes()).unwrap();
            let b = seal_session(&key, 3, pt.as_bytes()).unwrap();
            // Envelope: version(1) || nonce(24) || ct||tag. Nonce is bytes [1..25).
            assert_ne!(a[1..25], b[1..25], "nonces must differ across seals");
            assert_ne!(a, b, "ciphertexts must differ across seals");
            // Both still open back to the same plaintext under the same key+epoch.
            assert_eq!(open_session(&key, 3, &a).unwrap(), pt.as_bytes());
            assert_eq!(open_session(&key, 3, &b).unwrap(), pt.as_bytes());
        }

        #[test]
        fn rollback_to_older_epoch_is_rejected() {
            // Anti-rollback (T029 Judge): the current session is sealed at epoch 3 and the
            // keychain records epoch 3. An attacker with FILE access (but not keychain access)
            // re-seals an OLDER session (epoch 2) under the SAME wrapping key and overwrites the
            // file, leaving the keychain entry untouched (still epoch 3). Loading must REJECT:
            // the old blob's AAD binds epoch 2, but we open under the recorded epoch 3 → AEAD
            // failure → signed-out. Guarantee: a file-only attacker cannot roll back to an
            // older sealed session under the same wrapping key.
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            let mut current = sample_session();
            current.epoch = 3;
            store_session_wrapped(&ks, &path, &current).unwrap();

            // Recover the wrapping key the store minted (attacker has the FILE + can read the
            // wrapping key only in this test harness; the real threat model is file-only, and
            // even WITH the key the epoch binding blocks the rollback).
            let (key, recorded_epoch) = decode_wrap_entry(&ks.get_key().unwrap().unwrap()).unwrap();
            assert_eq!(recorded_epoch, 3);

            // Forge an older (epoch 2) session sealed under the same key, overwrite the file.
            let mut older = sample_session();
            older.epoch = 2;
            let forged = seal_session(&key, 2, json_of(&older).as_bytes()).unwrap();
            write_session_blob(&path, &forged).unwrap();

            // Keychain still says epoch 3 → open under epoch 3 → the epoch-2 blob is rejected.
            assert!(
                load_session_wrapped(&ks, &path).unwrap().is_none(),
                "an older-epoch sealed session must not open under the recorded epoch"
            );
            let _ = std::fs::remove_file(&path);
        }

        /// Keeps what is on disk and in the keychain before and after each keychain write.
        struct StopEverywhere {
            inner: FakeKeyStore,
            path: PathBuf,
            seen: RefCell<Vec<(String, Vec<u8>)>>,
        }

        impl StopEverywhere {
            fn note(&self) {
                let entry = self.inner.get_key().unwrap();
                if let (Some(entry), Ok(file)) = (entry, std::fs::read(&self.path)) {
                    self.seen.borrow_mut().push((entry, file));
                }
            }
        }

        impl SessionKeyStore for StopEverywhere {
            fn get_key(&self) -> Result<Option<String>, String> {
                self.inner.get_key()
            }
            fn set_key(&self, b64: &str) -> Result<(), String> {
                self.note();
                self.inner.set_key(b64)?;
                self.note();
                Ok(())
            }
            fn delete_key(&self, reason: &str) -> Result<(), String> {
                self.inner.delete_key(reason)
            }
        }

        /// A session of another epoch replaces the one on disk, and the app stops at any point:
        /// the next start opens one of the two, records which, and saves over it again.
        #[test]
        fn a_stop_while_the_epoch_changes_never_loses_the_session() {
            for (from, to) in [(3, 4), (4, 3), (0, 1)] {
                let path = temp_enc_path();
                let ks = StopEverywhere {
                    inner: FakeKeyStore::default(),
                    path: path.clone(),
                    seen: RefCell::default(),
                };
                let (mut before, mut after) = (sample_session(), sample_session());
                before.epoch = from;
                after.epoch = to;
                store_session_wrapped(&ks, &path, &before).unwrap();
                ks.seen.borrow_mut().clear();
                store_session_wrapped(&ks, &path, &after).unwrap();
                let seen = ks.seen.borrow().clone();
                let mut opened = Vec::new();
                for (entry, file) in &seen {
                    for settle in [true, false] {
                        let ks = FakeKeyStore::default();
                        ks.set_key(entry).unwrap();
                        write_session_blob(&path, file).unwrap();
                        let s = load_session_wrapped(&ks, &path)
                            .unwrap()
                            .expect("still signed in");
                        if settle {
                            opened.push(s.epoch);
                            settle_session_epoch(&ks, &path).unwrap();
                            let now = ks.get_key().unwrap().unwrap();
                            assert!(!now.contains("next_epoch"), "recorded");
                            let s = load_session_wrapped(&ks, &path).unwrap().unwrap();
                            assert_eq!(decode_wrap_entry(&now).unwrap().1, s.epoch);
                        }
                        // The next save, of this epoch or a third one, can be stopped too.
                        for epoch in [from, to, 9] {
                            let again = StopEverywhere {
                                inner: FakeKeyStore::default(),
                                path: path.clone(),
                                seen: RefCell::default(),
                            };
                            again
                                .inner
                                .set_key(&ks.get_key().unwrap().unwrap())
                                .unwrap();
                            write_session_blob(&path, file).unwrap();
                            let mut next = sample_session();
                            next.epoch = epoch;
                            store_session_wrapped(&again, &path, &next).unwrap();
                            let s = load_session_wrapped(&again, &path).unwrap().unwrap();
                            assert_eq!(s.epoch, epoch);
                            for (entry, file) in again.seen.borrow().iter() {
                                let ks = FakeKeyStore::default();
                                ks.set_key(entry).unwrap();
                                write_session_blob(&path, file).unwrap();
                                assert!(load_session_wrapped(&ks, &path).unwrap().is_some());
                            }
                        }
                    }
                }
                opened.dedup();
                assert_eq!(opened, [from, to], "stopped before and after the file");
                let _ = std::fs::remove_file(&path);
            }
        }

        /// Alpha.14 and alpha.15 read `k` and `epoch` only. While the epoch stays what it is,
        /// the entry is byte for byte the one they write, and is never anything else on the way.
        #[test]
        fn an_unchanged_epoch_writes_the_entry_earlier_versions_write() {
            let path = temp_enc_path();
            let ks = StopEverywhere {
                inner: FakeKeyStore::default(),
                path: path.clone(),
                seen: RefCell::default(),
            };
            let mut s = sample_session();
            s.epoch = 0;
            store_session_wrapped(&ks, &path, &s).unwrap();
            store_session_wrapped(&ks, &path, &s).unwrap();
            let (key, _) = decode_wrap_entry(&ks.get_key().unwrap().unwrap()).unwrap();
            let earlier = format!("{{\"k\":\"{}\",\"epoch\":0}}", B64.encode(key));
            assert!(ks.seen.borrow().iter().all(|(entry, _)| *entry == earlier));
            let _ = std::fs::remove_file(&path);
        }

        #[test]
        fn old_domain_aad_blob_fails_to_open_cleanly() {
            // A file sealed by an OLDER build (domain `v1`, no epoch field in the AAD) must not
            // open under the current `v2` epoch-bound AAD — it degrades to signed-out, never a
            // panic. No migration is owed (zero production installs; dev uses the debug store).
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            let s = sample_session();
            let key = new_wrap_key();
            // Reproduce the OLD v1 construction: AAD = LP(version, "yapstack.session.store.v1").
            let mut nonce = [0u8; 24];
            OsRng.fill_bytes(&mut nonce);
            let old_aad = yapstack_crypto::aead::lp(&[
                &[yapstack_crypto::VERSION],
                b"yapstack.session.store.v1",
            ]);
            let old_blob = yapstack_crypto::aead::seal_standard(
                &key,
                &nonce,
                json_of(&s).as_bytes(),
                &old_aad,
            )
            .unwrap();
            write_session_blob(&path, &old_blob).unwrap();
            ks.set_key(&encode_wrap_entry(&key, s.epoch).unwrap())
                .unwrap();

            assert!(
                load_session_wrapped(&ks, &path).unwrap().is_none(),
                "a v1-AAD blob must fail cleanly under the v2 epoch-bound AAD"
            );
            let _ = std::fs::remove_file(&path);
        }

        #[test]
        fn session_write_is_durable_tmp_gone_final_present_roundtrips() {
            // R10 fix 4: the write is tmp → fsync file → rename → fsync parent dir (fsync by
            // construction via the shared helpers). Behaviourally: the temp file is gone (renamed
            // away, never left torn), the final file is present, and the content round-trips.
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            let s = sample_session();
            store_session_wrapped(&ks, &path, &s).unwrap();

            // R10.1 N1: the tmp name is now unique (`<final>.tmp.<pid>.<seq>`), so assert NO tmp
            // sibling of the final file survives the write (renamed away + swept), rather than
            // checking one fixed legacy name.
            assert!(
                !any_session_tmp_present(&path),
                "no atomic-write temp file may survive the write (renamed away, never left torn)"
            );
            assert!(
                path.exists(),
                "the final sealed file must be present after the write"
            );
            let loaded = load_session_wrapped(&ks, &path).unwrap().unwrap();
            assert_eq!(json_of(&loaded), json_of(&s), "content must round-trip");
            let _ = std::fs::remove_file(&path);
        }

        #[test]
        fn sign_out_removes_both_components_and_reason_inventory_is_exact() {
            // R10 fix 5: sign-out (`clear_session_wrapped`) removes BOTH the sealed file and the
            // wrapping-key entry, carrying the `user_sign_out` reason. After fix 1 the ONLY two
            // production deletion/replacement reasons are sign-out and overwrite — assert that
            // exact inventory here.
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            store_session_wrapped(&ks, &path, &sample_session()).unwrap();
            assert!(ks.get_key().unwrap().is_some());
            assert!(path.exists());

            clear_session_wrapped(&ks, &path).unwrap();
            assert!(
                ks.get_key().unwrap().is_none(),
                "sign-out must clear the wrapping-key entry"
            );
            assert!(
                !path.exists(),
                "sign-out must remove the sealed session file"
            );

            // The exhaustive production reason inventory.
            assert_eq!(DELETE_REASON_SIGN_OUT, "user_sign_out");
            assert_eq!(DELETE_REASON_OVERWRITE, "overwrite");
        }

        #[test]
        fn concurrent_session_writes_never_tear_the_final_file() {
            // R10.1 N1: two threads write DIFFERENT sessions to the SAME file+key pair in a
            // tight loop. `session_store_lock` (inside `store_session_wrapped`) serializes them,
            // and each write owns a unique tmp — so no write ever errors on a tmp collision and
            // the final file is ALWAYS one of the two sessions, INTACT (round-trips), never torn.
            let ks = std::sync::Arc::new(SyncFakeKeyStore::default());
            let path = temp_enc_path();

            let mut s_a = sample_session();
            s_a.email = "aaa@example.com".into();
            s_a.tenant_id = Uuid::from_u128(0xA);
            let mut s_b = sample_session();
            s_b.email = "bbb@example.com".into();
            s_b.tenant_id = Uuid::from_u128(0xB);
            // Same epoch so either session opens under the shared wrapping-key entry's epoch.
            assert_eq!(s_a.epoch, s_b.epoch);

            const N: usize = 60;
            let handles: Vec<_> = [s_a.clone(), s_b.clone()]
                .into_iter()
                .map(|s| {
                    let ks = ks.clone();
                    let path = path.clone();
                    std::thread::spawn(move || {
                        for _ in 0..N {
                            // Must NEVER Err (no tmp collisions, no torn intermediate).
                            store_session_wrapped(&*ks, &path, &s).unwrap();
                        }
                    })
                })
                .collect();
            for h in handles {
                h.join().unwrap();
            }

            // The published file must open cleanly and equal exactly ONE of the two sessions.
            let loaded = load_session_wrapped(&*ks, &path)
                .unwrap()
                .expect("a fully-written session must be present, never torn");
            assert!(
                json_of(&loaded) == json_of(&s_a) || json_of(&loaded) == json_of(&s_b),
                "the surviving session must be one of the two writers' sessions, intact"
            );
            // No tmp litter after the storm.
            assert!(
                !any_session_tmp_present(&path),
                "no tmp sibling may survive concurrent writes"
            );
            let _ = std::fs::remove_file(&path);
        }

        #[test]
        fn session_tmp_path_is_unique_per_write_and_prefixed_by_final() {
            // R10.1 N1 fix 2: each write gets a private tmp `<final>.tmp.<pid>.<seq>` — distinct
            // per seq and unambiguously a sibling of (prefixed by) the final file name.
            let final_path = std::env::temp_dir().join(SESSION_ENC_FILENAME);
            let t0 = session_tmp_path(&final_path, 0);
            let t1 = session_tmp_path(&final_path, 1);
            assert_ne!(t0, t1, "different seqs → different tmp files");
            let prefix = format!("{SESSION_ENC_FILENAME}.tmp.");
            for t in [&t0, &t1] {
                let name = t.file_name().unwrap().to_str().unwrap();
                assert!(
                    name.starts_with(&prefix),
                    "tmp name {name} must be prefixed by the final file name"
                );
                assert_eq!(t.parent(), final_path.parent(), "tmp is a sibling of final");
            }
        }

        #[test]
        fn stale_session_tmp_is_swept_on_successful_write() {
            // R10.1 N1 fix 2: a stray tmp from a prior crashed write is harmless litter and is
            // cleaned by the next successful write of the SAME final file.
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            // Plant a stale tmp as if a previous write had crashed after write() before rename().
            let stale = session_tmp_path(&path, 999);
            std::fs::write(&stale, b"garbage-from-a-crashed-write").unwrap();
            assert!(stale.exists());

            store_session_wrapped(&ks, &path, &sample_session()).unwrap();

            assert!(
                !stale.exists(),
                "a stale tmp must be swept on the next successful write"
            );
            assert!(
                !any_session_tmp_present(&path),
                "no tmp sibling may remain after a successful write"
            );
            assert!(path.exists(), "the final sealed file is present");
            let _ = std::fs::remove_file(&path);
        }

        /// Item 4 (fix): the GREEN counterpart to `command_writeback_...` above — the same
        /// concurrent interleaving driven through the ACTUAL fix, `update_session_wrapped`.
        /// A command that owns only {roster_counter, roster_fingerprint} merges under the
        /// store lock: it re-reads the session (observing the drain's rotated tokens) and
        /// writes only its own fields, so the rotated {bearer, refresh_token} survive.
        #[test]
        fn update_session_wrapped_merges_owned_fields_over_rotated_tokens() {
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();

            let mut base = sample_session();
            base.bearer = "access0".into();
            base.refresh_token = Some("refresh0".into());
            base.roster_counter = 5;
            store_session_wrapped(&ks, &path, &base).unwrap();

            // The drain rotates tokens concurrently (load → rotate → store).
            {
                let mut drain = load_session_wrapped(&ks, &path).unwrap().unwrap();
                drain.bearer = "access1".into();
                drain.refresh_token = Some("refresh1".into());
                store_session_wrapped(&ks, &path, &drain).unwrap();
            }

            // The command merges ONLY its roster fields — re-reading first, so it cannot
            // clobber the rotated tokens.
            let merged = update_session_wrapped(&ks, &path, |s| {
                s.roster_counter = 6;
                s.roster_fingerprint = Some("NEWFINGERPRINT00".into());
            })
            .unwrap();
            assert_eq!(merged.roster_counter, 6, "command advanced its own field");
            assert_eq!(
                merged.refresh_token.as_deref(),
                Some("refresh1"),
                "merge preserved the drain's rotated refresh token"
            );
            assert_eq!(
                merged.bearer, "access1",
                "merge preserved the rotated access token"
            );

            let final_session = load_session_wrapped(&ks, &path).unwrap().unwrap();
            assert_eq!(final_session.roster_counter, 6);
            assert_eq!(final_session.refresh_token.as_deref(), Some("refresh1"));
            assert_eq!(final_session.bearer, "access1");
            let _ = std::fs::remove_file(&path);
        }
    }
}
