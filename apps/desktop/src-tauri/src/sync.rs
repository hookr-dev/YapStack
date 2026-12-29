// SPDX-License-Identifier: AGPL-3.0-only
//! Desktop integration of the `yapstack-sync` runtime (SYNC_SPEC §3, §5–§7).
//!
//! This whole module is behind the off-by-default `sync` cargo feature. That is
//! the deliberate **isolation** of two hazards the vendored cr-sqlite CRR engine
//! carries. (1) the build needs the
//! pinned `nightly-2023-10-05` for the vendored bundle; (2) the bundle ships
//! `panic = "abort"` / a shadow `eh_personality`, so any binary that links it
//! aborts (not unwinds) on a Rust panic. Keeping it feature-gated means the
//! normal desktop debug build never links the CRR engine and is unaffected by
//! either hazard; the panic=abort shadow is only ever present in the
//! (release-profile, already-panic=abort) sync build.
//!
//! Responsibilities here: (A) start the `yapstack-sync` drain on a dedicated
//! single-thread runtime (`drain_once` holds `&Connection` across awaits →
//! `!Send`) and schedule `cascade_gc` + `enforce_uniqueness` after merges;
//! (A3 cutover) `perform_cutover` turns the LIVE `yapstack.db` INTO the CRR
//! database (the copy architecture is gone) so the drain captures every UI write —
//! run at Enable and, once, on drain start for a device enabled under the old copy
//! architecture; plus the OS-keychain vault key at rest (CRYPTO_SPEC §10).
//!
//! Command surface (all registered live in `lib.rs`, `lib/sync.ts` is the TS
//! contract): the relay probe (`sync_probe`), the status poll (`sync_status`),
//! the auth ceremony round-trips (`sync_signup` / `sync_login_begin` /
//! `sync_login_finish` / `sync_recover` / `sync_approve_device` / `sync_sign_out`),
//! and enable (`sync_enable`, THE single enable path — cutover the live DB to CRR
//! then start the drain). `start_drain_if_enabled` is the deliverable-A boot wiring
//! invoked from the `setup` hook (and runs the one-time cutover for an already-
//! enabled device on a non-CRR live DB).
//!
//! Session store layout (three logical entries under one keychain service): the
//! persistent device identity (`identity-v1`, survives sign-out) holds the §7.1
//! `client_id` + Ed25519 seed; the session (tokens + vault key + roster metadata)
//! is sealed under a random 32-byte wrapping key kept in `session-key-v1` and
//! written to the `sync-session.enc` file (Windows credential-blob overflow fix,
//! T029). In debug the whole store is a plaintext dev file (T020: dev-rebuild
//! keychain re-prompt spam) keyed by `session-v1`.
//!
//! The module keeps `#![allow(dead_code)]` because the sealed-session store above
//! is split by `#[cfg(not(debug_assertions))]`: the ~25 items that carry it
//! (`SessionKeyStore`, `seal_session`/`open_session`, the wrap-entry codec, the
//! tmp-file and lock plumbing) are load-bearing in a release build and unreferenced
//! in a debug one, and the plaintext dev-file half is unreferenced in release. A
//! per-item allow on both halves would be the same suppression written 25 times.
#![allow(dead_code)]

#[cfg(feature = "sync-e2e")]
pub mod e2e;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Once, OnceLock, RwLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use ed25519_dalek::SigningKey;
use rand::rngs::OsRng;
use rand::RngCore;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, State};
use uuid::Uuid;

use yapstack_common::auth::{
    ChangePasswordRequest, DeviceInfo, DevicesResponse, LoginBeginRequest, LoginBeginResponse,
    LoginFinishRequest, LoginFinishResponse, RecoverRequest, RecoverResponse, RefreshRequest,
    RosterEnvelope, RosterFetchResponse, RosterUploadRequest, RosterUploadResponse, SignupRequest,
    TokenResponse,
};
use yapstack_crypto::roster::{self, RosterDeviceEntry, SignedRoster};
use yapstack_sync::conversion::{
    all_user_table_row_counts, convert_library, copy_library, heal_crr_trigger_arity,
    live_is_crr_prepared, remove_db_files, remove_sidecars, row_hashes, RowHashes,
};
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::transport::SyncTransport;
use yapstack_sync::{
    cascade, outbox, schema, state, transport::HttpTransport, uniqueness, CrsqlDb,
    CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION,
};

const KEYCHAIN_SERVICE: &str = "dev.yapstack.app.sync";
/// Session account name for the DEBUG plaintext dev-file store ONLY. In debug the whole
/// session JSON lives under this key in `sync-dev-creds.json` (T020: a dev rebuild changes
/// the code signature, so the macOS keychain re-prompts on every read — the dev store makes
/// zero keychain calls). In RELEASE the session is NOT stored here at all: it lives in the
/// key-wrapped `sync-session.enc` file with its wrapping key in `KEYCHAIN_ACCOUNT_SESSION_KEY`
/// (T029, Windows credential-blob overflow fix).
const KEYCHAIN_ACCOUNT: &str = "session-v1";
/// Session wrapping-key account (T029). Holds ONLY a base64-encoded random 32-byte
/// XChaCha20-Poly1305 key (~44 chars — far under every platform's credential limit). The
/// session JSON itself is encrypted under this key and written to `session_enc_path()`; the
/// keychain never again stores the oversized session BLOB. Same service as the session/identity
/// entries; distinct account so sign-out clears the key + file without touching `identity-v1`.
const KEYCHAIN_ACCOUNT_SESSION_KEY: &str = "session-key-v1";
/// A DISTINCT keychain account (same service) holding ONLY this install's persistent
/// device identity (§7.1): `client_id` + the Ed25519 signing seed. Deliberately separate
/// from the session entry so sign-out — which deletes the session entry — never destroys
/// the identity. If the two shared one entry, sign-out→sign-in on the SAME machine would
/// lose the id, mint a fresh one, and re-enrol as a phantom PENDING device (§7.5). This
/// entry survives sign-out; only the session entry is cleared.
const KEYCHAIN_ACCOUNT_IDENTITY: &str = "identity-v1";
/// Account-name PREFIX (same service) for the per-account anchor entries (item 1). The full
/// account name appends a SHA-256 of (server_url, email) — see [`anchor_account_name`]. These
/// entries SURVIVE sign-out (only `sync_forget_account` clears them) and hold the tenant
/// binding + §3.2-C3 / §7.4 anti-substitution baselines.
const KEYCHAIN_ACCOUNT_ANCHOR_PREFIX: &str = "account-anchor-v1:";
const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;
/// AAD domain for the password-wrapped vault key (CRYPTO_SPEC §4.2).
const WRAP_VAULT_PW_DOMAIN: &[u8] = b"yapstack.wrap.vault.pw.v1";
/// AAD domain for the recovery-wrapped vault key (CRYPTO_SPEC §4.2/§6.2).
const WRAP_VAULT_REC_DOMAIN: &[u8] = b"yapstack.wrap.vault.rec.v1";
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
/// How often the drain cycles when idle. This is the FALLBACK floor: it always runs
/// (SSE wakeups + local-write kicks only ADD earlier cycles, never replace it), so a
/// dead SSE stream or a missed kick degrades to at-worst this latency — never to no sync.
const DRAIN_INTERVAL: Duration = Duration::from_secs(5);
/// How long the drain's idle wait (at most [`DRAIN_INTERVAL`]) has to last by the wall clock
/// before we take it that the computer slept through it. Measured by the wall clock because
/// the monotonic clock stops during sleep on macOS but not on Windows; a sleeping computer
/// moves the wall clock on both.
const RESUME_GAP: Duration = Duration::from_secs(30);

/// Trailing debounce for the local-write kick (deliverable 2). On each committed local
/// write (`db_service::db_execute`) the kick deadline is pushed to `now + KICK_DEBOUNCE`;
/// the debouncer fires ONE drain wake only once writes stay quiet for this long. Chosen at
/// 400 ms: long enough to batch a multi-statement UI save (a note + its rows committed in
/// quick succession) into a single push-capturing cycle, short enough that a deliberate
/// one-off edit syncs sub-second.
///
/// RECORDING-WORKLOAD REASONING (why this needs no explicit "is recording" gate): a live
/// recording streams segment writes CONTINUOUSLY, faster than 400 ms apart, so the trailing
/// deadline is perpetually pushed forward and the kick NEVER settles — the session rides the
/// existing `DRAIN_INTERVAL` instead of spawning a cycle per segment. That is exactly the
/// "suppress kicks while a live recording is active in favour of the interval" behaviour,
/// achieved structurally (continuous writes = no settle) rather than by reaching into the
/// async recording state from this sync writer. When writes finally quiesce (recording
/// stops / editing pauses) the kick fires once for a prompt final sync. Worst-case latency
/// under a sustained write stream is therefore `DRAIN_INTERVAL` — never worse than today.
const KICK_DEBOUNCE: Duration = Duration::from_millis(400);

/// First reconnect delay after the SSE stream drops (deliverable 1). Doubles each
/// consecutive failure up to [`SSE_BACKOFF_MAX`]; resets on a successful (re)connect.
const SSE_BACKOFF_INITIAL: Duration = Duration::from_secs(1);
/// Cap on the SSE reconnect backoff. The polling interval keeps running underneath the
/// whole time, so an unreachable relay still syncs at the [`DRAIN_INTERVAL`] floor while the
/// stream retries no more often than this.
const SSE_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// How often the INDEPENDENT audio-upload lane cycles once idle (S2). Longer than the
/// changeset interval — audio is best-effort background work, not correctness-critical.
const AUDIO_DRAIN_INTERVAL: Duration = Duration::from_secs(8);

/// `busy_timeout` for every AD-HOC sqlite connection this module opens (short-lived command
/// connections and the read-only inspection connections). Matches the engine's own
/// [`yapstack_sync`] pragma (`crsqlite::BUSY_TIMEOUT`, 10s) so EVERY connection to the live
/// DB waits out contention with the same patience — a boot-time burst must not fail on the
/// one connection that happened to be stingier. Applied to the read-only connections too:
/// they take no write lock, but a WAL checkpoint or a schema write can still make a read
/// return `SQLITE_BUSY`, and a zero timeout turns that into an instant failure.
const AD_HOC_BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the audio lane waits for the changeset drain's FIRST completed cycle before
/// running the backfill walk anyway (boot stagger — see [`wait_for_first_drain_cycle`]).
/// Bounded and fail-open: a drain that is slow, wedged, or not running at all must never
/// stop the library from being backed up, so this is a politeness delay, not a dependency.
/// 30s comfortably covers a normal boot burst (the owner's contended cycle finished inside
/// ~15s) without leaving the lane idle for a perceptible stretch.
const BACKFILL_STAGGER_BUDGET: Duration = Duration::from_secs(30);

/// How many CONSECUTIVE drain cycles must hit a (non-fatal) push/pull error before the
/// panel flips to a distinct "Sync error" state (F2). A single blip — relay restart, laptop
/// sleep, a momentary network drop — is common and self-heals next cycle, so we require a
/// short run before nagging the owner; the verbatim error is then surfaced honestly. A later
/// clean cycle clears it. Value 2: the smallest run that distinguishes a real outage from a
/// one-cycle transient.
const DRAIN_FAIL_SURFACE_THRESHOLD: u32 = 2;

// ----- Persisted session (OS keychain — never localStorage / plaintext SQLite) -----

/// The signed-in session held in the OS keychain (macOS Keychain / Windows
/// Credential Manager via `keyring`). Holds the vault key and bearer token —
/// the secrets that must NEVER touch the webview or the plaintext DB. No `Debug`:
/// a `{:?}` of this struct would dump the vault key and tokens into the log file.
#[derive(Clone, Serialize, Deserialize)]
struct Session {
    server_url: String,
    email: String,
    /// base64 of the 32-byte vault key (CRYPTO_SPEC §4.1).
    vault_key_b64: String,
    /// `vault_key_epoch` (§7.4 anti-rollback).
    epoch: u32,
    /// Workspace/tenant id bound into changeset AAD (§5.2).
    tenant_id: Uuid,
    /// Access bearer token (§3.2). Short-lived (15 min); rotated by the refresh flow.
    bearer: String,
    /// Long-lived (30 d) refresh token (§5/§10). Used to mint a fresh access token when
    /// the drain sees a 401 (Bug A). `Option` with a serde default so an EXISTING
    /// persisted session written before this field existed still deserializes: a missing
    /// refresh token degrades to "needs re-login" (the drain surfaces auth-expired), it
    /// is NEVER a deserialization failure that would sign the owner out. NEVER logged.
    #[serde(default)]
    refresh_token: Option<String>,
    /// This device's fingerprint, base32 4×4 (§7.5.5).
    device_fingerprint: Option<String>,
    /// True once `crr_migrate` has run and the drain is live.
    sync_enabled: bool,
    /// This install's fresh `client_id` (§7.1 UUIDv4). Stable across re-logins on the
    /// same device; a brand-new install mints a new one and enrolls as PENDING (§7.5).
    #[serde(default)]
    client_id: Uuid,
    /// base64 of this device's 32-byte Ed25519 signing seed (§7.1). The keypair identity
    /// listed in the roster; kept in the keychain, never transmitted.
    #[serde(default)]
    device_sk_b64: String,
    /// First-seen `salt_enc` (base64) for the §3.2-C3 known-device salt-mismatch alert.
    #[serde(default)]
    salt_enc_b64: Option<String>,
    /// Highest signed-roster `counter` verified for this account (§7.4 client anti-rollback).
    #[serde(default)]
    roster_counter: i64,
    /// Fingerprint of the last verified signed roster (§7.5.5) for the out-of-band epoch check.
    #[serde(default)]
    roster_fingerprint: Option<String>,
}

impl Session {
    fn vault_key(&self) -> Result<[u8; 32], String> {
        let bytes = B64
            .decode(self.vault_key_b64.as_bytes())
            .map_err(|_| "corrupt vault key in keychain".to_string())?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| "vault key wrong length".to_string())?;
        Ok(arr)
    }
}

/// This install's persistent device identity (§7.1), held in its OWN keychain entry so it
/// SURVIVES sign-out. `client_id` is the stable §7.1 UUIDv4; `device_sk_b64` is the private
/// Ed25519 signing seed — kept in the keychain, NEVER transmitted (only the public key is
/// listed in the roster, §7.5). The session entry may still carry a convenience copy, but
/// THIS entry is the single source of truth for identity. No `Debug` (holds the seed).
#[derive(Clone, Serialize, Deserialize)]
struct DeviceIdentity {
    client_id: Uuid,
    /// base64 of this device's 32-byte Ed25519 signing seed (§7.1).
    device_sk_b64: String,
}

impl DeviceIdentity {
    fn seed(&self) -> Result<[u8; 32], String> {
        let bytes = B64
            .decode(self.device_sk_b64.as_bytes())
            .map_err(|_| "corrupt device_sk in keychain".to_string())?;
        bytes
            .try_into()
            .map_err(|_| "device_sk wrong length".to_string())
    }
}

/// Per-account anchor (item 1), held in its OWN keychain entry keyed by (server_url, email) so
/// it SURVIVES sign-out — unlike the sealed session, which is deleted on sign-out. It records
/// the account's tenant binding plus the two LOCKED anti-substitution baselines
/// (`salt_enc_b64`, §3.2-C3; `roster_counter`, §7.4) so a routine sign-out → sign-in on the
/// SAME install no longer reverts a known device to TOFU. Multiple accounts each get their own
/// anchor entry; `sync_forget_account` is the ONLY path that clears one. NEVER stores key or
/// token material — only the public tenant id, epoch, salt, and roster metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct AccountAnchor {
    tenant_id: Uuid,
    epoch: u32,
    #[serde(default)]
    salt_enc_b64: Option<String>,
    #[serde(default)]
    roster_counter: i64,
    #[serde(default)]
    roster_fingerprint: Option<String>,
    /// The public key that list was signed with (§7.2, base64), which stands for the vault key
    /// (§16.2). Missing in anchors saved by earlier versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    list_key: Option<String>,
    /// The devices on that list. Missing in anchors saved by earlier versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    members: Option<Vec<AnchorMember>>,
    /// Devices that were on a list this install saved and left a later one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<AnchorMember>,
    /// The person chose "Forget this account on this device". The anchor no longer flags a
    /// different salt, but it still counts for a sign-in that returns the same tenant or salt,
    /// because a relay that was really set up again has neither.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    forgotten: bool,
}

/// A device on a saved list: its key's fingerprint (§7.5.5) and its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AnchorMember {
    fingerprint: String,
    label: String,
}

// ----- Credential storage backend (release = OS keychain; debug = local file) -----
//
// A thin get/set/delete abstraction over the two logical entries (`session-v1`,
// `identity-v1`). RELEASE routes to the OS keychain (CRYPTO_SPEC §10 — the vault key +
// bearer live at rest in the platform secret store). DEBUG routes to a plaintext JSON
// file under the app config dir instead.
//
// WHY (T020): in a dev build the code signature changes on every `tauri dev` rebuild, so
// macOS never persists the "Always Allow" ACL and re-prompts on EVERY keychain read. The
// frontend polls `sync_status` ~1/s → a Keychain prompt per second, unusable. In debug we
// therefore make ZERO keychain calls.
//
// DEBUG-ONLY. The file store is compiled out of release entirely (`cfg(debug_assertions)`);
// it is plaintext because it only ever exists on a developer's own machine. The RELEASE
// keychain path MUST be exercised before shipping — it is the only at-rest store that
// satisfies CRYPTO_SPEC §10.

#[cfg(debug_assertions)]
static DEV_STORE_DIR: OnceLock<PathBuf> = OnceLock::new();

#[cfg(debug_assertions)]
fn dev_store_path() -> PathBuf {
    DEV_STORE_DIR
        .get()
        .cloned()
        .unwrap_or_else(fallback_dir)
        .join("sync-dev-creds.json")
}

/// Where a debug build keeps credentials before [`init_credential_store`].
#[cfg(all(debug_assertions, not(test)))]
fn fallback_dir() -> PathBuf {
    std::env::temp_dir()
}

/// Each test run has its own folder, so it never reads what an earlier or parallel run saved.
#[cfg(test)]
fn fallback_dir() -> PathBuf {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let dir = DIR.get_or_init(|| tempfile::tempdir().unwrap());
    dir.path().to_path_buf()
}

/// Directory for the key-wrapped session file (T029), set from the app config dir at boot.
/// Available in BOTH debug and release: the encrypted session file (`sync-session.enc`) is
/// the same on every platform — only the wrapping KEY's home differs (keychain in release,
/// dev file in debug, via `store_get/set`).
static SESSION_STORE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// The at-rest sealed-session filename, joined onto the resolved store directory.
const SESSION_ENC_FILENAME: &str = "sync-session.enc";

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
const DELETE_REASON_SIGN_OUT: &str = "user_sign_out";

/// Reason: a fresh sign-in overwrote an existing wrapped session (`store_session_wrapped`) —
/// the sealed file is replaced via atomic rename and the wrapping-key entry via `set_key`.
const DELETE_REASON_OVERWRITE: &str = "overwrite";

/// Reason: a staged pairing record was answered, dropped or replaced (CRYPTO_SPEC §15.4). It
/// is never the session itself.
const DELETE_REASON_PAIRING_RECORD: &str = "pairing_record";

/// Pure resolver for the encrypted at-rest session file path (T029), factored out of
/// [`session_enc_path`] so the determinism invariant is unit-testable without touching the
/// process-global `SESSION_STORE_DIR`.
///
/// R6 item 4(c): `store_dir = Some(config_dir)` once `init_credential_store` has run, and
/// `None` before it. The path-mismatch bug is precisely `resolve_session_enc_path(None)` (a
/// boot read that raced ahead of init) NOT equalling `resolve_session_enc_path(Some(config_dir))`
/// (the sign-in write → config dir). With init hoisted before every session touch (lib.rs),
/// both the boot read and the sign-in write resolve through `Some(config_dir)` and are
/// identical.
///
/// R10 fix 2: an unresolved store dir is NO LONGER a silent `%TEMP%` fallback in RELEASE — it
/// is an ERROR. Writing the real session to `%TEMP%` (a) escapes the durable, ACL-scoped config
/// dir and (b) hides the init race instead of surfacing it. The pure seam below takes
/// `allow_temp_fallback` explicitly so a test can exercise BOTH the release (no-fallback →
/// error) and the debug (fallback retained for dev ergonomics) behaviour under one build.
fn resolve_session_enc_path_seam(
    store_dir: Option<&Path>,
    allow_temp_fallback: bool,
) -> Result<PathBuf, String> {
    match store_dir {
        Some(dir) => Ok(dir.join(SESSION_ENC_FILENAME)),
        None if allow_temp_fallback => temp_fallback_path(),
        None => Err(
            "session store dir unresolved (init_credential_store has not run); refusing the \
             %TEMP% fallback"
                .to_string(),
        ),
    }
}

/// Whether an unresolved store dir may fall back to `%TEMP%`. COMPILE-TIME hard (R10.1 N4):
/// selected by `#[cfg]`, NOT the RUNTIME `cfg!(debug_assertions)` value the previous seam
/// passed through. The old form compiled the permissive `true` AND the `std::env::temp_dir()`
/// body into every binary and merely guarded them behind a runtime flag — so a
/// release-with-`debug-assertions=on` profile silently re-enabled the fallback. Now the
/// permissive const and the fallback body (`temp_fallback_path`) are physically ABSENT from a
/// normal release build. (A fully profile-proof gate against release-with-debug-assertions
/// would key on a dedicated cargo feature; that edit lives outside this file's allowed surface,
/// so `any(test, debug_assertions)` is the strongest in-file gate.)
#[cfg(any(test, debug_assertions))]
const TEMP_FALLBACK_ALLOWED: bool = true;
#[cfg(not(any(test, debug_assertions)))]
const TEMP_FALLBACK_ALLOWED: bool = false;

/// The `%TEMP%` fallback target for an unresolved store dir. COMPILE-TIME gated (R10.1 N4):
/// the permissive body — the ONLY reference to `std::env::temp_dir()` on the session path —
/// exists solely in test/debug builds. A production release build compiles the `Err` body, so
/// `std::env::temp_dir()` is never linked into the release session path at all.
#[cfg(any(test, debug_assertions))]
fn temp_fallback_path() -> Result<PathBuf, String> {
    Ok(fallback_dir().join(SESSION_ENC_FILENAME))
}

#[cfg(not(any(test, debug_assertions)))]
fn temp_fallback_path() -> Result<PathBuf, String> {
    Err(
        "session store dir unresolved (init_credential_store has not run); refusing the \
         %TEMP% fallback"
            .to_string(),
    )
}

/// Resolve the sealed session path. DEBUG/dev keeps the temp fallback (dev ergonomics + unit
/// tests); RELEASE forbids it — an unresolved `SESSION_STORE_DIR` is an error the caller
/// surfaces (read degrades with a clear log; write hard-fails so sign-in visibly fails rather
/// than writing the session to `%TEMP%`).
fn resolve_session_enc_path(store_dir: Option<&Path>) -> Result<PathBuf, String> {
    resolve_session_enc_path_seam(store_dir, TEMP_FALLBACK_ALLOWED)
}

/// Path to the encrypted at-rest session file (T029). In RELEASE this errors before
/// `init_credential_store` has set `SESSION_STORE_DIR` (no `%TEMP%` fallback, R10 fix 2).
fn session_enc_path() -> Result<PathBuf, String> {
    resolve_session_enc_path(SESSION_STORE_DIR.get().map(PathBuf::as_path))
}

#[cfg(debug_assertions)]
fn dev_read_map() -> Result<std::collections::BTreeMap<String, String>, String> {
    match std::fs::read_to_string(dev_store_path()) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(debug_assertions)]
fn dev_write_map(map: &std::collections::BTreeMap<String, String>) -> Result<(), String> {
    let path = dev_store_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(map).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| e.to_string())
}

#[cfg(debug_assertions)]
fn store_get(account: &str) -> Result<Option<String>, String> {
    Ok(dev_read_map()?.get(account).cloned())
}

// RELEASE, non-Windows (macOS `apple-native`): the `keyring` crate over the OS keychain,
// UNCHANGED. macOS Keychain persists correctly and has no credential-blob limit issue.
#[cfg(all(not(debug_assertions), not(target_os = "windows")))]
fn store_get(account: &str) -> Result<Option<String>, String> {
    match keyring::Entry::new(KEYCHAIN_SERVICE, account)
        .map_err(|e| e.to_string())?
        .get_password()
    {
        Ok(v) => Ok(Some(v)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

// RELEASE, Windows: the direct `win_creds` shim (R5) writing with
// `CRED_PERSIST_LOCAL_MACHINE` instead of keyring's hardcoded ENTERPRISE. Entry naming and
// blob encoding are byte-compatible with keyring, so entries written by either are readable.
#[cfg(all(not(debug_assertions), target_os = "windows"))]
fn store_get(account: &str) -> Result<Option<String>, String> {
    win_creds::get(account)
}

#[cfg(debug_assertions)]
fn store_set(account: &str, value: &str) -> Result<(), String> {
    let mut map = dev_read_map()?;
    map.insert(account.to_string(), value.to_string());
    dev_write_map(&map)
}

#[cfg(all(not(debug_assertions), not(target_os = "windows")))]
fn store_set(account: &str, value: &str) -> Result<(), String> {
    keyring::Entry::new(KEYCHAIN_SERVICE, account)
        .map_err(|e| e.to_string())?
        .set_password(value)
        .map_err(|e| e.to_string())
}

#[cfg(all(not(debug_assertions), target_os = "windows"))]
fn store_set(account: &str, value: &str) -> Result<(), String> {
    win_creds::set(account, value)
}

#[cfg(debug_assertions)]
fn store_delete(account: &str, reason: &str) -> Result<(), String> {
    tracing::info!(entry = %account, reason, "sync: credential delete (dev-file)");
    let mut map = dev_read_map()?;
    map.remove(account);
    dev_write_map(&map)
}

#[cfg(all(not(debug_assertions), not(target_os = "windows")))]
fn store_delete(account: &str, reason: &str) -> Result<(), String> {
    tracing::info!(entry = %account, reason, "sync: credential delete (keyring)");
    match keyring::Entry::new(KEYCHAIN_SERVICE, account)
        .map_err(|e| e.to_string())?
        .delete_credential()
    {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(all(not(debug_assertions), target_os = "windows"))]
fn store_delete(account: &str, reason: &str) -> Result<(), String> {
    win_creds::delete(account, reason)
}

// ----- Windows credential shim (R5) — wire-format helpers + FFI backend -----
//
// `keyring` 3.x's Windows backend hardcodes `Persist: CRED_PERSIST_ENTERPRISE`
// (keyring-3.6.3/src/windows.rs:246). ENTERPRISE credentials are roamable and, on some
// account/domain configurations, have been observed NOT to survive a logoff — which silently
// destroys the owner's session-wrapping key across restarts, forcing a fresh sign-in on every
// launch. We instead write the wrap-key + identity entries DIRECTLY with
// `CRED_PERSIST_LOCAL_MACHINE`, stored on the local machine and durable across logon sessions.
// `keyring` is kept for the macOS `apple-native` path (no such issue, no blob-size cap).
//
// Wire compatibility with `keyring` is PRESERVED so any pre-existing entry stays readable:
//   - target name = `{account}.{service}` — keyring's `{username}.{service}` convention
//     (windows.rs:378), e.g. `session-key-v1.dev.yapstack.app.sync`
//   - `UserName`   = account
//   - blob        = the value as little-endian UTF-16 with no NUL — byte-identical to keyring's
//     password encoding (windows.rs:86-88, extracted at 421-434)
//   - `Type`       = `CRED_TYPE_GENERIC`
// The ONLY behavioural change versus keyring is the persistence class.
//
// The pure wire-format transforms below are NOT cfg-gated so they compile and are unit-tested
// on every platform (they are the compatibility-critical part). Only the `win_creds` FFI glue
// is Windows-only; it cannot be compiled on this macOS host (a transitive C build-script,
// `ring`, needs the Windows SDK), so that glue is verified by construction against the
// keyring-3.6.3 + windows-sys 0.60 API and must be compiled by the Windows CI build.

/// keyring's Windows target-name convention (windows.rs:378): `{account}.{service}`.
fn cred_target_name(account: &str, service: &str) -> String {
    format!("{account}.{service}")
}

/// Encode a value as keyring's credential blob: little-endian UTF-16, no NUL terminator
/// (windows.rs:86-88).
fn cred_encode_blob(value: &str) -> Vec<u8> {
    value.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// Decode a keyring credential blob (little-endian UTF-16) back to a `String`. Trailing odd
/// byte (should never occur for a keyring-written blob) is ignored via `as_chunks`.
fn cred_decode_blob(bytes: &[u8]) -> String {
    let u16s: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    String::from_utf16_lossy(&u16s)
}

#[cfg(all(not(debug_assertions), target_os = "windows"))]
mod win_creds {
    use super::{cred_decode_blob, cred_encode_blob, cred_target_name, KEYCHAIN_SERVICE};
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND, FILETIME};
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_FLAGS,
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };

    /// UTF-16 with a trailing NUL, for the wide C-string fields (`TargetName` / `UserName`).
    fn to_wstr(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Read one entry. `ERROR_NOT_FOUND` → `Ok(None)` (parity with keyring's `NoEntry`); any
    /// other Win32 failure surfaces as an `Err` naming the code (no secret material).
    pub(super) fn get(account: &str) -> Result<Option<String>, String> {
        let target = to_wstr(&cred_target_name(account, KEYCHAIN_SERVICE));
        let mut p_cred: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is a valid NUL-terminated wide string; on success CredReadW
        // allocates a CREDENTIALW we free with CredFree below.
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p_cred) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                // R6 item 4(b): "not found" is the exact tell of a credential that did NOT
                // survive the restart (the CRED_PERSIST_LOCAL_MACHINE persistence question).
                // Name only — never the value.
                tracing::info!(entry = %account, "win_creds: read (not found)");
                return Ok(None);
            }
            tracing::warn!(entry = %account, "win_creds: read failed (win32 error {err})");
            return Err(format!("CredReadW failed (win32 error {err})"));
        }
        // SAFETY: CredReadW returned success → p_cred is a valid, non-null allocation.
        let cred = unsafe { &*p_cred };
        let blob_len = cred.CredentialBlobSize as usize;
        let value = if blob_len == 0 || cred.CredentialBlob.is_null() {
            String::new()
        } else {
            // SAFETY: the blob is `blob_len` bytes at CredentialBlob for the lifetime of the
            // allocation (until CredFree).
            let bytes = unsafe { std::slice::from_raw_parts(cred.CredentialBlob, blob_len) };
            cred_decode_blob(bytes)
        };
        // SAFETY: p_cred was allocated by CredReadW and has not been freed yet.
        unsafe { CredFree(p_cred as *const core::ffi::c_void) };
        // Byte-length of the credential BLOB only — never the wrapping key itself.
        tracing::info!(
            entry = %account,
            blob_bytes = blob_len,
            "win_creds: read (found)"
        );
        Ok(Some(value))
    }

    /// Write (create or replace) one entry with `CRED_PERSIST_LOCAL_MACHINE`.
    pub(super) fn set(account: &str, value: &str) -> Result<(), String> {
        let mut target = to_wstr(&cred_target_name(account, KEYCHAIN_SERVICE));
        let mut username = to_wstr(account);
        let mut blob = cred_encode_blob(value);
        let mut cred = CREDENTIALW {
            Flags: CRED_FLAGS::default(),
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            Comment: std::ptr::null_mut(),
            LastWritten: FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: std::ptr::null_mut(),
            UserName: username.as_mut_ptr(),
        };
        // SAFETY: all pointer fields reference the local buffers above, which outlive the call.
        let ok = unsafe { CredWriteW(&mut cred as *const CREDENTIALW, 0) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            tracing::warn!(entry = %account, "win_creds: write failed (win32 error {err})");
            return Err(format!("CredWriteW failed (win32 error {err})"));
        }
        // R6 item 4(b): entry name + BLOB byte-length only (never the value). Confirms the
        // write landed with CRED_PERSIST_LOCAL_MACHINE so a next-boot "not found" read
        // pinpoints a persistence failure rather than a never-written entry.
        tracing::info!(
            entry = %account,
            blob_bytes = blob.len(),
            "win_creds: write (LOCAL_MACHINE)"
        );
        Ok(())
    }

    /// Delete one entry. `ERROR_NOT_FOUND` is a no-op success (parity with keyring's `NoEntry`).
    /// `reason` (R10 fix 5) names WHY the credential is being removed — logged at the delete
    /// site so an audit of the credential lifecycle can confirm the only production reasons are
    /// `user_sign_out` and `overwrite`. Never logs the value.
    pub(super) fn delete(account: &str, reason: &str) -> Result<(), String> {
        let target = to_wstr(&cred_target_name(account, KEYCHAIN_SERVICE));
        // SAFETY: `target` is a valid NUL-terminated wide string.
        let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                tracing::info!(entry = %account, reason, "win_creds: delete (already absent)");
                return Ok(());
            }
            tracing::warn!(entry = %account, reason, "win_creds: delete failed (win32 error {err})");
            return Err(format!("CredDeleteW failed (win32 error {err})"));
        }
        tracing::info!(entry = %account, reason, "win_creds: delete (removed)");
        Ok(())
    }
}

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
    let mut nonce = [0u8; 24];
    OsRng.fill_bytes(&mut nonce);
    let aad = session_aad(epoch);
    yapstack_crypto::aead::seal_standard(wrap_key, &nonce, plaintext, &aad)
        .map_err(|e| e.to_string())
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

fn new_wrap_key() -> [u8; 32] {
    let mut k = [0u8; 32];
    OsRng.fill_bytes(&mut k);
    k
}

/// Mockable seam over the wrapping key + legacy session blob, so the wrap/unwrap/migrate/
/// degrade logic is exercised in `cargo test` against an in-memory fake rather than the real
/// keychain. The production impl (`KeychainSessionKeyStore`) routes to `store_get/set/delete`
/// (keychain in release, dev file in debug).
trait SessionKeyStore {
    fn get_key(&self) -> Result<Option<String>, String>;
    fn set_key(&self, b64: &str) -> Result<(), String>;
    /// Delete the wrapping-key entry. `reason` (R10 fix 5) names WHY — only ever
    /// `user_sign_out` or `overwrite` in production; logged at the backend delete site.
    fn delete_key(&self, reason: &str) -> Result<(), String>;
}

struct KeychainSessionKeyStore;
impl SessionKeyStore for KeychainSessionKeyStore {
    fn get_key(&self) -> Result<Option<String>, String> {
        store_get(KEYCHAIN_ACCOUNT_SESSION_KEY)
    }
    fn set_key(&self, b64: &str) -> Result<(), String> {
        store_set(KEYCHAIN_ACCOUNT_SESSION_KEY, b64)
    }
    fn delete_key(&self, reason: &str) -> Result<(), String> {
        store_delete(KEYCHAIN_ACCOUNT_SESSION_KEY, reason)
    }
}

fn read_session_blob(path: &Path) -> Result<Option<Vec<u8>>, String> {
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
fn session_store_lock() -> &'static Mutex<()> {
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

fn remove_session_blob(path: &Path, reason: &str) -> Result<(), String> {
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
fn load_session_wrapped(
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
fn store_session_wrapped(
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
fn store_session_wrapped_locked(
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
fn settle_session_epoch(ks: &impl SessionKeyStore, enc_path: &Path) -> Result<(), String> {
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
fn clear_session_wrapped(ks: &impl SessionKeyStore, enc_path: &Path) -> Result<(), String> {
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
fn update_session_wrapped<F: FnOnce(&mut Session)>(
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

// DEBUG keeps the plaintext dev-file store UNCHANGED: the session is one JSON value under
// `session-v1` in `sync-dev-creds.json`. There is no Windows credential-blob limit on a local
// dev file, and the dev store is plaintext-by-design (developer's own machine, T020). The
// key-wrapping scheme is exercised in debug via the unit tests' in-memory `SessionKeyStore`
// fake, not the dev file, so the production RELEASE path is fully covered without perturbing
// the dev store. RELEASE routes the session through the key-wrapped file (Windows-safe).

#[cfg(debug_assertions)]
fn load_session_from_store() -> Result<Option<Session>, String> {
    match store_get(KEYCHAIN_ACCOUNT)? {
        Some(json) => serde_json::from_str(&json)
            .map(Some)
            .map_err(|e| e.to_string()),
        None => Ok(None),
    }
}

#[cfg(not(debug_assertions))]
fn load_session_from_store() -> Result<Option<Session>, String> {
    // R10 fix 2: an unresolved store path is a READ FAILURE surfaced as `Err` (never a
    // %TEMP% fallback) — `ensure_cache_loaded` then leaves the cache UNLOADED so a later
    // access retries, rather than caching a bogus signed-out for the process lifetime.
    let path = session_enc_path()?;
    load_session_wrapped(&KeychainSessionKeyStore, &path)
}

#[cfg(debug_assertions)]
fn store_session_to_store(s: &Session) -> Result<(), String> {
    let json = serde_json::to_string(s).map_err(|e| e.to_string())?;
    store_set(KEYCHAIN_ACCOUNT, &json)
}

#[cfg(not(debug_assertions))]
fn store_session_to_store(s: &Session) -> Result<(), String> {
    // R10 fix 2: if the store path is unresolved, sign-in FAILS LOUDLY here (the `?`) rather
    // than sealing the real session into %TEMP%.
    let path = session_enc_path()?;
    store_session_wrapped(&KeychainSessionKeyStore, &path, s)
}

#[cfg(debug_assertions)]
fn clear_session_from_store() -> Result<(), String> {
    store_delete(KEYCHAIN_ACCOUNT, DELETE_REASON_SIGN_OUT)
}

#[cfg(not(debug_assertions))]
fn clear_session_from_store() -> Result<(), String> {
    let path = session_enc_path()?;
    clear_session_wrapped(&KeychainSessionKeyStore, &path)
}

fn load_identity_from_store() -> Result<Option<DeviceIdentity>, String> {
    match store_get(KEYCHAIN_ACCOUNT_IDENTITY)? {
        Some(json) => serde_json::from_str(&json)
            .map(Some)
            .map_err(|e| e.to_string()),
        None => Ok(None),
    }
}

fn store_identity_to_store(id: &DeviceIdentity) -> Result<(), String> {
    let json = serde_json::to_string(id).map_err(|e| e.to_string())?;
    store_set(KEYCHAIN_ACCOUNT_IDENTITY, &json)
}

// ----- Per-account anchor store (item 1) -----

#[path = "sync_saved_list.rs"]
mod saved_list;
use saved_list::*;

#[path = "sync_device_notices.rs"]
mod device_notices;
use device_notices::*;

#[path = "sync_pairing.rs"]
mod pairing;

#[path = "sync_pairing_staged.rs"]
mod pairing_staged;

#[path = "sync_pairing_check.rs"]
mod pairing_check;

#[path = "sync_recovery_code.rs"]
mod recovery_code;
use pairing_staged::drop_staged_for_sign_in;

// ----- In-memory credential cache (T020) -----
//
// The backing store is read ONCE (at boot, and re-populated on each sign-in) into this
// process-wide cache; every subsequent READ (the polled `sync_status`, the drain's
// `client_id`, roster building) is served from here, NOT from the store. WRITES update the
// store AND this cache in lock-step, so a freshly signed-in / signed-out / enabled state is
// reflected immediately with no staleness. Net effect: the keychain is touched ~once per
// launch / sign-in rather than ~once per status poll (the macOS prompt SPAM this fixes).
//
// A module-global (mirroring `pending_login_cell`) so the boot hook and the free identity
// helpers reach it without threading `State` through every command; the same handle is also
// registered as Tauri managed state in lib.rs setup.

#[derive(Default)]
pub struct CredCacheInner {
    loaded: bool,
    session: Option<Session>,
    identity: Option<DeviceIdentity>,
}

/// Process-wide credential cache handle (also registered as Tauri managed state).
pub type SyncCredCache = Arc<RwLock<CredCacheInner>>;

fn cred_cache() -> &'static SyncCredCache {
    static CACHE: OnceLock<SyncCredCache> = OnceLock::new();
    CACHE.get_or_init(|| Arc::new(RwLock::new(CredCacheInner::default())))
}

/// A clone of the shared cache handle, for registration as Tauri managed state in lib.rs.
pub fn cred_cache_handle() -> SyncCredCache {
    cred_cache().clone()
}

/// Static label of the credential BACKEND compiled into this build — the home of the
/// session wrapping key + identity entry. Diagnostics only; no secrets. (The sealed session
/// FILE path is logged separately via `session_enc_path()`.)
fn cred_store_backend() -> &'static str {
    #[cfg(debug_assertions)]
    {
        "dev-file"
    }
    #[cfg(all(not(debug_assertions), target_os = "windows"))]
    {
        "win_creds(CRED_PERSIST_LOCAL_MACHINE)"
    }
    #[cfg(all(not(debug_assertions), not(target_os = "windows")))]
    {
        "keyring"
    }
}

/// Emit the boot session-load outcome EXACTLY ONCE per process, on the first session access.
///
/// R6 item 4(a): the previous trace lived inline in `ensure_cache_loaded`, PAST its
/// `if loaded { return }` early-exit. The `loaded` flag is also flipped silently by the
/// write helpers (`store_session` / `store_identity` / `clear_session`), so if the cache was
/// warmed by a write — or the boot read raced anything — the trace was skipped and the boot
/// outcome was never surfaced (the Round-5 Windows silence). This helper is gated by its own
/// `Once`, INDEPENDENT of the cache flag, so the first session touch of the boot always logs
/// the outcome once — including the RESOLVED sealed-session path and the backend, which is
/// the smoking-gun diagnostic for the write/read path-mismatch hypothesis (4c). No secrets:
/// presence booleans + a filesystem path + a static backend label only.
fn log_session_boot_trace(read_error: bool) {
    static BOOT_TRACE: Once = Once::new();
    BOOT_TRACE.call_once(|| {
        let (session_some, identity_present) = {
            let g = cred_cache().read().unwrap_or_else(|e| e.into_inner());
            (g.session.is_some(), g.identity.is_some())
        };
        // R10 fix 3: a boot READ error is reported DISTINCTLY from a genuine signed-out — an
        // Err (transient store failure) is "error", NOT "false". "false" means the store was
        // read cleanly and no session exists; "error" means the read failed and the cache was
        // left unloaded for a later retry. Conflating them is the swallow this fix removes.
        let session_present: &str = if read_error {
            "error"
        } else if session_some {
            "true"
        } else {
            "false"
        };
        let sealed = match session_enc_path() {
            Ok(p) => p.display().to_string(),
            Err(e) => format!("<unresolved: {e}>"),
        };
        tracing::info!(
            session_present,
            identity_present,
            store_backend = cred_store_backend(),
            sealed_path = %sealed,
            store_dir_resolved = SESSION_STORE_DIR.get().is_some(),
            "sync boot: credential cache warm-up complete"
        );
    });
}

/// Populate the cache from the backing store ONCE. Subsequent calls are a cheap flag check
/// and never touch the store (hence never the keychain). Safe to call from any thread. The
/// first call of the boot (whichever path reaches it) emits the once-per-boot session trace.
fn ensure_cache_loaded() {
    if cred_cache()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .loaded
    {
        // Cache already warm (e.g. a sign-in write beat the boot read). Still guarantee the
        // once-per-boot trace fires — it is idempotent and reads the current cache state.
        log_session_boot_trace(false);
        return;
    }
    // R10 fix 3: distinguish a genuine signed-out (`Ok(None)` → cache it) from a store READ
    // FAILURE (`Err` → do NOT mark loaded, so a later poll-driven access retries). Previously
    // `.ok().flatten()` collapsed both into a cached signed-out for the whole process lifetime,
    // so one transient read wedged the session as signed-out until the next launch (stopping
    // the drain — the incomplete-pull driver).
    let (session, identity, loaded_ok) =
        resolve_cache_from_reads(load_session_from_store(), load_identity_from_store());
    {
        let mut g = cred_cache().write().unwrap_or_else(|e| e.into_inner());
        if !g.loaded {
            g.session = session;
            g.identity = identity;
            // Only mark the cache loaded when BOTH reads succeeded. On a read error we leave
            // `loaded = false`; the next access (polled ~5s, no hot loop) retries. This is
            // deliberately bounded — accesses are poll-driven, so there is no retry storm.
            g.loaded = loaded_ok;
        }
    }
    // Log AFTER the cache is populated (and the write lock released) so the trace reflects the
    // resolved state, exactly once per boot — reporting a read error distinctly.
    log_session_boot_trace(!loaded_ok);
}

/// Decide the cache state from the two backing-store reads (R10 fix 3). A clean `Ok(None)` is
/// a genuine signed-out and IS cached; an `Err` is a transient read failure that must NOT mark
/// the cache loaded (so a later access retries). Returns `(session, identity, loaded_ok)` where
/// `loaded_ok` is false iff either read failed. Pure + logging-only, so the swallow-vs-retry
/// decision is unit-testable without the real keychain.
fn resolve_cache_from_reads(
    session_read: Result<Option<Session>, String>,
    identity_read: Result<Option<DeviceIdentity>, String>,
) -> (Option<Session>, Option<DeviceIdentity>, bool) {
    let read_failed = session_read.is_err() || identity_read.is_err();
    let (session, session_err) = match session_read {
        Ok(s) => (s, None),
        Err(e) => (None, Some(e)),
    };
    let (identity, identity_err) = match identity_read {
        Ok(i) => (i, None),
        Err(e) => (None, Some(e)),
    };
    // R10.1 N3: this resolver runs on every ~5s poll while the cache is unloaded, so an
    // UNCONDITIONAL warn on a persistently-failing store grows the log without bound. Gate it to
    // the transition edges only — log the FIRST failure and the recovery, stay silent in between
    // — the same discipline as `fail_surface_step` (R2 drain logging). The tuple result is
    // unchanged, so the swallow-vs-retry decision remains exactly as before.
    let mut prev = SESSION_READ_PREV_FAILED.load(Ordering::Relaxed);
    let edge = read_log_step(&mut prev, read_failed);
    SESSION_READ_PREV_FAILED.store(prev, Ordering::Relaxed);
    match edge {
        ReadLogEdge::Failure => tracing::warn!(
            session_err = session_err.as_deref().unwrap_or("-"),
            identity_err = identity_err.as_deref().unwrap_or("-"),
            "sync boot: credential store read FAILED — leaving cache unloaded so a later access retries (NOT caching signed-out); throttled: silent until it recovers"
        ),
        // R10.1 N2: `session_present` is the honest correction of the `Once`-guarded boot
        // trace's permanent `session_present="error"` verdict — whether a session actually
        // came back, the smoking-gun field for the Windows session-loss investigation. It is
        // the freshly-read value, not the cache, so it cannot report a stale presence.
        ReadLogEdge::Recovery => tracing::info!(
            session_present = session.is_some(),
            "sync boot: credential store read recovered — cache now loads normally (was previously failing)"
        ),
        ReadLogEdge::Silent => {}
    }
    (session, identity, !read_failed)
}

/// Transition state for the R10.1 N3 read-failure log throttle: `true` once the last resolve
/// saw a failed store read. Only the OK→FAIL and FAIL→OK edges log; the steady-failing polls in
/// between are silent (the unbounded log growth this fixes).
static SESSION_READ_PREV_FAILED: AtomicBool = AtomicBool::new(false);

/// Which (if any) log line a store-read outcome warrants, given the previous failed-state.
#[derive(Debug, PartialEq, Eq)]
enum ReadLogEdge {
    Silent,
    Failure,
    Recovery,
}

/// Pure edge detector (shared with the tests): log the FIRST failure (OK→FAIL) and the
/// recovery (FAIL→OK), stay silent while the state is unchanged. Advances `prev` in place —
/// the same discipline as `fail_surface_step` for the drain.
fn read_log_step(prev_failed: &mut bool, now_failed: bool) -> ReadLogEdge {
    let edge = match (*prev_failed, now_failed) {
        (false, true) => ReadLogEdge::Failure,
        (true, false) => ReadLogEdge::Recovery,
        _ => ReadLogEdge::Silent,
    };
    *prev_failed = now_failed;
    edge
}

/// Boot hook (lib.rs setup): point the DEBUG file store at the app config dir and warm the
/// cache once, so the first `sync_status` poll never blocks on the store. In release the
/// path arg is unused (the keychain needs no directory).
pub fn init_credential_store(config_dir: &Path) {
    // The key-wrapped session file (T029) lives here on every platform.
    let _ = SESSION_STORE_DIR.set(config_dir.to_path_buf());
    #[cfg(debug_assertions)]
    {
        let _ = DEV_STORE_DIR.set(config_dir.to_path_buf());
    }
    ensure_cache_loaded();
    settle_store_at_start();
}

/// Finish what an earlier run or version left half done in the credential store.
fn settle_store_at_start() {
    #[cfg(not(debug_assertions))]
    {
        let _guard = session_store_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let settled = session_enc_path()
            .and_then(|path| settle_session_epoch(&KeychainSessionKeyStore, &path));
        if let Err(e) = settled {
            tracing::warn!("sync boot: couldn't settle the saved session's epoch: {e}");
        }
    }
    // An anchor saved by an earlier version has no list key (CRYPTO_SPEC §16.2).
    if let Err(e) = fill_list_key() {
        tracing::warn!("sync boot: couldn't complete the account's anchor: {e}");
    }
    // A pairing staged before the app stopped (CRYPTO_SPEC §15.4).
    pairing_staged::apply_start_rules();
}

/// Signed-in session, served from the in-memory cache (loaded from the store on first use).
/// Reads NEVER hit the keychain after the initial warm-up (T020).
fn load_session() -> Result<Option<Session>, String> {
    ensure_cache_loaded();
    Ok(cred_cache()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .session
        .clone())
}

/// Persist the session to the backing store AND refresh the cache in lock-step.
fn store_session(s: &Session) -> Result<(), String> {
    store_session_to_store(s)?;
    let mut g = cred_cache().write().unwrap_or_else(|e| e.into_inner());
    g.session = Some(s.clone());
    g.loaded = true;
    Ok(())
}

/// Field-merge update of the CURRENT signed-in session (item 4), the cache-backed sibling of
/// [`update_session_wrapped`]. Re-reads the persisted session (bypassing the in-memory cache so
/// a token the drain rotated concurrently is observed), applies `f` to merge only the caller-
/// owned fields, writes it back, and refreshes the cache in lock-step. Used by commands that
/// mutate a NARROW field set after a network round-trip (e.g. `sync_approve_device` owns
/// `{roster_counter, roster_fingerprint}`) so they can never clobber the drain-rotated
/// `{bearer, refresh_token}`. Returns the merged session.
fn update_session<F: FnOnce(&mut Session)>(f: F) -> Result<Session, String> {
    let merged = {
        let _guard = session_store_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Re-read from the BACKING STORE, not the cache: the drain persists a rotated token
        // straight to the store, and the cache copy this command captured at entry is stale.
        let mut s = load_session_from_store()?.ok_or_else(|| "not signed in".to_string())?;
        f(&mut s);
        store_session_to_store_locked(&s)?;
        s
    };
    let mut g = cred_cache().write().unwrap_or_else(|e| e.into_inner());
    g.session = Some(merged.clone());
    g.loaded = true;
    Ok(merged)
}

/// Write the session to the backing store while the caller already holds `session_store_lock`
/// (item 4). In DEBUG the dev-file store takes no lock, so this equals [`store_session_to_store`];
/// in RELEASE it routes to the no-lock [`store_session_wrapped_locked`] to avoid re-acquiring
/// the non-reentrant lock inside [`update_session`].
#[cfg(debug_assertions)]
fn store_session_to_store_locked(s: &Session) -> Result<(), String> {
    store_session_to_store(s)
}

#[cfg(not(debug_assertions))]
fn store_session_to_store_locked(s: &Session) -> Result<(), String> {
    let path = session_enc_path()?;
    store_session_wrapped_locked(&KeychainSessionKeyStore, &path, s)
}

/// This device's fingerprint (§7.5.5) as presented in `SyncStatusDto.device_fingerprint`
/// (the `session.device_fingerprint` field the status DTO clones, `build_status_dto`),
/// the public base32 hash of the roster identity — **NOT** any key/token material.
///
/// Served from the warmed in-memory credential cache via [`load_session`] (T020), so it is
/// cheap and non-blocking at boot: once `init_credential_store` warms the cache, a read
/// never hits the keychain. Returns `None` when sync was never configured (no session),
/// when the session is unreadable, or when a legacy session predates fingerprint
/// attribution — i.e. exactly the ownership-ambiguous case where the boot orphan sweep
/// must NOT guess (LIVE_SESSION_STATE.md "Sweep rules"). Because the session entry is
/// deleted on sign-out, a credential-clear over a retained CRR DB also yields `None`,
/// keeping that case foreign-safe rather than mis-attributing peer rows to a stale self.
pub fn current_device_fingerprint() -> Option<String> {
    load_session()
        .ok()
        .flatten()
        .and_then(|s| s.device_fingerprint)
}

/// Device identity, served from the cache (loaded from the store on first use).
fn load_identity() -> Result<Option<DeviceIdentity>, String> {
    ensure_cache_loaded();
    Ok(cred_cache()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .identity
        .clone())
}

/// Persist the identity to the backing store AND refresh the cache in lock-step.
fn store_identity(id: &DeviceIdentity) -> Result<(), String> {
    store_identity_to_store(id)?;
    let mut g = cred_cache().write().unwrap_or_else(|e| e.into_inner());
    g.identity = Some(id.clone());
    g.loaded = true;
    Ok(())
}

#[cfg(test)]
fn reset_cache_for_test() {
    *cred_cache().write().unwrap_or_else(|e| e.into_inner()) = CredCacheInner::default();
}

/// Sign-out: delete ONLY the session entry (store + cache). The persistent device identity
/// (§7.1) is preserved in its own `identity-v1` entry so a subsequent sign-in on the SAME
/// install presents the SAME `client_id` and is recognised as the existing device, NOT
/// re-enrolled as a phantom PENDING one (§7.5). The cache's session is cleared in lock-step
/// so status → disconnected.
fn clear_session() -> Result<(), String> {
    // Best effort: a failure here must not keep anyone signed in.
    if let Ok(Some(s)) = load_session() {
        let _ = rename_account_anchor(&s);
    }
    clear_session_from_store()?;
    // A signed-out state has no drain; clear any lingering auth-expired/failing health and
    // push-progress so a subsequent sign-in does not inherit a stale status or backlog.
    reset_published_lane_state(None);
    let mut g = cred_cache().write().unwrap_or_else(|e| e.into_inner());
    g.session = None;
    g.loaded = true;
    Ok(())
}

// ----- Wire DTOs (camelCase to match lib/sync.ts) -----

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRosterEntryDto {
    fingerprint: String,
    is_self: bool,
    pending: bool,
    label: Option<String>,
    /// "macos" | "windows" | "linux" as the device reported at enrollment; None when
    /// unknown (a device enrolled before platforms were recorded).
    platform: Option<String>,
    /// RFC 3339 time of a pull the relay recorded for this device; None when it has none.
    /// The relay re-stamps at most hourly (SYNC_SPEC §9.3) and also stamps a pull it then
    /// refuses, so this is contact to within an hour, not proof the device synced.
    last_seen: Option<String>,
    /// A waiting device's request, for Decline to name (CRYPTO_SPEC §15.10).
    request_id: Option<String>,
    /// Decline is offered: the device waits, the relay has the route, and the device list this
    /// install saved doesn't already list it.
    can_decline: bool,
    /// The number shown when this install paired the device (CRYPTO_SPEC §15.4 step 11).
    /// None for a device it didn't pair.
    paired_number: Option<String>,
}

/// Args for `sync_signup` (mirrors `SignupRequest` in `lib/sync.ts`).
#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SignupArgs {
    server_url: String,
    email: String,
    password: String,
}

/// One-time `sync_signup` result (mirrors `SignupResult` in `lib/sync.ts`).
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SignupResultDto {
    recovery_code: String,
    device_fingerprint: String,
}

/// `sync_login_begin` result (mirrors `LoginBeginResult` in `lib/sync.ts`).
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LoginBeginResultDto {
    salt_mismatch: bool,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatusDto {
    phase: String,
    server_url: String,
    email: Option<String>,
    device_fingerprint: Option<String>,
    roster: Vec<DeviceRosterEntryDto>,
    vault_key_epoch: Option<u32>,
    roster_fingerprint: Option<String>,
    sync_enabled: bool,
    last_error: Option<String>,
    /// T024 push progress. Unacked outbox entries still to push (0 == up to date).
    pending_entries: u64,
    /// Total ciphertext bytes of those unacked entries (base64 upload is ~4/3 of this).
    pending_bytes: u64,
    /// Entries acked since the current drain thread started (cumulative this session).
    acked_this_session: u64,
    /// RFC3339 of the last time the outbox fully drained with the relay reachable;
    /// null before the first successful drain. The panel renders it relative to now.
    last_success: Option<String>,
    /// R12: changesets this device is still behind the last-known relay tip on the PULL side
    /// (0 when caught up or the tip is unknown). Drives the "catching up (N to go)" copy. A
    /// device is honestly "up to date" only when this is 0 AND the outbox is empty.
    pull_behind: u64,
    /// Item 1: DURABLE count of crypto-quarantined changesets (peer writes pulled but not
    /// decryptable). Non-zero => the sync panel shows a persistent, non-dismissable warning
    /// row ("N unreadable changeset(s)") with a Retry affordance. Shown INDEPENDENTLY of the
    /// up-to-date state: a caught-up device can still carry unreadable changesets. A potential
    /// tamper/corruption signal — never auto-dismissed.
    crypto_quarantined: u64,
    /// Names of what stays on this device because it is over the 5 MB a relay accepts.
    too_big_to_sync: Vec<String>,
    /// S2 — audio upload lane (DISTINCT from changeset sync). Blobs (recordings) still to
    /// seal+upload to the relay across both priorities (0 == every local recording is backed
    /// up). Surfaced under the "audio-upload" label in the panel; never merged with the
    /// changeset backlog.
    audio_upload_outstanding: u64,
    /// Of `audio_upload_outstanding`, the low-priority backfill of the existing library (D9).
    audio_backfill_outstanding: u64,
    /// Audio blobs the uploader marked `failed` (needs attention; app-start + manual retry).
    audio_upload_failed: u64,
    /// Cumulative recordings the relay confirms it holds for this device.
    audio_uploaded_total: u64,
    /// Whether the one-time idempotent backfill walk has completed on this device (D9).
    audio_backfill_complete: bool,
    /// SYNC_SPEC §15.D: this device was REMOVED from the account by another device. Its
    /// tokens are dying (refresh family revoked, writes refused); the page tells the user
    /// to sign out and, if they want it back, sign in again to be re-approved.
    removed: bool,
    /// CRYPTO_SPEC §15.10: this device waited, and another device declined its request.
    declined: bool,
    /// CRYPTO_SPEC §15.9: devices that appeared on a verified device list, until dismissed.
    added_devices: Vec<AddedDevice>,
    /// ADR 0006 §5: a sync capability notice for lane status, or `None`.
    capability_notice: Option<SyncCapabilityNoticeDto>,
    /// ADR 0006 §5.9: this app is older than the relay's `min_client_version`, refreshed
    /// at drain start, on reconnect and every 15 min (last-seen kept while unreachable).
    version_advisory: Option<VersionAdvisory>,
    /// ADR 0006 §1: synced tables whose `CreateSyncTable` migration didn't finish on this
    /// device at launch (and that the drain's boot heal hasn't converted since). Their
    /// peers' rows wait in the quarantine; lane status asks for a restart. Usually empty.
    sync_table_setup_failures: Vec<String>,
    /// ADR 0006 §5.6: the workspace levels the relay last returned (persisted per
    /// workspace, so known before the relay answers), or `None` while no drain runs or no
    /// level is known yet. UX only: it enables features, never authorizes a push.
    relay_capability: Option<RelayCapabilityDto>,
}

/// The workspace's sync capability levels as lane status shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RelayCapabilityDto {
    /// The floor: the relay refuses a push of rows above this level.
    required: i32,
    /// The highest level a device asked the floor to rise to.
    requested: i32,
}

impl From<yapstack_common::sync::SyncCapabilityLevels> for RelayCapabilityDto {
    fn from(l: yapstack_common::sync::SyncCapabilityLevels) -> Self {
        Self {
            required: l.required_sync_capability,
            requested: l.requested_sync_capability,
        }
    }
}

/// A sync capability notice (ADR 0006 §5.4, §5.7), tagged on `kind`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SyncCapabilityNoticeDto {
    /// The relay refused this device's pull: the workspace floor is above this build's
    /// level. Only an app update clears it.
    UpdateRequired,
    /// Another device asked for a level this build doesn't have. A nudge, not a block.
    AnotherDeviceNeedsUpdate,
    /// This device's push is held behind a change that needs a higher floor, and the relay
    /// named the devices that must update (or be removed) first.
    WaitingForDevices { blockers: Vec<CapabilityBlockerDto> },
    /// This device's push is held because the relay predates the capability gate (it has no
    /// floor-raise route). Changes from other devices still arrive.
    RelayNeedsUpdate,
}

/// One device holding up a floor raise, as lane status shows it.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityBlockerDto {
    label: Option<String>,
    platform: Option<String>,
    /// RFC 3339 time of the device's last recorded pull.
    last_seen: String,
    /// The roster fingerprint, so the panel can offer the existing Remove; `None` when the
    /// device isn't in the current roster.
    fingerprint: Option<String>,
}

// ----- Typed relay connection probe (T025) -----
//
// `sync_probe` returns a TYPED result the redesigned Sync page branches on: reachability /
// TLS / not-a-relay are distinct error classes, and a version gap is advisory metadata on
// SUCCESS (never a failure). It is the ONLY relay-metadata call on the client.

/// Sentinel body for the probe. A 2xx counts as a YapStack relay ONLY if the body
/// deserializes here with BOTH `protocol_version` and `engine_version` present
/// (crates/yapstack-server/src/routes.rs `SyncInfoResponse` — note there is no
/// `server_version` field). serde treats a missing required field as a parse error, so
/// the caller maps a bare proxy 200 or a `{"res":"pong"}` health stub to `NotARelay`.
#[derive(Deserialize)]
struct RelayProbeBody {
    protocol_version: u32,
    engine_version: String,
    #[serde(default)]
    min_client_version: Option<String>,
}

/// `sync_probe` success payload (mirrors `RelayProbeOk` in `lib/sync.ts`).
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RelayProbeOk {
    engine_version: String,
    protocol_version: u32,
    /// Elapsed from request start to response head, milliseconds.
    latency_ms: u64,
    /// The URL actually probed after normalization, so the UI can echo/persist it.
    normalized_url: String,
    /// Populated ONLY when this client is older than the relay's published minimum.
    /// Advisory — the probe still succeeds ("update this app", never blocking, §0.3).
    version_advisory: Option<VersionAdvisory>,
}

/// Advisory that this client is behind the relay's published minimum (mirrors
/// `RelayVersionAdvisory` in `lib/sync.ts`). Rides on probe SUCCESS, never a failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VersionAdvisory {
    /// Minimum client version the relay publishes.
    min_client_version: String,
    /// Verbatim human-readable advisory line.
    raw: String,
}

/// Typed probe failure classes (mirrors `RelayProbeError` in `lib/sync.ts`). Serialized
/// tagged on `kind` (kebab-case) so TS can discriminate. Every variant carries the
/// verbatim `raw` detail — errors are surfaced to the user, never swallowed.
#[derive(Debug, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RelayProbeError {
    /// DNS failure / connection refused / timeout (5s budget), or TLS that could not be
    /// distinguished from a plain connect failure.
    Unreachable { raw: String },
    /// TLS certificate or handshake failure.
    TlsError { raw: String },
    /// An HTTP response arrived but this is not a YapStack relay: non-2xx status, or a 2xx
    /// whose body is missing the `protocol_version` + `engine_version` sentinel.
    NotARelay { raw: String },
}

// ----- crr_migrate on a COPY (deliverable F) -----

/// Path where the CRR-enabled sync copy of the library lives. Kept beside the
/// live DB so it shares the app data dir's backup/permissions posture.
fn sync_db_path(live_db: &Path) -> PathBuf {
    live_db.with_file_name("yapstack.sync.db")
}

/// Convert every `SYNC_TABLES` table that exists here but isn't a CRR yet (ADR 0006 §3):
/// one a `CreateSyncTable` migration created but didn't convert, when the migration's own
/// rerun at launch didn't finish it either (a backstop: a run can stop or fail between the
/// CREATE and the conversion). Rows
/// written to it in the meantime get clocks and are captured. Then every setup failure
/// whose migration's whole setup is now in place leaves lane status; one still missing an
/// index stays until a restart reruns its migration.
///
/// Takes the write turn: it rebuilds tables on the drain's connection while the app's
/// writer is live. NON-FATAL, like [`heal_crr_trigger_arity`]: a failure is logged and the
/// drain starts anyway, and peers' rows for the table wait in the quarantine.
fn heal_unconverted_sync_tables(
    conn: &Connection,
    failures: &crate::db_service::SyncTableSetupFailures,
) {
    let converted = {
        let _turn = yapstack_common::write_turnstile::WriteTurnstile::process().acquire();
        schema::ensure_sync_tables_crr(conn)
    };
    match converted {
        Ok(tables) if tables.is_empty() => {}
        Ok(tables) => tracing::warn!(
            "sync: converted {} synced table(s) a migration left unconverted: {}",
            tables.len(),
            tables.join(", ")
        ),
        Err(e) => tracing::error!("sync: converting unconverted synced tables failed: {e}"),
    }
    failures.resolve_landed(conn);
}

/// Ready the drain's own connection before its first cycle: the outbox table, then the
/// boot heals in order (unconverted synced tables, out-of-band columns, stale triggers).
/// Only a missing outbox table stops the drain; the heals log and carry on.
fn prepare_drain_connection(
    conn: &Connection,
    failures: &crate::db_service::SyncTableSetupFailures,
) -> Result<(), String> {
    outbox::ensure_outbox_table(conn).map_err(|e| format!("outbox table: {e}"))?;
    // ADR 0006 §3: first finish any synced table a migration created without
    // converting, so the passes below and the first cycle see it as a CRR.
    heal_unconverted_sync_tables(conn, failures);
    // F2 boot-time self-heal: this connection has the crsql extension loaded and
    // the live DB is CRR-prepared by the time any drain starts (start_drain_if_enabled
    // guarantees cutover ran; enable/re-login likewise). A DB that was CRR-prepared by
    // a build PRIOR to the cutover fix above — or that gains new OUT_OF_BAND_ALTERS
    // entries in a future update — is missing those CRR-tracked columns, so every
    // incoming change for them quarantines (is_unknown_column) and never replays. Apply
    // the codified alters here once, on the drain's own connection, BEFORE the loop:
    // idempotent (skips columns that already exist), and the very next replay_pending
    // cycle then recovers all previously quarantined changes automatically. No separate
    // replay trigger is needed.
    // Both repairs change tables, so no save may run meanwhile.
    let _turn = yapstack_common::write_turnstile::WriteTurnstile::process().acquire();
    if let Err(e) = schema::apply_out_of_band_alters(conn) {
        // Non-fatal: a failure here leaves the pre-existing (quarantining) behaviour
        // rather than aborting the drain. Log loudly so it is not silent.
        tracing::error!("sync drain: out-of-band alter self-heal failed: {e}");
    }
    // Boot-time TRIGGER-ARITY self-heal, immediately after the column self-heal
    // above and for the same reason: a device CRR-prepared by an older build can
    // carry a column that was added by a BARE `ALTER TABLE ... ADD COLUMN` (the
    // frontend did that before the db.ts CRR gate landed) instead of through the
    // crsql alter dance. cr-sqlite accepts the bare ALTER but does not regenerate
    // the AFTER UPDATE trigger, so the trigger keeps passing the OLD column list
    // while `crsql_after_update` expects the NEW one — every direct UPDATE then
    // dies with "expected N values, got M" (the owner's segment edit / soft-delete
    // / hide failure). `apply_out_of_band_alters` cannot fix it: it skips columns
    // that already exist. This pass detects the drift and rebuilds the machinery
    // for the CURRENT shape, with no schema change and no sync-state reset.
    heal_crr_trigger_arity(conn);
    Ok(())
}

// ----- Enable-time CRR cutover (Option A′ final stage, A3) -----
//
// The copy architecture is gone: `sync_enable` (and the already-enabled migration on
// drain start) turn the LIVE `yapstack.db` INTO the cr-sqlite CRR database, so the
// drain captures every write the UI makes. The proven A1-spike sequence is:
//   1. idempotency gate  2. VACUUM INTO live→staging  3. CRRify staging (crr_migrate +
//   cascade_gc + enforce_uniqueness + mark_prepared + reset watermarks), then carry over
//   what the app wrote meanwhile: once while it keeps writing, and once more holding the
//   write turn, so every later write waits for step 8  4. quiesce + drop ALL live handles
//   5. remove stale sidecars  6. atomic rename live→backup, staging→live  7. reopen pool
//   8. assert row counts == pre-swap and that the old file holds nothing newer; on ANY
//   failure roll back (backup→live) and report verbatim. Only then do waiting writes run.
// Extension-less writes to CRR tables fail loudly (never corrupt) — the safety net.

/// The pre-cutover backup of the live DB — the escape hatch (§5). Kept forever;
/// NEVER auto-deleted. Restore by copying it back over `yapstack.db` with sync off.
fn backup_db_path(live_db: &Path) -> PathBuf {
    live_db.with_file_name("yapstack.db.pre-sync-backup")
}

/// Scratch path for the CRRified staging copy built during a cutover.
fn cutover_staging_path(live_db: &Path) -> PathBuf {
    live_db.with_file_name("yapstack.db.crr-staging")
}

// ----- Durable cutover journal + crash-safe boot recovery (F1) -----
//
// The cutover swaps two files with two non-atomic `rename`s (live→backup, then
// staging→live). A crash BETWEEN them leaves the live path MISSING, which — before
// this journal — let `DbService::open` create an empty DB on next boot and the
// auto-cutover then delete the leftovers, silently destroying the library.
//
// Fix: write a durable journal BEFORE the first rename and fsync the directory after
// each rename. On next boot, `recover_interrupted_cutover` runs BEFORE `DbService::open`
// and derives the correct outcome from the JOURNAL (not from mere file presence),
// completing or rolling back the interrupted swap. The journal is removed only after
// the swap is fully verified. Recovery is total: every reachable disk state has a
// defined outcome that never deletes the last copy of user data.

/// Path of the durable cutover journal. Its presence at boot means a cutover was
/// interrupted and must be recovered before the DB is opened.
fn cutover_journal_path(live_db: &Path) -> PathBuf {
    live_db.with_file_name(yapstack_schema::paths::CUTOVER_JOURNAL_FILE)
}

const CUTOVER_JOURNAL_VERSION: u32 = 1;

/// Which non-atomic step the cutover had reached when the journal was last written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum CutoverPhase {
    /// Journal written; the first rename (live→backup) is NOT yet confirmed durable.
    SwapStarted,
    /// live→backup confirmed + dir fsynced; staging→live NOT yet confirmed.
    BackupMoved,
    /// staging→live confirmed + dir fsynced; only verify/cleanup remained.
    SwapCompleted,
}

/// The durable source of truth for cutover recovery. Content markers (pre-swap
/// per-table row counts + the live file size) let recovery validate a staging
/// candidate before completing the swap onto it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CutoverJournal {
    version: u32,
    phase: CutoverPhase,
    live_file: String,
    backup_file: String,
    staging_file: String,
    /// Per-user-table row counts captured from the ORIGINAL live DB before the swap.
    pre_counts: Vec<(String, i64)>,
    /// The original live file's size in bytes (a cheap secondary content marker).
    live_size: u64,
}

/// The bare file name of `p` (the journal records names, not absolute paths).
fn file_name_string(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// fsync a file's contents + metadata to stable storage.
///
/// The handle MUST be opened for WRITE. On Windows `sync_all` calls
/// `FlushFileBuffers`, which the kernel only honours on a handle holding
/// `GENERIC_WRITE`; a read-only handle returns `ERROR_ACCESS_DENIED` (os error 5).
/// On unix fsync on a read-only fd is legal, which is why a read-only open passed
/// every macOS test yet broke the live Windows cutover — do NOT "simplify" this back
/// to `File::open`. `write(true)` opens existing content without truncating.
fn fsync_file(path: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .sync_all()
}

/// fsync a directory entry so a `rename`/create/remove within it is durable. On unix
/// we open+fsync the directory. On non-unix (Windows) std cannot fsync a directory;
/// this is a documented best-effort no-op — NTFS journals metadata and `MoveFileEx`
/// renames are atomic, and boot recovery re-derives truth from the journal regardless.
fn fsync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// fsync the directory that holds the live DB (best-effort — logged, never fatal).
fn fsync_live_dir(live_db: &Path) {
    if let Some(dir) = live_db.parent() {
        let _ = fsync_dir(dir);
    }
}

/// Durably write (or overwrite) the cutover journal: write to a temp file, fsync it,
/// atomically rename it over the journal path, then fsync the directory.
fn write_journal(live_db: &Path, journal: &CutoverJournal) -> Result<(), String> {
    let path = cutover_journal_path(live_db);
    let mut tmp_os = path.clone().into_os_string();
    tmp_os.push(".tmp");
    let tmp = PathBuf::from(tmp_os);
    let bytes = serde_json::to_vec(journal).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    fsync_file(&tmp).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    fsync_live_dir(live_db);
    Ok(())
}

/// Read + parse the cutover journal, if one exists and is well-formed.
fn read_journal(live_db: &Path) -> Option<CutoverJournal> {
    let bytes = std::fs::read(cutover_journal_path(live_db)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Remove the cutover journal (its absence tells the next boot there is nothing to do).
///
/// Non-fatal, but never silent: an undeletable journal (a Windows sharing violation, a
/// read-only attribute) makes EVERY subsequent boot re-enter recovery. Recovery is
/// idempotent on the healthy states — journal present + live present is a "nothing to
/// restore" info branch — so the loop is harmless, and this warning is its only
/// observable symptom.
fn remove_journal(live_db: &Path) {
    let path = cutover_journal_path(live_db);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!(
            "sync: could not remove the cutover journal {}: {e} — every boot will re-enter \
             (idempotent) cutover recovery until it is gone",
            path.display()
        ),
    }
    fsync_live_dir(live_db);
}

/// Move a DB file (and any `-wal`/`-shm` sidecars) aside, NEVER deleting it (F1.3).
fn move_db_aside(from: &Path, to: &Path) -> std::io::Result<()> {
    rename_when_free(from, to, &|| {})?;
    for ext in ["-wal", "-shm"] {
        let mut f = from.as_os_str().to_owned();
        f.push(ext);
        let mut t = to.as_os_str().to_owned();
        t.push(ext);
        let (fp, tp) = (PathBuf::from(f), PathBuf::from(t));
        if fp.exists() {
            let _ = std::fs::rename(&fp, &tp);
        }
    }
    Ok(())
}

/// A monotonic-ish suffix (seconds since epoch) for a moved-aside backup filename.
fn timestamp_suffix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Crash-safe copy of `src` INTO the live path, KEEPING `src` (used to restore a
/// backup we must preserve forever): stale live sidecars are cleared, the copy lands
/// via a temp file + atomic rename, and the directory is fsynced.
fn copy_into_live(src: &Path, live: &Path) -> std::io::Result<()> {
    remove_sidecars(live);
    let mut tmp_os = live.as_os_str().to_owned();
    tmp_os.push(".recover-tmp");
    let tmp = PathBuf::from(tmp_os);
    let _ = std::fs::remove_file(&tmp);
    std::fs::copy(src, &tmp)?;
    // `std::fs::copy` reproduces the SOURCE's permission bits, including the Windows
    // read-only attribute. `fsync_file` (and every later DB write) opens for WRITE, so a
    // read-only backup would make this restore fail with ACCESS_DENIED on every boot.
    // Clear it on the temp copy before the fsync + rename.
    clear_readonly(&tmp)?;
    fsync_file(&tmp)?;
    rename_when_free(&tmp, live, &|| {})?;
    fsync_live_dir(live);
    Ok(())
}

/// Make `path` writable by its OWNER, undoing a read-only attribute that a
/// `std::fs::copy` carried over from its source. Split per platform deliberately:
/// `Permissions::set_readonly(false)` is the only way to drop the Windows attribute, but
/// on unix it would widen the DB to world-writable, so there we add just the owner bit.
fn clear_readonly(path: &Path) -> std::io::Result<()> {
    let perms = std::fs::metadata(path)?.permissions();
    if !perms.readonly() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(perms.mode() | 0o600))
    }
    #[cfg(not(unix))]
    {
        let mut perms = perms;
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(path, perms)
    }
}

/// Move `src` (a scratch staging file, safe to consume) INTO the live path atomically.
fn rename_into_live(src: &Path, live: &Path) -> std::io::Result<()> {
    remove_sidecars(live);
    rename_when_free(src, live, &|| {})?;
    fsync_live_dir(live);
    Ok(())
}

/// Tri-state file presence. `Path::exists()` collapses a metadata ERROR into `false`,
/// which is the dangerous answer here: a live DB that is PRESENT but momentarily
/// unreadable (a Windows AV/indexer lock, an access-denied ACL) would read as MISSING
/// and be "recovered" over with a stale backup. Recovery must take NO destructive action
/// on `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presence {
    Present,
    Absent,
    Unknown,
}

/// Probe `p` with `try_exists`, mapping (and logging) a metadata error to `Unknown`.
fn presence(p: &Path) -> Presence {
    match p.try_exists() {
        Ok(true) => Presence::Present,
        Ok(false) => Presence::Absent,
        Err(e) => {
            tracing::error!(
                "sync recovery: cannot determine whether {} exists: {e} — treating its state as INDETERMINATE",
                p.display()
            );
            Presence::Unknown
        }
    }
}

/// True if `p` is definitely there (an indeterminate probe is NOT a usable copy).
fn definitely_present(p: &Path) -> bool {
    presence(p) == Presence::Present
}

/// True if any cutover recovery artifact is present beside the live DB. An
/// indeterminate probe counts as PRESENT: this only ever gates the F1.4 refusal, and
/// refusing a cutover is the non-destructive answer.
fn recovery_artifacts_present(live_db: &Path) -> bool {
    [
        cutover_journal_path(live_db),
        backup_db_path(live_db),
        cutover_staging_path(live_db),
    ]
    .iter()
    .any(|p| presence(p) != Presence::Absent)
}

/// True if the live DB holds zero rows in every SYNC table — the signature of a
/// freshly-auto-created DB (a genuine empty library, or the empty DB `DbService::open`
/// would create over an interrupted swap). SYNC tables (not all-user-tables) are used
/// deliberately: FTS `%_config` shadow tables always carry a version row, so an
/// all-tables check is never zero even on a brand-new DB. Unreadable/absent → treated
/// as empty (never cut over).
fn live_has_no_user_rows(live_db: &Path) -> bool {
    match synced_table_row_counts(live_db) {
        Ok(counts) => counts.iter().all(|(_, n)| *n == 0),
        Err(_) => true,
    }
}

/// Complete or roll back an interrupted cutover from its durable journal (F1.2).
///
/// MUST run at boot BEFORE `DbService::open`, which would otherwise create an empty
/// DB over a mid-swap state. Dead simple + total by construction: every reachable
/// disk state maps to a defined outcome that NEVER deletes the last copy of user data.
///
/// Decision table (live/backup/staging are the three DB paths; "staging valid" means
/// it exists and its per-user-table row counts match the journal's pre-swap marker):
///
/// ```text
/// NO journal:
///   live present                        -> normal boot, do nothing.
///   live MISSING, backup present        -> restore backup->live (copy; keep backup).
///   live MISSING, staging present only  -> restore staging->live (rename; only copy).
///   live MISSING, nothing present       -> genuinely fresh; do nothing.
/// journal SwapStarted, live present     -> first rename never landed; ORIGINAL data is
///                                          at live -> do nothing (drop journal).
/// journal SwapStarted(live missing) or BackupMoved:
///   live present                        -> second rename landed; swap done, keep backup.
///   live missing, staging valid         -> complete: rename staging->live.
///   live missing, staging bad, backup   -> roll back: restore backup->live.
///   live missing, nothing usable        -> leave as-is (should be unreachable).
/// journal SwapCompleted:
///   live present                        -> done; keep backup.
///   live missing, backup present        -> restore backup->live.
///   live missing, staging valid         -> complete: rename staging->live.
/// ```
///
/// In every branch the journal is removed at the end (the only thing deleted), unless a
/// restore failed: the live DB is then still missing while a copy of it exists. That is an
/// `Err` with what to tell the user. The caller must not open the DB, which would create an
/// empty one, and the journal is kept for the next launch to try again.
///
/// One state is outside the table: the live path cannot be PROBED at all (a metadata
/// error). That is indeterminate, not missing, so recovery does nothing whatsoever —
/// including leaving the journal in place for the next boot.
pub fn recover_interrupted_cutover(live_db: &Path) -> Result<(), String> {
    let backup = backup_db_path(live_db);
    let staging = cutover_staging_path(live_db);

    let live = presence(live_db);
    if live == Presence::Unknown {
        tracing::error!(
            "sync recovery: the live DB at {} could not be probed — taking NO recovery action \
             (a present-but-locked DB must never be replaced by a backup); the journal is kept \
             for the next boot",
            live_db.display()
        );
        return Ok(());
    }

    match read_journal(live_db) {
        Some(journal) => {
            recover_from_journal(
                live_db,
                &backup,
                &staging,
                &journal,
                live == Presence::Present,
            );
        }
        None => {
            // No journal. The only dangerous no-journal state is a MISSING live while a
            // recovery copy exists (e.g. the journal write itself was lost). NEVER let the
            // app proceed to create an empty live — restore the best available copy.
            if live == Presence::Absent {
                if definitely_present(&backup) {
                    restore_or_report(&backup, live_db, copy_into_live); // keep the backup
                } else if definitely_present(&staging) {
                    restore_or_report(&staging, live_db, rename_into_live); // the only copy
                }
                // else: genuinely fresh (no data anywhere) — nothing to recover.
            }
        }
    }

    if !definitely_present(live_db) && (definitely_present(&backup) || definitely_present(&staging))
    {
        return Err(format!(
            "Turning on sync was interrupted, and YapStack couldn't put your library back. \
             Nothing is lost: it's in {}.\n\nCheck that the disk isn't full and no other program \
             is using that folder, then open YapStack again.",
            live_db.parent().unwrap_or(live_db).display()
        ));
    }
    // The interrupted cutover is resolved: the journal is the ONLY thing deleted.
    remove_journal(live_db);
    Ok(())
}

/// The journal-driven half of [`recover_interrupted_cutover`]. See its decision table.
fn recover_from_journal(
    live_db: &Path,
    backup: &Path,
    staging: &Path,
    journal: &CutoverJournal,
    live_present: bool,
) {
    // "staging valid": it exists AND its user-table row counts match the pre-swap marker.
    let staging_valid = definitely_present(staging)
        && all_user_table_row_counts(staging)
            .map(|c| c == journal.pre_counts)
            .unwrap_or(false);

    match journal.phase {
        // First rename never confirmed AND the original is still at live → nothing to do.
        CutoverPhase::SwapStarted if live_present => {
            tracing::info!(
                "sync recovery: interrupted cutover (SwapStarted) — live DB intact, nothing to restore"
            );
        }
        // SwapStarted-with-live-missing (crash before the phase advance) OR BackupMoved:
        // the first rename landed; the second did not confirm.
        CutoverPhase::SwapStarted | CutoverPhase::BackupMoved => {
            if live_present {
                // BackupMoved but live present → the second rename actually completed.
                tracing::info!(
                    "sync recovery: interrupted cutover — swap already completed; keeping backup"
                );
            } else if staging_valid {
                tracing::warn!("sync recovery: completing interrupted cutover (staging→live)");
                restore_or_report(staging, live_db, rename_into_live);
            } else if definitely_present(backup) {
                tracing::warn!(
                    "sync recovery: staging missing/invalid — rolling interrupted cutover back (backup→live)"
                );
                restore_or_report(backup, live_db, copy_into_live);
            } else {
                tracing::error!(
                    "sync recovery: interrupted cutover with no usable copy of the live DB — leaving disk as-is"
                );
            }
        }
        // Second rename confirmed; only verify/cleanup remained.
        CutoverPhase::SwapCompleted => {
            if live_present {
                tracing::info!("sync recovery: interrupted cutover (SwapCompleted) — live present, keeping backup");
            } else if definitely_present(backup) {
                tracing::warn!("sync recovery: live vanished post-swap — restoring backup→live");
                restore_or_report(backup, live_db, copy_into_live);
            } else if staging_valid {
                restore_or_report(staging, live_db, rename_into_live);
            }
        }
    }
}

/// Run a restore (`copy_into_live` / `rename_into_live`) and, on failure, say LOUDLY
/// which path still holds the user's data. These call sites used to swallow the error
/// with `let _ =`, so a Windows sharing violation or a read-only source left the live
/// DB missing with no trace of why.
fn restore_or_report(src: &Path, live_db: &Path, restore: fn(&Path, &Path) -> std::io::Result<()>) {
    if let Err(e) = restore(src, live_db) {
        tracing::error!(
            "sync recovery: CRITICAL — restoring {} → {} failed: {e}; your data is intact at \
             {} and nothing was deleted",
            src.display(),
            live_db.display(),
            src.display()
        );
    }
}

/// Per-table row counts for every synced table (read-only). Used to assert the swap
/// preserved data exactly (step 7). Sorted for a stable comparison.
fn synced_table_row_counts(db: &Path) -> rusqlite::Result<Vec<(String, i64)>> {
    let conn = Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )?;
    let _ = conn.busy_timeout(AD_HOC_BUSY_TIMEOUT);
    let mut out = Vec::new();
    for t in schema::SYNC_TABLES {
        // A table may legitimately be absent on an old dev DB; treat as 0 rows.
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
                [t],
                |_| Ok(()),
            )
            .is_ok();
        let n: i64 = if exists {
            conn.query_row(&format!("SELECT count(*) FROM \"{t}\""), [], |r| r.get(0))?
        } else {
            0
        };
        out.push((t.to_string(), n));
    }
    out.sort();
    Ok(out)
}

/// Bring the cutover copy up to date with the live DB. `copied` is what the copy's rows hashed
/// to when it last matched the live DB. Ordinary SQL on purpose: the copy's triggers record the
/// changes for sync and update the search index. Reads the live DB only, in one snapshot,
/// and returns that snapshot's hashes.
fn catch_up_copy(
    copy: &Connection,
    live_db: &Path,
    copied: &RowHashes,
) -> rusqlite::Result<RowHashes> {
    // Rows arrive as the live DB already settled them, so a foreign key has nothing to do.
    copy.execute_batch("PRAGMA foreign_keys=OFF;")?;
    copy.execute("ATTACH ?1 AS live", [live_db.to_string_lossy()])?;
    let tx = copy.unchecked_transaction()?;
    let saved = row_hashes(&tx, "live")?;
    for (table, rows) in &saved {
        // The live table's columns. The copy can have more.
        let columns: Vec<(String, bool)> = tx
            .prepare("SELECT '\"' || name || '\"', pk FROM pragma_table_info(?1, 'live')")?
            .query_map([table], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let names: Vec<&str> = columns.iter().map(|(c, _)| c.as_str()).collect();
        let names = names.join(", ");
        let (key, values): (Vec<_>, Vec<_>) = columns.iter().partition(|(_, in_key)| *in_key);
        let key: Vec<&str> = key.iter().map(|(c, _)| c.as_str()).collect();
        let values: Vec<String> = values
            .iter()
            .map(|(c, _)| format!("{c} = excluded.{c}"))
            .collect();

        let mut save = tx.prepare(&format!(
            "INSERT INTO main.\"{table}\" ({names}) \
             SELECT {names} FROM live.\"{table}\" WHERE rowid = ?1 \
             ON CONFLICT ({}) DO UPDATE SET {}",
            key.join(", "),
            values.join(", ")
        ))?;
        let before = copied.get(table);
        for (rowid, hash) in rows {
            if before.and_then(|b| b.get(rowid)) != Some(hash) {
                save.execute([rowid])?;
            }
        }
        // The copy now has every live row; any it has besides were deleted meanwhile.
        let in_copy: i64 =
            tx.query_row(&format!("SELECT count(*) FROM main.\"{table}\""), [], |r| {
                r.get(0)
            })?;
        if in_copy > rows.len() as i64 {
            tx.execute(
                &format!(
                    "DELETE FROM main.\"{table}\" \
                     WHERE ({0}) NOT IN (SELECT {0} FROM live.\"{table}\")",
                    key.join(", ")
                ),
                [],
            )?;
        }
    }
    tx.commit()?;
    copy.execute_batch("DETACH live;")?;
    Ok(saved)
}

/// How long the cutover waits for reads already running when it starts the swap. An agent's
/// call holds nothing the cutover waits on until its first read has its lock, which can take
/// up to the 10-second `yapstack_schema::BUSY_TIMEOUT`; from then on it has a 2-second lock
/// wait and a 3-second budget. A call still waiting for that first lock when the hold starts
/// waits for the hold instead and then finds the journal.
const READERS_FINISH_WITHIN: Duration = Duration::from_secs(6);

/// Wait up to `wait` until no other connection has `db` open, then keep every other one out
/// until the returned connection is dropped. Every connection to a WAL database holds a shared
/// lock on the file for as long as it is open, between statements too; a connection in
/// exclusive locking mode needs the file to itself before it can read, and then keeps that
/// lock. It changes nothing in the file. Dropping it deletes `db`'s `-wal` by name.
fn keep_readers_out(db: &Path, wait: Duration) -> rusqlite::Result<Connection> {
    let only = Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    only.busy_timeout(wait)?;
    only.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    only.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })?;
    Ok(only)
}

/// Discard the legacy copy-architecture database (`yapstack.sync.db`) and its stale
/// `_yapstack_sync_meta` watermarks. Uniform-reset (§3): the pre-cutover copy on an
/// already-enabled device holds merged data that is discarded and re-pulled into the
/// now-CRR live DB (where it is finally visible). Idempotent / best-effort.
fn discard_legacy_sync_copy(live_db: &Path) {
    let legacy = sync_db_path(live_db);
    if legacy.exists() {
        tracing::info!(
            "sync: discarding legacy copy-architecture DB at {} (data re-captured/re-pulled into the CRR live DB)",
            legacy.display()
        );
    }
    remove_db_files(&legacy);
}

/// The points of the cutover where a test can write to the library or inject a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CutoverStep {
    /// The next thing is the VACUUM INTO.
    BeforeVacuum,
    /// Right after the VACUUM INTO, with the app still writing. A failure here leaves the
    /// live DB byte-identical and produces no backup.
    AfterVacuum,
    /// The copy has caught up once, and the app is still writing.
    BeforeHold,
    /// The copy holds everything the app has saved, and later writes are waiting.
    CaughtUp,
    /// After the staging→live rename + reopen. A failure here exercises the backup→live
    /// rollback that restores the byte-identical original live DB.
    AfterRename,
    /// Windows refused one of the two renames because another program has the file open. The
    /// rename is about to be tried again; a failure here is ignored.
    RenameHeld,
    /// BETWEEN the two renames (live→backup done, staging→live not started). A failure here
    /// does NOT roll back: it leaves the mid-swap state on disk, as a crash would, for the
    /// journal + `recover_interrupted_cutover` to resolve (F1).
    BetweenRenames,
}

/// Perform the enable-time CRR cutover on the LIVE DB. See the module section above
/// for the full sequence. Idempotent: a no-op (returns `Ok`) if the live DB is
/// already CRR-prepared. On ANY failure the live DB is restored byte-identically and
/// the verbatim error is returned; the app's DB pool is always left reopened.
/// `_yapstack_sync_meta` key recording which TENANT the live DB's sync watermarks + outbox
/// currently belong to (item 1). The watermarks in `state.rs` are tenant-agnostic, so without
/// this a sign-out → sign-in as a DIFFERENT account would keep account A's stale watermark and
/// silently zero-sync account B (and, worse, replay B's pulls against A's outbox). Compared to
/// the signed-in `session.tenant_id` at every enable / boot; a mismatch resets the sync state.
const K_BOUND_TENANT: &str = "bound_tenant_id";

/// Reset the DB's sync state to a clean slate for a NEW account binding (item 1): a full
/// re-pull and full re-push from zero plus an emptied outbox (so account A's un-acked
/// ciphertext is never uploaded under account B's tenant AAD). Idempotent; safe to call
/// repeatedly.
fn reset_sync_state_for_new_binding(conn: &Connection) -> Result<(), String> {
    state::set_pull_watermark(conn, 0).map_err(|e| e.to_string())?;
    state::set_push_watermark(conn, 0).map_err(|e| e.to_string())?;
    // The outbox table may not exist yet on a never-drained DB; ensure it, then empty it.
    outbox::ensure_outbox_table(conn).map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM _yapstack_outbox", [])
        .map_err(|e| e.to_string())?;
    yapstack_sync::relay_history::reset(conn).map_err(|e| e.to_string())?;
    Ok(())
}

/// Hand the whole library to another account: what other devices wrote, and the recordings
/// already uploaded to the old one. Rows held for an app update are part of the library and
/// go too; the old account's unreadable changesets are not.
fn send_library_to_new_account(
    conn: &Connection,
    downloaded_audio: &Path,
) -> Result<(), yapstack_sync::SyncError> {
    yapstack_sync::relay_history::send_whole_library(conn)?;
    outbox::clear_crypto_quarantine(conn)?;
    yapstack_sync::audio::upload_everything_again(
        conn,
        &yapstack_sync::audio::downloaded_parts(downloaded_audio),
    )
}

/// Bind the live DB to `session_tenant` and reset its sync state on an account SWITCH (item 1).
/// Compares the DB's recorded [`K_BOUND_TENANT`] to the current session's tenant; on a mismatch
/// (including a first-ever bind, or a DB last synced as a different account) it resets the
/// watermarks + outbox and records the new binding. On a MATCH it is a no-op, so a routine
/// re-enable / boot on the SAME account preserves the watermark (no wasteful full re-sync).
///
/// This is the item-1 reset the SPEC places in `sync_enable` and the boot drain-spawn path,
/// OUTSIDE the `live_is_crr_prepared` idempotency gate — the staging-block reset inside
/// `perform_cutover` is skipped on an already-CRR DB, so the account-switch reset must live
/// here, keyed on the explicit session tenant.
fn reconcile_account_binding(live_db: &Path, session_tenant: Uuid) -> Result<(), String> {
    let db = CrsqlDb::open(live_db).map_err(|e| e.to_string())?;
    let conn = db.conn();
    state::ensure_meta_table(conn).map_err(|e| e.to_string())?;
    let bound = state::get_meta(conn, K_BOUND_TENANT).map_err(|e| e.to_string())?;
    if bound.as_deref() != Some(session_tenant.to_string().as_str()) {
        tracing::info!(
            "sync: live DB account binding changed (was {:?}, now {}) — resetting watermarks + outbox",
            bound,
            session_tenant
        );
        reset_sync_state_for_new_binding(conn)?;
        if bound.is_some() {
            send_library_to_new_account(conn, &fetch_cache_dir(live_db))
                .map_err(|e| e.to_string())?;
        }
        state::set_meta(conn, K_BOUND_TENANT, &session_tenant.to_string())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn perform_cutover(
    live_db: &Path,
    db_service: &crate::db_service::DbServiceState,
) -> Result<(), String> {
    cutover_with_steps(live_db, db_service, &|_| Ok(()))
}

fn cutover_with_steps(
    live_db: &Path,
    db_service: &crate::db_service::DbServiceState,
    at_step: &dyn Fn(CutoverStep) -> Result<(), String>,
) -> Result<(), String> {
    // Two runs would share the staging file and the journal. A second one (the setup dialog
    // closed and opened again) waits here, then finds the work done in step 1.
    static RUNNING: Mutex<()> = Mutex::new(());
    let _only_run = RUNNING.lock().unwrap_or_else(|e| e.into_inner());

    // Step 1: idempotency gate. An already-CRR live DB just needs its legacy copy gone.
    // An INDETERMINATE probe refuses outright: re-running the cutover would swap the file
    // and zero the watermarks on a DB we cannot prove needs it.
    match live_is_crr_prepared(live_db) {
        Ok(true) => {
            discard_legacy_sync_copy(live_db);
            // Item 1: the staging-block watermark reset below is skipped on the idempotency path, but
            // `reconcile_account_binding` runs immediately after `perform_cutover` on BOTH production
            // paths (`sync_enable`, `start_drain_if_enabled`) and resets+binds on any tenant mismatch
            // — including a missing (None) binding — so no separate unbound-reset is needed here.
            return Ok(());
        }
        Ok(false) => {}
        Err(e) => {
            return Err(format!(
                "cutover refused: could not determine whether the live database is already \
                 sync-prepared ({e}). It may be locked by another program (antivirus, a backup \
                 agent); close it and try again."
            ))
        }
    }

    // F1.4 empty-live guard (belt-and-suspenders on top of boot recovery): refuse to cut
    // over a live DB that looks freshly auto-created while recovery artifacts still exist —
    // that exact pattern (an empty live created by DbService::open after an interrupted
    // swap) is the data-loss trap. Boot recovery should have run first; if we still see
    // this, surface an error rather than enshrining the empty DB as the new sync DB.
    if recovery_artifacts_present(live_db) && live_has_no_user_rows(live_db) {
        return Err(
            "cutover refused: the live database looks freshly created while cutover recovery \
             artifacts (journal/backup/staging) are present. Restart the app so boot recovery \
             can restore your data before enabling sync."
                .to_string(),
        );
    }

    let staging = cutover_staging_path(live_db);
    let backup = backup_db_path(live_db);
    remove_db_files(&staging); // clear any partial staging from a prior aborted run

    // Until the row counts are compared again in step 8, or the swap is abandoned.
    let _renumbering_paused = db_service.pause_renumbering();

    at_step(CutoverStep::BeforeVacuum)?;

    // Step 2 (spike): VACUUM INTO reads the live DB and writes a fresh compacted copy;
    // the live DB is never opened for write. The rows are hashed from the copy itself, so
    // step 3b compares the live DB with what was really copied.
    let copied = copy_library(live_db, &staging)?;

    if let Err(e) = at_step(CutoverStep::AfterVacuum) {
        remove_db_files(&staging);
        return Err(e);
    }

    // Step 3: transform the staging copy into CRR form, reinstate the app-layer
    // invariants, reset watermarks to zero (§3 uniform reset), catch up with the live DB,
    // checkpoint, drop handle.
    let prep = (|| {
        let db = CrsqlDb::open(&staging).map_err(|e| e.to_string())?;
        let conn = db.conn();
        convert_library(conn)?;
        // Step 3b: the app has been writing to the live DB all along. Carry those writes over
        // while it goes on, then the last few with the write turn held. Every writer of the
        // file takes that turn, so from here until it is released, when this function is done
        // with the swap or has put the original back, a write waits instead of landing in the
        // file about to be replaced.
        let catch_up = |copied: &RowHashes| {
            catch_up_copy(conn, live_db, copied).map_err(|e| format!("catch up: {e}"))
        };
        let copied = catch_up(&copied)?;
        at_step(CutoverStep::BeforeHold)?;
        let writes_held = yapstack_common::write_turnstile::WriteTurnstile::process().acquire();
        let saved = catch_up(&copied)?;
        // Pre-swap counts across ALL user tables (F5) — the data-preservation oracle and the
        // journal's content marker.
        let pre_counts =
            all_user_table_row_counts(live_db).map_err(|e| format!("pre-swap row counts: {e}"))?;
        // Step 4a: merge the -wal into the file before we drop the handle + rename.
        // F2: the checkpoint result is load-bearing — verify a FULL checkpoint (busy=0,
        // 0 frames remaining) before we later force-remove the staging sidecars, or we
        // would silently drop un-checkpointed frames.
        // `log`/`checkpointed` are -1 when the DB is NOT in WAL mode (staging comes from
        // `VACUUM INTO`, whose target defaults to rollback-journal mode) — that means
        // there is no -wal to fold, which is fine. Only `busy != 0` (a lock blocked it) or
        // `log > 0` (frames still in an active -wal) indicate a non-self-contained file.
        let (busy, log, ckpt): (i64, i64, i64) = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(|e| e.to_string())?;
        if busy != 0 || log > 0 {
            return Err(format!(
                "staging checkpoint incomplete (busy={busy}, log_frames={log}, checkpointed={ckpt})"
            ));
        }
        Ok((writes_held, saved, pre_counts))
    })();
    let (_writes_held, saved, pre_counts) = match prep {
        Ok(prepared) => prepared,
        Err(e) => {
            remove_db_files(&staging);
            return Err(format!(
                "cutover staging prep failed (live DB untouched): {e}"
            ));
        }
    };

    if let Err(e) = at_step(CutoverStep::CaughtUp) {
        remove_db_files(&staging);
        return Err(e);
    }

    // Step 4b: quiesce + drop ALL live handles so the file can be renamed.
    if let Err(e) = db_service.close_for_swap() {
        let _ = db_service.reopen();
        remove_db_files(&staging);
        return Err(format!("cutover could not quiesce the DB pool: {e}"));
    }

    // Step 5b: preserve any pre-existing backup by MOVING it aside with a timestamp
    // suffix — NEVER delete a backup without positive proof it is stale (F1.3). Disk is
    // cheap; a user's transcripts are not. The "kept forever, never auto-deleted" promise
    // now holds.
    if backup.exists() {
        let aside = live_db.with_file_name(format!(
            "yapstack.db.pre-sync-backup.{}",
            timestamp_suffix()
        ));
        tracing::info!(
            "sync: pre-existing backup found — moving it aside to {} (never deleted)",
            aside.display()
        );
        if let Err(e) = move_db_aside(&backup, &aside) {
            // Going on would rename the live DB over that backup.
            let _ = db_service.reopen();
            remove_db_files(&staging);
            return Err(swap_error(
                &e,
                format!("cutover could not move the earlier backup aside (live DB in place): {e}"),
            ));
        }
    }

    // Step 5c: DURABLE CUTOVER JOURNAL (F1.1). Written + fsynced BEFORE the first rename.
    // From here on, boot recovery — not file presence — is the source of truth: a crash
    // between the two renames is completed or rolled back by `recover_interrupted_cutover`.
    let mut journal = CutoverJournal {
        version: CUTOVER_JOURNAL_VERSION,
        phase: CutoverPhase::SwapStarted,
        live_file: file_name_string(live_db),
        backup_file: file_name_string(&backup),
        staging_file: file_name_string(&staging),
        pre_counts: pre_counts.clone(),
        live_size: std::fs::metadata(live_db).map(|m| m.len()).unwrap_or(0),
    };
    if let Err(e) = write_journal(live_db, &journal) {
        let _ = db_service.reopen();
        remove_db_files(&staging);
        return Err(format!(
            "cutover could not write the recovery journal (live DB untouched): {e}"
        ));
    }

    // Step 5d: the journal turns new reads away; wait for the ones already running. An agent
    // that opened the file before the journal was written would otherwise go on reading
    // across the swap: on macOS and Linux nothing stops the rename, and it fails with "disk
    // I/O error" or reads the old file through the new file's -wal.
    let readers_out = match keep_readers_out(live_db, READERS_FINISH_WITHIN) {
        Ok(held) => held,
        Err(e) => {
            remove_journal(live_db);
            let _ = db_service.reopen();
            remove_db_files(&staging);
            tracing::error!(
                "sync: cutover could not quiesce the database: another program is still reading it ({e})"
            );
            return Err(LIBRARY_IN_USE.to_string());
        }
    };

    // Windows will not rename a file that is open, even by this process, so there the hold
    // ends here; a reader that opens the file from now on makes the rename wait, as before.
    // Elsewhere it lasts through the rename below, so such a reader waits on the lock and then
    // finds the journal.
    let readers_out = (!cfg!(windows)).then_some(readers_out);

    // Step 5e: remove stale sidecars for both files. Safe now: `close_for_swap` and the
    // staging prep BOTH confirmed a FULL checkpoint (0 frames), so the main files are
    // self-contained and the -wal/-shm hold nothing (F2), and no reader has them.
    remove_sidecars(live_db);
    remove_sidecars(&staging);

    // Step 6a: rename live→backup, then fsync the directory so the rename is durable, then
    // advance the journal phase. Recovery treats SwapStarted-with-live-missing identically
    // to BackupMoved, so a crash before the phase write is still handled safely.
    let while_held = || {
        let _ = at_step(CutoverStep::RenameHeld);
    };
    let moved = rename_when_free(live_db, &backup, &while_held);
    // Closed before anything opens the library again, or that would wait on this hold. Its
    // -wal is already gone from the live path, so the -wal it deletes on close is nobody's.
    drop(readers_out);
    if let Err(e) = moved {
        remove_journal(live_db);
        let _ = db_service.reopen();
        remove_db_files(&staging);
        return Err(swap_error(
            &e,
            format!("cutover rename live→backup failed (live DB in place): {e}"),
        ));
    }
    fsync_live_dir(live_db);
    journal.phase = CutoverPhase::BackupMoved;
    let _ = write_journal(live_db, &journal);

    // Injected crash BETWEEN the two renames: leave the mid-swap state on disk (live
    // missing, backup + staging present, journal at BackupMoved) for a boot-recovery test.
    at_step(CutoverStep::BetweenRenames)?;

    // Step 6b: rename staging→live, fsync the directory, advance the journal phase.
    if let Err(e) = rename_when_free(&staging, live_db, &while_held) {
        // live→backup happened but staging→live failed: restore the original from backup.
        let _ = rename_when_free(&backup, live_db, &|| {});
        if !resume_on_live(live_db, db_service) {
            tracing::error!("sync: cutover rename staging→live failed: {e}");
            return Err(RESTART_TO_RECOVER.to_string());
        }
        remove_db_files(&staging);
        return Err(swap_error(
            &e,
            format!("cutover rename staging→live failed; rolled back: {e}"),
        ));
    }
    fsync_live_dir(live_db);
    journal.phase = CutoverPhase::SwapCompleted;
    let _ = write_journal(live_db, &journal);

    // Step 7: reopen on the now-CRR live DB.
    let undo = |why: String| Err(rollback_to_backup(live_db, &backup, db_service, why));
    if let Err(e) = db_service.reopen() {
        return undo(format!("cutover reopen failed: {e}"));
    }

    if let Err(e) = at_step(CutoverStep::AfterRename) {
        return undo(e);
    }

    // Step 8: verify EVERY user table's row count survived exactly (F5).
    match all_user_table_row_counts(live_db) {
        Ok(post) if post == pre_counts => {}
        Ok(post) => {
            return undo(format!(
                "cutover row-count mismatch (pre {pre_counts:?} != post {post:?})"
            ))
        }
        Err(e) => return undo(format!("cutover post-swap count read failed: {e}")),
    }

    // Step 8b: verify nothing reached the old file after the last catch-up, not even an
    // edit, which leaves every count the same.
    match Connection::open(&backup).and_then(|old| row_hashes(&old, "main")) {
        Ok(left_behind) if left_behind == saved => {}
        Ok(_) => {
            return undo("cutover missed a change to the database during the swap".to_string())
        }
        Err(e) => {
            return undo(format!(
                "cutover post-swap read of the old file failed: {e}"
            ))
        }
    }

    // Verified and durable. Remove the journal LAST — its absence is what tells boot
    // recovery there is nothing to do. The backup is KEPT forever (never auto-deleted).
    remove_journal(live_db);

    // Success. The legacy copy (if any) is now redundant; discard it.
    discard_legacy_sync_copy(live_db);
    tracing::info!(
        "sync: CRR cutover complete — live DB is now the sync DB; pre-sync backup kept at {}",
        backup.display()
    );
    Ok(())
}

/// True if Windows refused to rename a file because another program has it open.
fn held_by_another_program(e: &std::io::Error) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    cfg!(windows) && e.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
}

/// Rename one of the library's files, waiting up to 5 seconds for another program to let go
/// of it: an AI app partway through a read, or a virus scan. The cutover journal turns new
/// reads away, and one already running stops within 3 seconds. `while_held` runs before each
/// new try. Any other error fails at once.
fn rename_when_free(from: &Path, to: &Path, while_held: &dyn Fn()) -> std::io::Result<()> {
    let give_up = Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::rename(from, to) {
            Err(e) if held_by_another_program(&e) && Instant::now() < give_up => {
                while_held();
                std::thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

/// What the setup dialog says when another program has the library open at the swap.
const LIBRARY_IN_USE: &str =
    "Another program is using your library. Close it, then turn on sync again.";

/// What to tell the user about a rename that failed with `e`. `detail` is for the log when
/// there is something they can do about it.
fn swap_error(e: &std::io::Error, detail: String) -> String {
    if held_by_another_program(e) {
        tracing::error!("sync: {detail}");
        return LIBRARY_IN_USE.to_string();
    }
    detail
}

/// Restore the original live DB from its backup after a post-rename failure, then
/// reopen the pool. Best-effort: the backup is the source of truth for recovery.
///
/// Returns what to tell the user: `why` the swap is undone, and how that ended.
fn rollback_to_backup(
    live_db: &Path,
    backup: &Path,
    db_service: &crate::db_service::DbServiceState,
    why: String,
) -> String {
    // Drop any live pool BEFORE renaming: this helper is reached after a SUCCESSFUL
    // `reopen()` (post-rename fault / row-count mismatch), so the pool holds open
    // handles on `live_db`. On Windows a `rename`/`remove_file` over a file SQLite
    // still has open fails with a sharing violation (the VFS opens without
    // FILE_SHARE_DELETE); unix tolerates it, which is why this was invisible on macOS.
    // No checkpoint (`close_for_swap`) — the CRR live is being discarded, and a
    // checkpoint gate could refuse to drop and re-strand the handles.
    db_service.discard_pool();
    // Move the (now-CRR) failed live aside, then restore the byte-identical backup.
    let failed = live_db.with_file_name("yapstack.db.crr-cutover-failed");
    remove_db_files(&failed);
    let moved_aside = rename_when_free(live_db, &failed, &|| {}).is_ok();
    remove_sidecars(live_db);
    let restored = rename_when_free(backup, live_db, &|| {});
    let rolled_back = restored.is_ok();
    match restored {
        // Only NOW is the scratch copy redundant: the pre-sync original is back at the
        // live path. Deleting it before this point would delete the only current copy.
        Ok(()) => remove_db_files(&failed),
        Err(e) => {
            // Documented Windows failure mode (a sharing violation on the live path). The
            // scratch we just moved aside is the user's CURRENT data — never delete it.
            // Put it back at the live path if we can; otherwise leave it where it is and
            // name the exact path that holds it.
            if moved_aside && rename_when_free(&failed, live_db, &|| {}).is_ok() {
                tracing::error!(
                    "sync: CRITICAL — cutover rollback could not restore the backup {} → {}: {e}; \
                     the post-cutover DB was moved back into place at {} and the pre-sync data is \
                     intact at the backup path — nothing was deleted",
                    backup.display(),
                    live_db.display(),
                    live_db.display()
                );
            } else {
                tracing::error!(
                    "sync: CRITICAL — cutover rollback could not restore the backup {} → {}: {e}; \
                     your data is intact at {} (pre-sync) and {} (post-cutover) — nothing was \
                     deleted; restore one of them over {} manually",
                    backup.display(),
                    live_db.display(),
                    backup.display(),
                    if moved_aside {
                        failed.display()
                    } else {
                        live_db.display()
                    },
                    live_db.display()
                );
            }
        }
    }
    if !resume_on_live(live_db, db_service) {
        tracing::error!("sync: {why}");
        return RESTART_TO_RECOVER.to_string();
    }
    if rolled_back {
        format!("{why}; rolled back")
    } else {
        format!(
            "{why}. The library from before couldn't be put back; it's kept at {}",
            backup.display()
        )
    }
}

/// Shown when a swap could be neither finished nor undone (see [`resume_on_live`]).
const RESTART_TO_RECOVER: &str = "Turning on sync didn't finish, and YapStack can't open your \
    library right now. Nothing is lost: restart YapStack to open it again.";

/// Go back to using the live DB after a swap that was undone, and drop the journal so the
/// next boot doesn't recover a state already restored. If no file could be put back at the
/// live path, returns false and keeps both the journal and the DB closed: opening it would
/// create an empty library there, which boot recovery would then take for the real one.
fn resume_on_live(live_db: &Path, db_service: &crate::db_service::DbServiceState) -> bool {
    fsync_live_dir(live_db);
    if !definitely_present(live_db) {
        tracing::error!(
            "sync: CRITICAL — nothing is at {} after a failed cutover; the library stays closed \
             until the next launch restores it from the copies beside it",
            live_db.display()
        );
        return false;
    }
    remove_journal(live_db);
    let _ = db_service.reopen();
    true
}

// ----- SSE / local-write LIVENESS: wake the drain instead of waiting the full interval -----
//
// The drain's idle wait (deliverable-A loop) is normally a fixed `DRAIN_INTERVAL` sleep. Two
// sources shorten it to near-round-trip latency WITHOUT ever replacing the interval floor:
//   1. the relay SSE stream (`GET /sync/stream`) — a peer's push wakes us to pull promptly;
//   2. a local write committing through `db_service::db_execute` — nudges a push-capturing
//      cycle promptly (debounced).
// Both funnel into ONE process-global `tokio::sync::Notify`. Because `notify_one` stores AT
// MOST ONE permit, any number of wakes arriving DURING an in-flight cycle collapse into a
// single queued follow-up cycle — never a busy-loop. Neither source ever touches DrainHealth:
// a dead SSE stream with a working poll is NOT "unreachable" (the drain's own transport result
// stays the sole source of drain-health truth, R12/R3).

/// The single wake channel every liveness source notifies and the drain's idle wait awaits.
/// Runtime-agnostic (`Notify` is not bound to a runtime), so it survives drain re-spawns.
fn drain_wake() -> &'static tokio::sync::Notify {
    static WAKE: OnceLock<tokio::sync::Notify> = OnceLock::new();
    WAKE.get_or_init(tokio::sync::Notify::new)
}

/// The drain's latest LOCAL pull watermark, published each cycle (and seeded at start) so the
/// SSE lane can gate wakes: an incoming `changeset_seq <= watermark` is already merged and must
/// NOT trigger a redundant cycle. `i64::MIN` = not yet known (wake conservatively).
fn pull_watermark_pub() -> &'static AtomicI64 {
    static WM: OnceLock<AtomicI64> = OnceLock::new();
    WM.get_or_init(|| AtomicI64::new(i64::MIN))
}

/// True if an SSE wake carrying `event_seq` should trigger a drain cycle given the last-known
/// local pull `watermark`. Unknown watermark (`i64::MIN`) always wakes (we cannot prove we are
/// caught up); otherwise only a seq strictly beyond what we have merged is worth a pull. Pure
/// so the gate is unit-testable without a live relay.
fn should_wake(event_seq: i64, watermark: i64) -> bool {
    watermark == i64::MIN || event_seq > watermark
}

/// Wall-clock time (epoch ms) the drain began its idle wait; 0 while a cycle runs or no drain
/// is running. Lets the status say "catching up" as soon as the computer wakes, before the
/// drain has had its first cycle.
static DRAIN_IDLE_SINCE_MS: AtomicI64 = AtomicI64::new(0);

fn wall_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Whether an idle wait that began at `since_ms` (0 = not waiting) has lasted so much longer
/// than it can that the computer must have slept, or lost its connection for as long.
fn slept_through_wait(since_ms: i64, now_ms: i64) -> bool {
    since_ms > 0 && now_ms.saturating_sub(since_ms) > RESUME_GAP.as_millis() as i64
}

/// Whether the drain can vouch that this device has everything on the relay. Once the
/// computer wakes or the relay drops out, the tip it knew may be stale, so the status says
/// "catching up", never "up to date", until a pull reaches the tip again.
#[derive(Debug, Default)]
struct TipCheck {
    /// No pull has reached the relay's tip since the wake or the dropout.
    unconfirmed: bool,
    /// Ask the relay for its tip before the next cycle, once per wake, so the count is right.
    ask: bool,
    /// The last cycle's pull couldn't reach the relay: asking now would only wait out the
    /// same timeout and delay "Can't reach Relay", so the ask waits for a cycle that got through.
    offline: bool,
}

impl TipCheck {
    /// The computer slept through the drain's idle wait.
    fn woke(&mut self) {
        self.unconfirmed = true;
        self.ask = true;
    }

    /// After the drain's idle wait, begun at `since_ms` and ended at `now_ms`: a wait far
    /// longer than it can be means the computer slept through it.
    fn after_wait(&mut self, since_ms: i64, now_ms: i64) {
        if slept_through_wait(since_ms, now_ms) {
            tracing::debug!("sync: resumed after a pause; checking the relay for changes");
            self.woke();
        }
    }

    /// At the start of a cycle: publish catching up before the first page lands, and say
    /// whether to ask the relay for its tip now.
    fn start_cycle(&mut self, published: &PubCell<DrainProgress>) -> bool {
        if !self.unconfirmed {
            return false;
        }
        let prev = published.get();
        published.set(DrainProgress {
            catching_up: prev.pending_entries == 0,
            ..prev
        });
        let ask = self.ask && !self.offline;
        if ask {
            self.ask = false;
        }
        ask
    }

    /// After a cycle whose pull ended with `pull_error`: only a clean pull reached the tip.
    /// A pull that couldn't reach the relay leaves the tip unconfirmed even on a device that
    /// had everything; any other error leaves it as it was.
    fn after_cycle(&mut self, pull_error: Option<&yapstack_sync::SyncError>) {
        self.offline = pull_error.is_some_and(yapstack_sync::SyncError::is_network);
        self.unconfirmed = pull_error.is_some() && (self.unconfirmed || self.offline);
        if !self.unconfirmed {
            self.ask = false;
        }
    }

    /// Whether the status after a cycle says catching up: the outbox is empty (a push backlog
    /// shows as syncing instead) and the pull is behind or hasn't confirmed the tip.
    fn catching_up(&self, pending_entries: u64, pull_behind: u64) -> bool {
        pending_entries == 0 && (pull_behind > 0 || self.unconfirmed)
    }
}

/// The drain's published progress as the status reports it: when the computer slept through
/// the drain's idle wait and the first cycle since hasn't started, what it last published
/// can't be vouched for.
fn progress_for_status(now_ms: i64) -> DrainProgress {
    let mut progress = DRAIN_PROGRESS.get();
    progress.catching_up |= slept_through_wait(DRAIN_IDLE_SINCE_MS.load(Ordering::Acquire), now_ms);
    progress
}

// ----- Boot stagger: the audio backfill walk waits out the drain's first cycle -----
//
// At boot EVERYTHING starts at once: the changeset drain's catch-up merge + capture, the CRR
// trigger self-heal, the app's own first writes, and the audio lane's backfill walk. On the
// owner's log two of those lost the write lock to the same burst ("database is locked" from
// the walk AND a db_service writer in the same millisecond). The walk is documented
// idempotent and re-runnable, and its work is pure upload DEBT bookkeeping — nothing is
// waiting on it — so it is the one lane that can simply go LAST.
//
// The gate is a one-way latch: the drain sets it once a full cycle has COMPLETED (or once
// the drain thread exits, so a stopped/failed drain never strands the lane), and the walk
// waits on it with a bounded budget. Fail-open by construction: on timeout the walk runs
// anyway (its per-part busy-retry is what actually guarantees correctness — this gate only
// buys a calmer boot).

struct FirstCycleGate {
    done: Mutex<bool>,
    cv: Condvar,
}

fn first_cycle_gate() -> &'static FirstCycleGate {
    static CELL: OnceLock<FirstCycleGate> = OnceLock::new();
    CELL.get_or_init(|| FirstCycleGate {
        done: Mutex::new(false),
        cv: Condvar::new(),
    })
}

/// Re-arm the gate for a NEW drain spawn (app start, enable, re-login), so the newly spawned
/// audio lane waits for THAT drain's first cycle rather than reading a latch a previous drain
/// left set.
fn reset_first_drain_cycle() {
    *first_cycle_gate()
        .done
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = false;
}

/// Latch the gate open and wake every waiter. Called at the END of a completed drain cycle
/// and again when the drain thread exits — idempotent.
fn note_first_drain_cycle_done() {
    let mut g = first_cycle_gate()
        .done
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !*g {
        *g = true;
        first_cycle_gate().cv.notify_all();
    }
}

/// Block until the drain's first cycle completes, `stop` is raised, or `budget` elapses.
/// Returns true iff the gate actually opened (false = timed out / stopping — the caller
/// proceeds anyway).
fn wait_for_first_drain_cycle(stop: &AtomicBool, budget: Duration) -> bool {
    let gate = first_cycle_gate();
    let deadline = Instant::now() + budget;
    let mut done = gate.done.lock().unwrap_or_else(|e| e.into_inner());
    while !*done {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
        // Slice the wait so `stop` is re-checked promptly during a long budget.
        let (g, _) = gate
            .cv
            .wait_timeout(done, left.min(Duration::from_millis(250)))
            .unwrap_or_else(|e| e.into_inner());
        done = g;
    }
    true
}

/// Next SSE reconnect backoff: double `prev`, capped at [`SSE_BACKOFF_MAX`]. Pure so the
/// 1s→2s→4s→…→30s→30s schedule is unit-testable. The caller resets to [`SSE_BACKOFF_INITIAL`]
/// on a successful (re)connect.
fn next_sse_backoff(prev: Duration) -> Duration {
    (prev * 2).min(SSE_BACKOFF_MAX)
}

// --- local-write kick debouncer ------------------------------------------------------------
//
// `note_local_write` (called from `db_service::db_execute`) pushes a trailing deadline; a
// dedicated debouncer thread fires ONE `drain_wake` once writes stay quiet for `KICK_DEBOUNCE`.
// The channel is a process global so the write path can reach it without threading a handle
// through Tauri state; `KICK_ARMED` makes `note_local_write` a cheap no-op whenever no drain
// (hence no debouncer) is running.

struct KickChannel {
    /// The trailing deadline: fire a wake once `Instant::now()` reaches it and no later write
    /// has pushed it forward. `None` = no write pending.
    deadline: Mutex<Option<Instant>>,
    cv: Condvar,
}

fn kick_channel() -> &'static KickChannel {
    static CH: OnceLock<KickChannel> = OnceLock::new();
    CH.get_or_init(|| KickChannel {
        deadline: Mutex::new(None),
        cv: Condvar::new(),
    })
}

/// True while a drain's debouncer thread is live and willing to consume kicks.
static KICK_ARMED: AtomicBool = AtomicBool::new(false);

/// Ownership stamp for [`KICK_ARMED`] (item 2). Each debouncer claims a unique generation on
/// entry and records it here; on exit it clears `KICK_ARMED` ONLY if it is still the owner
/// (`KICK_GEN` unchanged). Without this, `sync_enable` spawning a NEW debouncer BEFORE joining
/// the OLD one (`spawn_drain` then `prev.stop()`) let the stale debouncer's final store =false
/// clobber the flag the live one set =true — permanently disarming `note_local_write` so every
/// local-write push-kick was silently dropped.
static KICK_GEN: AtomicU64 = AtomicU64::new(0);

/// Nudge the drain to run a push-capturing cycle soon after a local write commits. Debounced
/// (see [`KICK_DEBOUNCE`]): a burst of writes collapses to one wake once they quiesce, and a
/// continuous stream (a live recording's segments) never settles so it rides the interval
/// instead of spawning a cycle per write. A cheap no-op when no drain is running.
pub fn note_local_write() {
    if !KICK_ARMED.load(Ordering::Acquire) {
        return;
    }
    let ch = kick_channel();
    *ch.deadline.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + KICK_DEBOUNCE);
    ch.cv.notify_one();
}

/// The debouncer's per-wait decision, factored out so the trailing-debounce settle logic is
/// unit-testable without sleeping.
#[derive(Debug, PartialEq, Eq)]
enum KickWait {
    /// No write pending — block until a kick arrives.
    Idle,
    /// A write is pending but its deadline is in the future — wait this long, then re-check
    /// (a later write may have pushed the deadline out again).
    WaitFor(Duration),
    /// The deadline has passed with no newer write — fire one wake now.
    Fire,
}

fn kick_wait(deadline: Option<Instant>, now: Instant) -> KickWait {
    match deadline {
        None => KickWait::Idle,
        Some(dl) if now >= dl => KickWait::Fire,
        Some(dl) => KickWait::WaitFor(dl - now),
    }
}

/// Spawn the trailing-debounce thread that turns local-write kicks into drain wakes. Returns
/// its shutdown flag + join handle (bundled into [`DrainHandle`] so every stop-site tears it
/// down). Cheap: it sleeps on a condvar until a kick arrives, and re-checks `stop` at most
/// once a second so shutdown is prompt.
fn spawn_write_kick_debouncer() -> Result<(Arc<AtomicBool>, std::thread::JoinHandle<()>), String> {
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = shutdown.clone();
    let join = std::thread::Builder::new()
        .name("yapstack-sync-writekick".into())
        .spawn(move || {
            let ch = kick_channel();
            // Claim a unique ownership generation for KICK_ARMED (item 2): become the current
            // owner, then arm. A later-spawned debouncer overwrites KICK_GEN, so THIS thread's
            // stale exit-store below is suppressed once it is no longer the owner.
            // `fetch_add` already publishes this thread's ownership (KICK_GEN == prev + 1 ==
            // my_gen); a follow-up `store(my_gen)` would clobber a newer debouncer that raced
            // in between, so it is deliberately omitted.
            //
            // Claim + arm happen under the channel mutex, as does the exit's owner-check +
            // disarm below, so the two are mutually atomic. Otherwise a stale debouncer could
            // read itself as owner, a new one claim and arm, and the stale store =false land
            // last, disarming the live debouncer for good.
            let my_gen = {
                let mut g = ch.deadline.lock().unwrap_or_else(|e| e.into_inner());
                // Drop any stale deadline a prior drain left behind, then arm.
                *g = None;
                KICK_ARMED.store(true, Ordering::Release);
                KICK_GEN.fetch_add(1, Ordering::SeqCst) + 1
            };
            let poll_cap = Duration::from_secs(1);
            while !stop.load(Ordering::SeqCst) {
                let mut g = ch.deadline.lock().unwrap_or_else(|e| e.into_inner());
                match kick_wait(*g, Instant::now()) {
                    KickWait::Idle => {
                        // Block until a kick (or the periodic re-check) wakes us.
                        let (ng, _) = ch
                            .cv
                            .wait_timeout(g, poll_cap)
                            .unwrap_or_else(|e| e.into_inner());
                        drop(ng);
                    }
                    KickWait::WaitFor(d) => {
                        let (ng, _) = ch
                            .cv
                            .wait_timeout(g, d.min(poll_cap))
                            .unwrap_or_else(|e| e.into_inner());
                        drop(ng);
                    }
                    KickWait::Fire => {
                        *g = None;
                        drop(g);
                        drain_wake().notify_one();
                    }
                }
            }
            // Item 2: only the CURRENT owner disarms. If a newer debouncer has since claimed
            // KICK_GEN, this stale thread leaves KICK_ARMED alone so the live one stays armed.
            let _g = ch.deadline.lock().unwrap_or_else(|e| e.into_inner());
            if KICK_GEN.load(Ordering::SeqCst) == my_gen {
                KICK_ARMED.store(false, Ordering::Release);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok((shutdown, join))
}

/// Build the per-lane current-thread runtime (`drain_once` holds `&Connection` across awaits →
/// `!Send`, so every lane owns one). On failure logs `"{lane}: runtime build failed"` and yields
/// None so the caller returns, leaving the lane thread dead rather than half-started.
///
/// Logging-only: a lane with terminal state to settle first (the audio fetch worker, which must
/// `finish` its registry slot and release its permit) keeps its own failure arm instead.
fn current_thread_rt(lane: &str) -> Option<tokio::runtime::Runtime> {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => Some(rt),
        Err(e) => {
            tracing::error!("{lane}: runtime build failed: {e}");
            None
        }
    }
}

/// Spawn the long-lived SSE subscriber lane (deliverable 1). Runs on its own thread + runtime
/// (like the audio uploader), subscribes to `GET /sync/stream` with the DRAIN-PERSISTED bearer
/// (reloaded on every (re)connect — never self-refreshed), and on a wake whose seq is beyond
/// the local pull watermark fires a [`drain_wake`]. The stream ending / erroring triggers an
/// exponential backoff reconnect (cap [`SSE_BACKOFF_MAX`]); the polling interval keeps running
/// underneath the whole time, so SSE only ever ADDS wakes. Never touches DrainHealth: a dead
/// stream with a working poll is not "unreachable".
fn spawn_sse_subscriber(
    server_url: String,
    bearer: String,
) -> Result<(Arc<AtomicBool>, std::thread::JoinHandle<()>), String> {
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = shutdown.clone();
    let join = std::thread::Builder::new()
        .name("yapstack-sync-sse".into())
        .spawn(move || {
            let Some(rt) = current_thread_rt("sync sse") else {
                return;
            };
            let mut current_bearer = bearer;
            let mut backoff = SSE_BACKOFF_INITIAL;
            // Log only on transitions so a flapping relay does not spam the log (mirrors the
            // drain-health surface discipline). `connected` tracks the last emitted state.
            let mut connected = false;

            loop {
                rt.block_on(hold_while_removed(&stop));
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                // Reload the freshest persisted bearer before each (re)connect: the drain
                // rotates + persists the access token on refresh, and a long-lived stream
                // established under an old token must reconnect under the new one. Never
                // refresh here — that would race the drain's reuse-detection family rotation.
                if let Ok(Some(s)) = load_session() {
                    if s.bearer != current_bearer {
                        current_bearer = s.bearer;
                    }
                }

                // Race the (long-lived) stream against the shutdown flag so teardown is prompt:
                // on stop, the select drops the `stream_wakeups` future, which drops the reqwest
                // stream and closes the connection — otherwise `join()` would block until the
                // relay closed a keep-alive stream (possibly never). `None` = shutdown requested, or
                // this device was removed.
                let result = rt.block_on(async {
                    tokio::select! {
                        r = subscribe_wakeups(&server_url, &current_bearer, on_sse_wake) => Some(r),
                        () = async {
                            while !stop.load(Ordering::SeqCst) && !REMOVED.get() {
                                tokio::time::sleep(Duration::from_millis(250)).await;
                            }
                        } => None,
                    }
                });

                let result = match result {
                    Some(r) => r,
                    None => continue,
                };
                if stop.load(Ordering::SeqCst) {
                    break;
                }

                // Observability (throttled, transition-only — never DrainHealth): did this
                // attempt REACH the relay stream at all? Only a connect/timeout failure
                // (`Network`) means unreachable; a clean close, a 401, or a mid-stream error all
                // reached it. A dead stream here is NOT the drain's "unreachable" state — the
                // poll remains the sole drain-health authority.
                let reached = !matches!(result, Err(yapstack_sync::SyncError::Network(_)));
                if reached != connected {
                    if reached {
                        tracing::info!("sync sse: subscribed to relay wakeup stream");
                    } else {
                        tracing::info!(
                            "sync sse: relay wakeup stream unreachable, retrying (poll continues)"
                        );
                    }
                    connected = reached;
                }

                match &result {
                    // A healthy stream the relay closed — reconnect promptly from the base delay.
                    Ok(()) => backoff = SSE_BACKOFF_INITIAL,
                    // Any error (a 401 with a stale bearer, an unreachable relay, a mid-stream
                    // fault) backs off exponentially so no case can hot-loop. On a 401 the loop
                    // reloads the drain-rotated bearer on the next attempt — it never
                    // self-refreshes (that would race the drain's reuse-detection rotation).
                    Err(_) => backoff = next_sse_backoff(backoff),
                }

                // Interruptible backoff: sleep in short slices so shutdown is prompt.
                let mut waited = Duration::ZERO;
                while waited < backoff && !stop.load(Ordering::SeqCst) {
                    let slice = (backoff - waited).min(Duration::from_millis(250));
                    std::thread::sleep(slice);
                    waited += slice;
                }
            }
            tracing::info!("sync sse subscriber stopped");
        })
        .map_err(|e| e.to_string())?;
    Ok((shutdown, join))
}

// ----- Dedicated single-thread drain runtime (deliverable A) -----

/// Handle to the running drain thread. Dropping/`stop`-ing sets the shutdown
/// flag; the thread exits at the next cycle boundary.
pub struct DrainHandle {
    shutdown: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
    /// The independent audio-upload lane thread (S2). Bundled into the same handle so every
    /// existing stop-site (sign-out, re-login re-spawn, enable) tears BOTH lanes down
    /// together — no separate managed state to keep in lock-step.
    audio_shutdown: Arc<AtomicBool>,
    audio_join: Option<std::thread::JoinHandle<()>>,
    /// The SSE wakeup subscriber lane (deliverable 1) + local-write kick debouncer
    /// (deliverable 2). Both only ADD drain wakes; bundled here so they tear down with the
    /// drain. Best-effort: a spawn failure logs and leaves the interval-only drain running.
    sse_shutdown: Option<Arc<AtomicBool>>,
    sse_join: Option<std::thread::JoinHandle<()>>,
    kick_shutdown: Option<Arc<AtomicBool>>,
    kick_join: Option<std::thread::JoinHandle<()>>,
}

impl DrainHandle {
    fn stop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.audio_shutdown.store(true, Ordering::SeqCst);
        if let Some(sd) = &self.sse_shutdown {
            sd.store(true, Ordering::SeqCst);
        }
        if let Some(sd) = &self.kick_shutdown {
            sd.store(true, Ordering::SeqCst);
            // Nudge the debouncer off its condvar so it observes the shutdown promptly.
            kick_channel().cv.notify_all();
        }
        // Break the drain's idle wait so it observes the shutdown at once (not after a full
        // interval). Harmless if it is mid-cycle — the loop re-checks `shutdown` at the top.
        drain_wake().notify_one();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        if let Some(join) = self.audio_join.take() {
            let _ = join.join();
        }
        if let Some(join) = self.sse_join.take() {
            let _ = join.join();
        }
        if let Some(join) = self.kick_join.take() {
            let _ = join.join();
        }
    }
}

/// The live drain, and how often sync was told to stop.
#[derive(Default)]
pub struct SyncRuntime {
    drain: Option<DrainHandle>,
    stops: u64,
}

/// Managed Tauri state. Whoever starts or stops sync holds the lock until the session says the
/// same, so the two can't cross.
pub type SyncRuntimeState = Arc<Mutex<SyncRuntime>>;

/// Stop every lane, then record it (`record` writes the session) before anything can start
/// again. Blocks while the lanes wind down.
fn stop_sync<T>(
    runtime: &SyncRuntimeState,
    record: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let mut rt = runtime.lock().unwrap_or_else(|e| e.into_inner());
    rt.stops += 1;
    if let Some(mut drain) = rt.drain.take() {
        drain.stop();
    }
    record()
}

/// Replace the drain with the one `start` returns, unless sync was stopped since the caller
/// saw `stops_seen`. Turning sync on can take minutes, and stopping it meanwhile must win.
fn start_unless_stopped<T>(
    runtime: &SyncRuntimeState,
    stops_seen: u64,
    start: impl FnOnce() -> Result<(DrainHandle, T), String>,
) -> Result<T, String> {
    let mut rt = runtime.lock().unwrap_or_else(|e| e.into_inner());
    if rt.stops != stops_seen {
        return Err(STOPPED_MEANWHILE.to_string());
    }
    if let Some(mut previous) = rt.drain.take() {
        previous.stop();
    }
    let (drain, started) = start()?;
    rt.drain = Some(drain);
    Ok(started)
}

const STOPPED_MEANWHILE: &str =
    "Sync stays off: you signed out, switched account or turned it off in the meantime.";

/// A process-global publish/read cell: a lane thread overwrites the whole snapshot, the
/// command thread clones it out. Reads and writes are POISON-TOLERANT (`into_inner`) —
/// a panicking publisher must never make the status surface permanently unreadable.
///
/// Only for cells whose `Default` IS the correct seed AND the correct reset value. A cell
/// with a load-bearing sentinel (e.g. `pull_watermark_pub`'s `i64::MIN` "unknown") must stay
/// hand-rolled, or the sentinel silently becomes 0.
struct PubCell<T: Clone + Default> {
    cell: OnceLock<RwLock<T>>,
}

impl<T: Clone + Default> PubCell<T> {
    const fn new() -> Self {
        Self {
            cell: OnceLock::new(),
        }
    }

    fn slot(&self) -> &RwLock<T> {
        self.cell.get_or_init(|| RwLock::new(T::default()))
    }

    fn get(&self) -> T {
        self.slot()
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set(&self, next: T) {
        *self.slot().write().unwrap_or_else(|e| e.into_inner()) = next;
    }

    /// Clear back to the default snapshot, so a later poll never shows stale state from a
    /// drain/uploader that has stopped or a session that was cleared.
    fn reset(&self) {
        self.set(T::default());
    }
}

impl<T: Clone + Default + PartialEq> PubCell<T> {
    /// Publish, returning true if the value CHANGED (so the caller logs only on a
    /// transition, never every 5s cycle).
    fn set_if_changed(&self, next: T) -> bool {
        let mut g = self.slot().write().unwrap_or_else(|e| e.into_inner());
        if *g != next {
            *g = next;
            true
        } else {
            false
        }
    }
}

// ----- Drain health (Bug A/B status surfacing) -----
//
// The drain runs on its own thread; `sync_status` runs on the command thread. This
// process-global cell is the one-way channel between them: the drain writes its latest
// health, and `build_status_dto` reads it to surface an auth-expired phase or a
// distinct failing `last_error` — the "existing sync status mechanism" the
// frontend already renders (phase string + last_error). Never carries token material.

/// The drain's latest self-reported health.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum DrainHealth {
    /// Cycling normally (or not started).
    #[default]
    Ok,
    /// The relay rejected the access token AND a refresh was impossible (no refresh
    /// token) or also rejected — the owner must sign in again. The drain has STOPPED
    /// (it never hot-loops on a dead token).
    AuthExpired,
    /// [`DRAIN_FAIL_SURFACE_THRESHOLD`] CONSECUTIVE drain cycles hit a (non-fatal) transport
    /// error in push OR pull (F2). Surfaces the VERBATIM latest error as `last_error` so the
    /// frontend's `deriveSyncDisplay` renders the distinct "Sync error" state — before F2 the
    /// owner watched "syncing" with nothing moving and zero feedback. The drain keeps
    /// retrying (not fatal); a single transient blip stays quiet, and a later clean cycle
    /// clears it.
    Failing(String),
    /// Like [`DrainHealth::Failing`] but the surfaced error is a transport-layer CONNECTIVITY
    /// failure ([`yapstack_sync::SyncError::Network`] — the relay is unreachable), classified
    /// at the transport (never by string-matching). Surfaced as the distinct `unreachable`
    /// phase so the UI shows the amber "Can't reach relay" state instead of the destructive
    /// red "Sync error" (R3, closes the TODO(T02x) pair). The drain keeps retrying; a later
    /// clean cycle clears it.
    Unreachable(String),
}

/// Seeded from `Default` — [`DrainHealth::Ok`], i.e. "cycling normally (or not started)".
static DRAIN_HEALTH: PubCell<DrainHealth> = PubCell::new();

/// What the F2 threshold step decided this cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailSurface {
    /// A failure, but not enough consecutive ones yet — stay quiet (a single blip).
    Quiet,
    /// The consecutive-failure run reached [`DRAIN_FAIL_SURFACE_THRESHOLD`] — surface the
    /// verbatim error as a distinct failing state.
    Surface,
    /// A clean cycle — reset the run and clear any prior failing state.
    Clear,
}

/// Fold one cycle's success/failure into the running consecutive-failure count and decide
/// whether to surface a failing state, stay quiet, or clear (F2). Pure — extracted so the
/// "1 blip stays quiet, 2-in-a-row surfaces, a later success clears" contract is unit-tested
/// without spinning up the drain thread. `cycle_failed` is true for any non-fatal transport
/// error or a cycle-fatal local fault.
fn fail_surface_step(consecutive_errors: &mut u32, cycle_failed: bool) -> FailSurface {
    if cycle_failed {
        *consecutive_errors = consecutive_errors.saturating_add(1);
        if *consecutive_errors >= DRAIN_FAIL_SURFACE_THRESHOLD {
            FailSurface::Surface
        } else {
            FailSurface::Quiet
        }
    } else {
        *consecutive_errors = 0;
        FailSurface::Clear
    }
}

// ----- Drain progress (T024 push-progress surfacing) -----
//
// A second one-way channel from the drain thread to the polled `sync_status`, alongside
// `DrainHealth`. Where health carries the exceptional states (auth-expired / failing),
// this carries the NORMAL push progress the owner had no way to see: how many entries /
// bytes are still queued, how many have been acked this drain session, whether a push is
// in flight, and when the outbox was last fully drained. Read straight from the cheap
// `outbox::pending` view each cycle — no counter to keep in step with the table. Carries
// only counts/bytes/timestamps: never token, key, or plaintext material.

/// The drain's latest self-reported push progress.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct DrainProgress {
    /// Unacked entries still to push as of the last cycle (0 == up to date).
    pending_entries: u64,
    /// Total ciphertext bytes of those unacked entries.
    pending_bytes: u64,
    /// Entries acked since THIS drain thread started (cumulative across cycles). Resets
    /// when a fresh drain spawns (re-login / enable), so it reads as "this session".
    acked_this_session: u64,
    /// True while a backlog remains (`pending_entries > 0`) — drives the `syncing` phase.
    syncing: bool,
    /// RFC3339 of the last cycle that completed with the outbox fully drained AND the
    /// relay reachable — the "last synced" time the panel shows relative to now.
    last_success: Option<String>,
    /// R12: PULL-side backlog. True when this device's pull watermark is behind the
    /// last-known relay tip — it is actively CATCHING UP and must NOT claim "up to date"
    /// merely because the outbox is empty. Distinct from `syncing` (which is the PUSH
    /// backlog). Set at cycle START (from the last-known tip) so a long catch-up pull shows
    /// honestly WHILE it grinds, not only after it finishes.
    catching_up: bool,
    /// R12: changesets still to pull to reach the last-known relay tip (0 when caught up or
    /// the tip is not yet known). Counts CHANGESETS (commit-ordered seqs), not cells.
    pull_behind: u64,
    /// Item 1: DURABLE count of changesets held in the crypto-quarantine — peer writes this
    /// device pulled but could not decrypt/decode (corruption, tampering, or a not-yet-arrived
    /// key epoch). Read from `_yapstack_crypto_quarantine` each cycle. A NON-ZERO value is a
    /// persistent, non-dismissable warning (a potential tamper signal), shown INDEPENDENTLY of
    /// the up-to-date state: a device is honestly caught up (watermark at the tip) yet still
    /// flags "N unreadable". Cleared only when a manual retry recovers every changeset.
    crypto_quarantined: u64,
    /// What this device keeps back because it is too big to push, named for the user.
    too_big_to_sync: Vec<String>,
}

/// The drain rebuilds the WHOLE snapshot each cycle; `reset()` is "nothing pending,
/// never synced".
static DRAIN_PROGRESS: PubCell<DrainProgress> = PubCell::new();

// ----- Sync capability notice (ADR 0006 §5) -----

/// The drain's latest sync capability state, published each cycle for lane status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum CapabilityNotice {
    #[default]
    None,
    UpdateRequired,
    AnotherDeviceNeedsUpdate,
    /// A raise to `level` was refused because of `blockers`.
    WaitingFor {
        level: i32,
        blockers: Vec<yapstack_common::sync::CapabilityBlocker>,
    },
    RelayNeedsUpdate,
}

static CAPABILITY_NOTICE: PubCell<CapabilityNotice> = PubCell::new();

/// Capability resets other lanes request for the drain's connection, which only the drain
/// thread touches. The drain applies them before its next cycle.
struct CapabilityResets {
    /// O3: set by the events that may have unblocked a refused floor raise (the roster shows
    /// every blocker updated or gone, a device removed here): clear the raise backoff.
    raise_backoff: AtomicBool,
}

impl CapabilityResets {
    const fn new() -> Self {
        Self {
            raise_backoff: AtomicBool::new(false),
        }
    }

    fn request_raise_backoff_reset(&self) {
        self.raise_backoff.store(true, Ordering::Release);
    }

    #[cfg(test)]
    fn pending(&self) -> bool {
        self.raise_backoff.load(Ordering::Acquire)
    }

    /// Apply the resets requested since the last call to the drain's connection.
    fn apply(&self, conn: &rusqlite::Connection) {
        if self.raise_backoff.swap(false, Ordering::AcqRel) {
            if let Err(e) = yapstack_sync::state::clear_raise_backoff(conn) {
                tracing::warn!("sync drain: could not clear the floor-raise backoff: {e}");
            }
        }
    }
}

static CAPABILITY_RESETS: CapabilityResets = CapabilityResets::new();

/// The SSE lane's handler for one wakeup: run a drain cycle when the seq is beyond the local
/// pull watermark. A wake by itself resets no capability state (O3 as amended).
fn on_sse_wake(seq: i64) {
    if should_wake(seq, pull_watermark_pub().load(Ordering::Acquire)) {
        drain_wake().notify_one();
    }
}

/// True when the device index shows that every device a refused raise named has since
/// reached the level, been revoked, or left the account, so the raise is worth asking again.
fn roster_clears_capability_blockers(notice: &CapabilityNotice, devices: &[DeviceInfo]) -> bool {
    let CapabilityNotice::WaitingFor { level, blockers } = notice else {
        return false;
    };
    !blockers.is_empty()
        && blockers.iter().all(|b| {
            devices
                .iter()
                .find(|d| d.client_id == b.client_id)
                .is_none_or(|d| d.status == "revoked" || d.sync_capability >= *level)
        })
}

/// The drain's latest version advisory (ADR 0006 §5.9), published for lane status.
static VERSION_ADVISORY: PubCell<Option<VersionAdvisory>> = PubCell::new();

/// The workspace's capability levels as the relay last returned them (ADR 0006 §5.4, §5.6),
/// seeded from the persisted copy at drain start. For the UX feature gate only: it never
/// authorizes a push, which the relay checks per batch.
static RELAY_CAPABILITY: PubCell<Option<yapstack_common::sync::SyncCapabilityLevels>> =
    PubCell::new();

/// Whether the relay's latest device list says another device removed this one. The lanes hold
/// still while it does. Never saved: a wrong list lasts until the next one, or a restart.
static REMOVED: PubCell<bool> = PubCell::new();

/// How often a held drain asks for the device list again.
const REMOVED_RECHECK: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 60 });

/// Take what a fresh device list says about this device, and hold or resume the lanes.
fn note_if_removed(devices: &[DeviceInfo], client_id: Uuid) -> bool {
    // A declined request is told apart from a removal (§15.10).
    let removed = devices
        .iter()
        .any(|d| d.client_id == client_id && d.status == "revoked" && !d.declined);
    if REMOVED.set_if_changed(removed) {
        tracing::info!(
            removed,
            "sync: the relay's device list changed for this device"
        );
        drain_wake().notify_one();
    }
    removed
}

/// Ask the relay whether this device was removed.
async fn check_if_removed() -> Result<bool, String> {
    let Some(session) = load_session()? else {
        return Ok(false);
    };
    let list = devices_renewing(&session).await?;
    Ok(note_if_removed(&list.devices, session.client_id))
}

/// Keep the SSE lane still while this device is removed, or until it must stop. Waits on the
/// lane's runtime, which also closes the stream it just dropped.
async fn hold_while_removed(stop: &AtomicBool) {
    while REMOVED.get() && !stop.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Keep the drain still while this device is removed, asking for the device list now and then
/// in case that was wrong. `Err` when the sign-in can't be renewed either.
async fn hold_drain_while_removed(stop: &AtomicBool) -> Result<(), String> {
    let mut recheck = tokio::time::Instant::now() + REMOVED_RECHECK;
    while REMOVED.get() && !stop.load(Ordering::SeqCst) {
        tokio::select! {
            () = drain_wake().notified() => {}
            () = tokio::time::sleep_until(recheck) => {
                match check_if_removed().await {
                    Err(e) if e == SIGN_IN_EXPIRED => return Err(e),
                    Err(e) => tracing::debug!("sync drain: device list: {e}"),
                    Ok(_) => {}
                }
                recheck = tokio::time::Instant::now() + REMOVED_RECHECK;
            }
        }
    }
    Ok(())
}

/// [`hold_drain_while_removed`], and when the sign-in can't be renewed either, end the session
/// and remember the removal, so a restart without a sign-in still says it was removed. `Err`
/// means the drain stops.
async fn hold_drain_or_end_while_removed(stop: &AtomicBool) -> Result<(), String> {
    let held = hold_drain_while_removed(stop).await;
    if held.is_err() {
        if let Ok(Some(s)) = load_session() {
            let _ = mark_removed(&s);
        }
        expire_session_terminally();
    }
    held
}

/// Clear every lane's published state, so a status poll never shows what a stopped drain,
/// uploader or cleared session last published. The relay levels are replaced by
/// `relay_capability` in the same step: a starting drain passes the floor persisted for its
/// workspace, so a respawn never shows "no floor" in between; sign-out and sync off pass
/// `None`.
fn reset_published_lane_state(
    relay_capability: Option<yapstack_common::sync::SyncCapabilityLevels>,
) {
    DRAIN_HEALTH.set_if_changed(DrainHealth::Ok);
    DRAIN_PROGRESS.reset();
    CAPABILITY_NOTICE.reset();
    RELAY_CAPABILITY.set(relay_capability);
    VERSION_ADVISORY.reset();
    AUDIO_LANE.reset();
    REMOVED.reset();
}

/// The levels persisted for `workspace` in the DB at `path`, or `None` when there are none
/// or the DB can't be read.
fn persisted_relay_capability(
    path: &Path,
    workspace: Uuid,
) -> Option<yapstack_common::sync::SyncCapabilityLevels> {
    let db = CrsqlDb::open(path).ok()?;
    yapstack_sync::state::relay_capability(db.conn(), workspace).unwrap_or(None)
}

/// Fold one cycle's relay levels into `cell` (for lane status) and persist them for the
/// workspace (for the next drain start). A cycle that learned nothing changes nothing.
fn publish_relay_capability(
    cell: &PubCell<Option<yapstack_common::sync::SyncCapabilityLevels>>,
    conn: &Connection,
    workspace: Uuid,
    levels: Option<yapstack_common::sync::SyncCapabilityLevels>,
) {
    let Some(levels) = levels else {
        return;
    };
    cell.set(Some(levels));
    if let Err(e) = yapstack_sync::state::record_relay_capability(conn, workspace, levels) {
        tracing::warn!("sync drain: could not persist the relay floor: {e}");
    }
}

/// The notice a drain starts with, from the levels persisted by earlier runs: the nudge
/// survives a restart while the relay is unreachable. Refusals and holds are not seeded;
/// they come back from the first cycle that meets them.
fn seeded_capability_notice(
    persisted: Option<yapstack_common::sync::SyncCapabilityLevels>,
    own_level: i32,
) -> CapabilityNotice {
    match persisted {
        Some(l) if l.requested_sync_capability > own_level => {
            CapabilityNotice::AnotherDeviceNeedsUpdate
        }
        _ => CapabilityNotice::None,
    }
}

/// The relay `min_client_version` to keep after one refresh: a fetched value (or its
/// absence) replaces the last-seen one; a failed fetch keeps it.
fn refreshed_min_client_version(
    fetched: Result<Option<String>, String>,
    last_seen: Option<String>,
) -> Option<String> {
    fetched.unwrap_or(last_seen)
}

/// Apply one advisory fetch result: keep, replace or clear the last-seen minimum, and
/// persist the change (a clear included) so a restart sees the same value.
fn apply_min_client_version(
    conn: &rusqlite::Connection,
    workspace: Uuid,
    last_seen: &mut Option<String>,
    fetched: Result<Option<String>, String>,
) {
    let refreshed = refreshed_min_client_version(fetched, last_seen.clone());
    if refreshed == *last_seen {
        return;
    }
    let persisted = match refreshed.as_deref() {
        Some(min) => yapstack_sync::state::set_relay_min_client_version(conn, workspace, min),
        None => yapstack_sync::state::clear_relay_min_client_version(conn, workspace),
    };
    if let Err(e) = persisted {
        tracing::warn!("sync drain: could not persist the relay's minimum version: {e}");
    }
    *last_seen = refreshed;
}

/// How often the drain re-reads the relay's `min_client_version` when nothing changes.
const ADVISORY_REFRESH_INTERVAL: Duration = Duration::from_secs(15 * 60);

/// When the drain should re-read the relay's `min_client_version`: on the first cycle,
/// whenever the relay's reachability flips (lost, or reconnected), and otherwise at most
/// every [`ADVISORY_REFRESH_INTERVAL`]. SSE wakes and local-write kicks run extra cycles;
/// none of them refetch.
#[derive(Debug, Default)]
struct AdvisoryThrottle {
    last_fetch: Option<Instant>,
    last_reachable: Option<bool>,
}

impl AdvisoryThrottle {
    fn should_fetch(&mut self, now: Instant, reachable: bool) -> bool {
        let transition = self.last_reachable.is_some_and(|r| r != reachable);
        self.last_reachable = Some(reachable);
        let due = self
            .last_fetch
            .is_none_or(|t| now.duration_since(t) >= ADVISORY_REFRESH_INTERVAL);
        if due || transition {
            self.last_fetch = Some(now);
            true
        } else {
            false
        }
    }
}

/// The drain's non-blocking advisory refresh. A fetch is spawned on the drain's own
/// runtime and only makes progress while the drain is already awaiting (a drain cycle or
/// its idle wait), so a slow relay never delays the cycle, the first-cycle latch or the
/// stop check. One fetch at a time, on the transport's shared client.
struct AdvisoryRefresher {
    client: reqwest::Client,
    server_url: String,
    throttle: AdvisoryThrottle,
    in_flight: Option<tokio::task::JoinHandle<Result<Option<String>, String>>>,
}

impl AdvisoryRefresher {
    fn new(client: reqwest::Client, server_url: String) -> Self {
        Self {
            client,
            server_url,
            throttle: AdvisoryThrottle::default(),
            in_flight: None,
        }
    }

    /// Hand over a finished fetch, if any, and start the next one when it's due. Never
    /// waits on the network.
    fn tick(
        &mut self,
        rt: &tokio::runtime::Runtime,
        now: Instant,
        reachable: bool,
    ) -> Option<Result<Option<String>, String>> {
        let mut done = None;
        if self.in_flight.as_ref().is_some_and(|h| h.is_finished()) {
            if let Some(h) = self.in_flight.take() {
                // Already finished, so this returns at once.
                done = Some(rt.block_on(h).unwrap_or_else(|e| Err(e.to_string())));
            }
        }
        if self.in_flight.is_none() && self.throttle.should_fetch(now, reachable) {
            self.in_flight = Some(rt.spawn(fetch_min_client_version(
                self.client.clone(),
                self.server_url.clone(),
            )));
        }
        done
    }
}

fn advisory_for(app_version: &str, min_client_version: Option<&str>) -> Option<VersionAdvisory> {
    min_client_version.and_then(|min| compute_version_advisory(app_version, min))
}

/// The error lane status shows for a cycle. A capability refusal the notice already shows
/// (a held push, a refused pull) is skipped so it isn't repeated as "Connection problem",
/// but the other direction's error is never hidden behind it.
fn reportable_error(report: &outbox::DrainReport) -> Option<&yapstack_sync::SyncError> {
    use yapstack_sync::SyncError;
    let push = report.push_error.as_ref().filter(|e| {
        !matches!(
            e,
            SyncError::CapabilityBlocked { .. } | SyncError::CapabilityGateMissing { .. }
        )
    });
    let pull = report
        .pull_error
        .as_ref()
        .filter(|e| !matches!(e, SyncError::UpdateRequired { .. }));
    push.or(pull)
}

/// Fold one drain cycle into the capability notice. A refused pull wins (nothing syncs in
/// until the app updates), then a held push (names the blockers, or says the relay predates
/// the gate), then the nudge when the relay's `requested` level is above this build's. A
/// cycle whose pull returned nothing (e.g. the relay was unreachable) keeps the previous
/// nudge rather than flickering it.
fn capability_notice(
    report: &outbox::DrainReport,
    previous: CapabilityNotice,
    own_level: i32,
) -> CapabilityNotice {
    use yapstack_sync::SyncError;
    if matches!(report.pull_error, Some(SyncError::UpdateRequired { .. })) {
        return CapabilityNotice::UpdateRequired;
    }
    match &report.push_error {
        Some(SyncError::CapabilityBlocked { level, blockers }) => {
            return CapabilityNotice::WaitingFor {
                level: *level,
                blockers: blockers.clone(),
            };
        }
        Some(SyncError::CapabilityGateMissing { .. }) => {
            return CapabilityNotice::RelayNeedsUpdate;
        }
        _ => {}
    }
    match report.relay_capability {
        Some(l) if l.requested_sync_capability > own_level => {
            CapabilityNotice::AnotherDeviceNeedsUpdate
        }
        Some(_) => CapabilityNotice::None,
        None => match previous {
            CapabilityNotice::AnotherDeviceNeedsUpdate => previous,
            _ => CapabilityNotice::None,
        },
    }
}

// ----- Audio upload lane status (S2) -----
//
// The audio uploader runs on its OWN thread (independent of the changeset drain — a
// 599 MB upload must never starve changeset sync). This process-global cell is the same
// one-way channel pattern as `DrainProgress`/`DrainHealth`: the uploader publishes its
// latest lane counts each cycle; `build_status_dto` reads them into the status DTO under
// the DISTINCT "audio-upload" label (never merged with changeset health). Never carries
// token material or a plaintext path.

/// Point-in-time audio-upload lane snapshot surfaced to the Sync panel.
#[derive(Debug, Default, Clone, Copy)]
struct AudioLaneSnapshot {
    /// Outstanding work across BOTH priorities (pending + sealing + uploading).
    outstanding: u64,
    /// Of `outstanding`, the low-priority backfill lane (the D9 historical library walk).
    backfill_outstanding: u64,
    /// Entries the uploader marked `failed` (needs attention; app-start + manual retry).
    failed: u64,
    /// Cumulative blobs the relay confirms it holds for this device (queue rows in `done`).
    uploaded_total: u64,
    /// Whether the idempotent backfill walk has completed on this device (D9).
    backfill_complete: bool,
}

/// The uploader publishes the whole snapshot each cycle; `reset()` (uploader stopped /
/// signed out) clears it so a poll never shows a stale upload backlog.
static AUDIO_LANE: PubCell<AudioLaneSnapshot> = PubCell::new();

/// The `exp` (unix seconds) claim of a JWT, decoded WITHOUT verifying the signature.
/// This is only used to schedule a proactive refresh (A5) — a scheduling hint, not a
/// trust decision — so an unverified read of the public claim is acceptable client-side.
/// Returns `None` if the token is not a well-formed JWT with a numeric `exp`.
fn jwt_exp_unverified(token: &str) -> Option<i64> {
    let payload_b64 = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    v.get("exp")?.as_i64()
}

/// True if the access token is expired or within `skew` seconds of expiry (so the drain
/// should refresh proactively rather than eat a first-cycle 401).
fn access_token_stale(token: &str, skew_secs: i64) -> bool {
    match jwt_exp_unverified(token) {
        Some(exp) => chrono::Utc::now().timestamp() + skew_secs >= exp,
        None => false, // unknown shape → let the 401 path handle it.
    }
}

/// Why a token refresh failed — the distinction that decides whether the drain SIGNS OUT or
/// merely RETRIES. Conflating these is the R3 HIGH bug: a spent refresh token (crash-window
/// lockout) must sign out, but a momentary relay outage must NOT.
#[derive(Debug)]
enum RefreshFailure {
    /// The relay REJECTED the refresh token (HTTP 401) — or there is no refresh token to
    /// present. This is TERMINAL for the session: rotation already spent the old token, and
    /// the relay's reuse detection (server `auth.rs` `refresh()`: a rotated/revoked token
    /// re-presented → the WHOLE token family is revoked → 401) means no retry can ever
    /// recover it. Only a fresh sign-in does. Carries no token material.
    Rejected(String),
    /// The relay was UNREACHABLE (reqwest `is_connect()` / `is_timeout()`). The refresh token
    /// is STILL VALID — this is a connectivity blip, not auth expiry. Retry next cycle; NEVER
    /// sign out. Surfaced as the amber "can't reach relay" state.
    Network(String),
    /// Any other transient failure (5xx, body decode, a local store error). The refresh token
    /// is presumed still valid; retry next cycle. Surfaced as the "sync error" state.
    Transient(String),
}

/// A fresh access token, from the persisted refresh token (Bug A). On failure returns a typed
/// [`RefreshFailure`] so the caller distinguishes a REJECTED token (sign out) from an
/// UNREACHABLE relay (retry).
///
/// If the reply to an earlier renewal was lost, the relay answers with what it sent then
/// (SYNC_SPEC §5.8), and hours later that access token has run out. Then this renews once more,
/// so no caller takes the expired token for the end of the sign-in. Only once: a relay that
/// keeps sending expired tokens is not asked again and again.
async fn refresh_access_token() -> Result<String, RefreshFailure> {
    let _one_at_a_time = RENEWING.lock().await;
    Ok(renew().await?.0)
}

/// One renewal at a time: a spent refresh token that comes back can make the relay end the
/// session. Everyone who needs a fresh token waits behind the one request.
static RENEWING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// An access token to use instead of `old`, and whether it was renewed for this. The status poll
/// and the drain hold the same token when it runs out, so the second one gets what the first one
/// saved. A saved token can have run out as well, so the caller asks again until it was renewed:
/// only a refusal of a renewed token that is in date, by the [`Lifetime`] it comes with, is final.
async fn token_instead_of(old: &str) -> Result<(String, Option<Lifetime>), RefreshFailure> {
    let _one_at_a_time = RENEWING.lock().await;
    let saved = load_session().map_err(RefreshFailure::Transient)?;
    match saved {
        Some(s) if !s.bearer.is_empty() && s.bearer != old => Ok((s.bearer, None)),
        _ => renew()
            .await
            .map(|(access, lifetime)| (access, Some(lifetime))),
    }
}

/// When a renewed access token runs out, by [`since_boot`]. `None` if the relay's answer didn't
/// say: then the token counts as in date, so a refusal of it is final.
#[derive(Clone, Copy)]
struct Lifetime(Option<Duration>);

impl Lifetime {
    /// The relay takes a token for another minute, so one refused for its age is always past this.
    fn ran_out(self) -> bool {
        self.0.is_some_and(|end| since_boot() >= end)
    }
}

/// A clock that nobody sets and that runs on while the computer sleeps. `Instant` stops during
/// sleep on macOS and Linux, but not on Windows.
fn since_boot() -> Duration {
    #[cfg(unix)]
    let now = {
        #[cfg(target_vendor = "apple")]
        const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC_RAW;
        #[cfg(not(target_vendor = "apple"))]
        const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;
        let mut t = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `t` is a valid timespec to write to. The clock exists on every system the app
        // runs on; if the call failed, `t` would stay 0 and every token would count as in date.
        unsafe { libc::clock_gettime(CLOCK, &mut t) };
        Duration::new(t.tv_sec.unsigned_abs(), t.tv_nsec as u32)
    };
    #[cfg(not(unix))]
    let now = {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed()
    };
    #[cfg(test)]
    let now = now + Duration::from_secs(TEST_CLOCK_AHEAD.load(Ordering::SeqCst));
    now
}

/// How far a test has moved [`since_boot`], in seconds.
#[cfg(test)]
static TEST_CLOCK_AHEAD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Renewed tokens in a row that ran out before the relay took one for anything. A long cycle or
/// a sleep explains one; a relay that refuses them all must not be asked for ever.
#[derive(Default)]
struct RanOutInARow(u32);

impl RanOutInARow {
    const MAX: u32 = 3;

    /// Another one ran out. Whether to renew again; `worked` if it moved the sync on first.
    fn renew_again(&mut self, worked: bool) -> bool {
        self.0 = if worked { 1 } else { self.0 + 1 };
        self.0 < Self::MAX
    }
}

/// [`refresh_access_token`] for a caller that holds [`RENEWING`].
async fn renew() -> Result<(String, Lifetime), RefreshFailure> {
    let (access, lifetime, ran_out) = renew_once().await?;
    if !ran_out {
        return Ok((access, lifetime));
    }
    tracing::info!("sync: that was the answer to an earlier renewal; renewing again");
    let (access, lifetime, _) = renew_once().await?;
    Ok((access, lifetime))
}

/// One `POST /auth/refresh`: the access token, how long it lasts, and whether it had already run
/// out when the relay sent it. The ROTATED pair (new access + new refresh) is persisted to the
/// store AND the in-memory cache BEFORE it returns: rotation spends the old refresh token, so
/// losing the new one could lock the account out. NEVER logs any token.
async fn renew_once() -> Result<(String, Lifetime, bool), RefreshFailure> {
    const TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 30 });
    let session = load_session()
        .map_err(RefreshFailure::Transient)?
        .ok_or_else(|| RefreshFailure::Rejected("not signed in".to_string()))?;
    let refresh_token = session.refresh_token.clone().ok_or_else(|| {
        RefreshFailure::Rejected("no refresh token on this session — sign in again".to_string())
    })?;
    let url = format!("{}/auth/refresh", base_url(&session.server_url));
    let resp = post_refresh(&url, refresh_token.clone(), TIMEOUT).await?;
    let received = since_boot();
    match classify_refresh_status(resp.status()) {
        // A declined request is refused with its own code (§15.10).
        Some(RefreshFailure::Rejected(reason)) => {
            note_refused_renewal(&session, &resp.text().await.unwrap_or_default());
            Err(RefreshFailure::Rejected(reason))
        }
        // Clean status — decode the rotated pair and persist it before handing back the access
        // token (persist-before-use: rotation already spent the presented refresh token).
        None => {
            let relay_time = relay_time(resp.headers());
            let tokens: TokenResponse = resp
                .json()
                .await
                .map_err(|e| RefreshFailure::Transient(e.to_string()))?;
            let access = tokens.access_token.clone();
            // Merged, so that signing out or in again meanwhile isn't undone.
            let stored = update_session(|s| {
                if s.refresh_token == Some(refresh_token) {
                    s.bearer = tokens.access_token;
                    s.refresh_token = Some(tokens.refresh_token);
                }
            })
            .map_err(RefreshFailure::Transient)?;
            if stored.bearer != access {
                return Err(RefreshFailure::Transient(
                    "the sign-in changed meanwhile".to_string(),
                ));
            }
            // A minute early: it has to last for the work that follows.
            let left = |now: i64| Some(jwt_exp_unverified(&access)?.saturating_sub(now));
            let ran_out = left(relay_time.unwrap_or_else(|| chrono::Utc::now().timestamp()))
                .is_some_and(|secs| secs <= 60);
            // Only by the relay's clock: with ours, a wrong clock would decide.
            let lifetime = Lifetime(relay_time.and_then(left).and_then(|secs| {
                received.checked_add(Duration::from_secs(secs.max(0).unsigned_abs()))
            }));
            Ok((access, lifetime, ran_out))
        }
        Some(fail) => Err(fail),
    }
}

/// The time by the relay that sent this answer, because this computer's clock may be wrong.
fn relay_time(headers: &reqwest::header::HeaderMap) -> Option<i64> {
    headers
        .get(reqwest::header::DATE)
        .and_then(|d| d.to_str().ok())
        .and_then(|d| chrono::DateTime::parse_from_rfc2822(d).ok())
        .map(|d| d.timestamp())
}

/// The client for requests the sync loop, Turn off sync and the status poll wait on: the
/// transport's connect and read limits, so a relay that stops answering can't hold them.
fn relay_client() -> reqwest::Client {
    yapstack_sync::transport::client_with_limits(relay_limits())
}

#[cfg(not(test))]
fn relay_limits() -> yapstack_sync::transport::Timeouts {
    yapstack_sync::transport::Timeouts::default()
}

#[cfg(test)]
thread_local! {
    /// Shorter limits for a test on this thread.
    static TEST_RELAY_LIMITS: std::cell::Cell<Option<yapstack_sync::transport::Timeouts>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn relay_limits() -> yapstack_sync::transport::Timeouts {
    TEST_RELAY_LIMITS
        .with(std::cell::Cell::get)
        .unwrap_or_default()
}

/// The SSE wakeup stream, limited: a stream gone silent (no keep-alive within the read limit)
/// ends, and the lane reconnects instead of waiting on it forever.
async fn subscribe_wakeups(
    server_url: &str,
    bearer: &str,
    on_wake: impl FnMut(i64),
) -> Result<(), yapstack_sync::SyncError> {
    yapstack_sync::transport::stream_wakeups(&relay_client(), server_url, bearer, on_wake).await
}

/// Send `POST /auth/refresh`, limited so a relay that stops answering doesn't hold the drain.
/// `timeout` also bounds the whole request, since everyone who needs a fresh token waits on it.
async fn post_refresh(
    url: &str,
    refresh_token: String,
    timeout: Duration,
) -> Result<reqwest::Response, RefreshFailure> {
    relay_client()
        .post(url)
        .timeout(timeout)
        .json(&RefreshRequest { refresh_token })
        .send()
        .await
        // A connect/timeout failure means the relay is unreachable — NOT that the token is
        // bad; the classification mirrors the T025 probe / transport layer (no string parse).
        .map_err(|e| {
            if e.is_connect() || e.is_timeout() {
                RefreshFailure::Network(e.to_string())
            } else {
                RefreshFailure::Transient(e.to_string())
            }
        })
}

/// Classify a refresh response STATUS into the terminal-vs-transient decision (pure, so the
/// "401 ⇒ sign out, 5xx ⇒ retry" rule is unit-tested without a live relay). `None` means the
/// status is a success the caller should decode. A 401 is the relay rejecting the refresh
/// token (reuse-detection family revocation on a spent token) → [`RefreshFailure::Rejected`];
/// any other non-2xx is a server-side transient → [`RefreshFailure::Transient`].
fn classify_refresh_status(status: reqwest::StatusCode) -> Option<RefreshFailure> {
    if status.is_success() {
        None
    } else if status == reqwest::StatusCode::UNAUTHORIZED {
        Some(RefreshFailure::Rejected(
            "relay rejected the refresh token (401)".to_string(),
        ))
    } else {
        Some(RefreshFailure::Transient(format!(
            "relay error {}",
            status.as_u16()
        )))
    }
}

/// The `DrainHealth` a failed refresh maps to WITHOUT signing out — i.e. for the retryable
/// [`RefreshFailure::Network`] / [`RefreshFailure::Transient`] cases. Returns `None` for a
/// [`RefreshFailure::Rejected`], which is terminal and handled by `expire_session_terminally`
/// instead. Pure — makes the "network ⇒ unreachable, transient ⇒ failing, rejected ⇒ sign
/// out" decision unit-testable.
fn retryable_refresh_health(f: &RefreshFailure) -> Option<DrainHealth> {
    match f {
        RefreshFailure::Rejected(_) => None,
        RefreshFailure::Network(m) => Some(DrainHealth::Unreachable(m.clone())),
        RefreshFailure::Transient(m) => Some(DrainHealth::Failing(m.clone())),
    }
}

/// Strip the spent credentials (access + refresh tokens) from a session while KEEPING
/// everything else — email, server URL, vault handle, `sync_enabled`, device identity. Pure:
/// the caller persists the result. This is what makes a terminal refresh failure recoverable
/// WITHOUT a full sign-out: the session record survives so `sync_status` still surfaces the
/// AuthExpired ("sign in again") state, but the already-spent refresh token is gone, so the
/// next boot presents NO refresh token (an immediate local error) instead of re-presenting the
/// rotated one to the relay's reuse detector.
fn invalidate_session_credentials(mut s: Session) -> Session {
    s.bearer = String::new();
    s.refresh_token = None;
    s
}

/// Whether a fresh sign-in keeps sync on: it was on for this account and device, and the
/// device is still in the signed roster. `sync_enabled = false` here would turn sync off for
/// everyone whose sign-in expired, which a password change on another device also causes.
fn keeps_sync_on(prior: Option<&Session>, tenant_id: Uuid, client_id: Uuid, active: bool) -> bool {
    active
        && prior
            .is_some_and(|s| s.sync_enabled && s.tenant_id == tenant_id && s.client_id == client_id)
}

/// React to a TERMINAL refresh failure (the relay rejected the refresh token, or none exists):
/// wipe the spent credentials from the persisted session (keeping the session record + device
/// identity, T019) and raise [`DrainHealth::AuthExpired`] so the UI lands on the "Session
/// expired — sign in again" surface (T023/R2) — never a retry loop, never a generic error.
///
/// We deliberately DO NOT call `clear_session` (which would drop the whole session and degrade
/// the UI to the neutral "disconnected/off" state, NOT the AuthExpired surface the requirement
/// names): instead we keep the record and null only the tokens. Order matters — the store
/// write happens first, then the `DRAIN_HEALTH` publish. Returns whether AuthExpired newly
/// transitioned (for one-shot logging). NEVER logs tokens.
fn expire_session_terminally() -> bool {
    match load_session() {
        Ok(Some(s)) => {
            let stripped = invalidate_session_credentials(s);
            if let Err(e) = store_session(&stripped) {
                tracing::warn!("sync drain: could not persist expired-session state: {e}");
            }
        }
        Ok(None) => {} // already signed out — nothing to strip.
        Err(e) => tracing::warn!("sync drain: reading session during expiry failed: {e}"),
    }
    DRAIN_HEALTH.set_if_changed(DrainHealth::AuthExpired)
}

/// Tauri event emitted to the frontend after a drain cycle that MERGED pulled peer
/// changes (`applied > 0`). Item 2 (R6): the drain applies remote writes to the live DB
/// but nothing told the frontend, so pulled sessions/notes/folders only appeared after an
/// app restart. The store listens for this and refreshes the coarse queries (debounced).
pub const SYNC_APPLIED_EVENT: &str = "sync://applied";

/// Payload for [`SYNC_APPLIED_EVENT`]. Counts only — no row content, table names are the
/// coarse hint the frontend already refreshes wholesale (no fine-grained invalidation v1).
#[derive(Clone, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
struct SyncAppliedEvent {
    /// Rows merged from peers this cycle (the trigger; always > 0 when emitted).
    applied: usize,
    /// Rows deferred to quarantine this cycle (unknown-column schema gap).
    quarantined: usize,
    /// Quarantined rows replayed this cycle once their column existed.
    replayed: usize,
}

/// The [`SYNC_APPLIED_EVENT`] payload for a drain cycle, or `None` when nothing peer-visible
/// was merged. Extracted from the drain loop so the "emit iff `applied > 0`" decision is
/// unit-testable without a running Tauri app (item 2). A purely quarantine/replay cycle
/// changes no currently-visible rows, so it does NOT trigger a refresh.
fn applied_event_for(report: &outbox::DrainReport) -> Option<SyncAppliedEvent> {
    (report.applied > 0).then_some(SyncAppliedEvent {
        applied: report.applied,
        quarantined: report.quarantined,
        replayed: report.replayed,
    })
}

/// Minimum wall-clock gap between MID-CYCLE [`SYNC_APPLIED_EVENT`] emissions.
const APPLIED_PROGRESS_INTERVAL: Duration = Duration::from_millis(500);

/// Mid-cycle progress reporter for `drain_once_with_progress`. A catch-up merges the WHOLE
/// relay backlog inside one drain cycle, so the end-of-cycle emit below only fires after the
/// entire backlog has landed — minutes during which the UI shows nothing of what already
/// merged. This emits the same event as rows land, throttled to one per
/// [`APPLIED_PROGRESS_INTERVAL`] (the store debounces on top). `quarantined`/`replayed` are 0
/// because neither is known until the cycle ends; the end-of-cycle emit carries the real
/// totals. Runs on the drain thread between merge transactions, so it must stay cheap.
fn applied_progress_emitter(announce: &impl Fn(SyncAppliedEvent)) -> impl FnMut(u64) + '_ {
    let mut last = Instant::now();
    move |applied| {
        if last.elapsed() < APPLIED_PROGRESS_INTERVAL {
            return;
        }
        last = Instant::now();
        announce(SyncAppliedEvent {
            applied: applied as usize,
            quarantined: 0,
            replayed: 0,
        });
    }
}

/// How a running drain tells the frontend that a merge landed.
fn applied_announcer(app: tauri::AppHandle) -> impl Fn(SyncAppliedEvent) + Send + 'static {
    move |ev| {
        if let Err(e) = app.emit(SYNC_APPLIED_EVENT, ev) {
            tracing::warn!("sync drain: emit {SYNC_APPLIED_EVENT} failed: {e}");
        }
    }
}

/// Keep the published progress truthful during a cycle: a push as it goes up, and during a
/// long pull how far behind this device still is, after each page and from the moment a
/// recovery sends it back to pull again. Puts the relay's newest change as of that recovery
/// in `recovery_tip`.
fn cycle_progress<'a>(
    conn: &'a Connection,
    published: &'static PubCell<DrainProgress>,
    last_tip: Option<i64>,
    recovery_tip: &'a mut Option<i64>,
    mut on_applied: impl FnMut(u64) + 'a,
) -> impl FnMut(outbox::Progress) + 'a {
    move |progress| match progress {
        outbox::Progress::Applied(rows) => on_applied(rows),
        // A push is going up: show it as syncing while it runs, not only after it lands. The
        // end of the cycle publishes the backlog left behind.
        outbox::Progress::Pushing { entries, bytes } => {
            let prev = published.get();
            published.set(DrainProgress {
                pending_entries: entries,
                pending_bytes: bytes,
                syncing: entries > 0,
                ..prev
            });
        }
        outbox::Progress::Pulling { cursor, tip } => {
            *recovery_tip = tip.or(*recovery_tip);
            let behind = recovery_tip.or(last_tip).map_or(0, |t| (t - cursor).max(0)) as u64;
            // This cycle's push has run, so the backlog from before it no longer holds.
            let prev = published.get();
            let pending = outbox::pending(conn).unwrap_or(outbox::OutboxPending {
                entries: prev.pending_entries,
                bytes: prev.pending_bytes,
            });
            // There is more to pull, so this device is behind even when the tip it knew is
            // stale and the count reads 0.
            published.set(DrainProgress {
                pending_entries: pending.entries,
                pending_bytes: pending.bytes,
                syncing: pending.entries > 0,
                catching_up: pending.entries == 0,
                pull_behind: behind,
                ..prev
            });
        }
    }
}

/// Boot-time hook (called from the Tauri `setup` closure): if the keychain holds an
/// enabled session, ensure the live DB is CRR-prepared (running the one-time A3
/// cutover if this device was enabled under the old copy architecture — the owner's
/// Mac migrates itself on next restart with no re-click) and start the drain on the
/// LIVE CRR DB. No-op when signed out or sync not yet enabled.
pub fn start_drain_if_enabled(
    app: &tauri::AppHandle,
    live_db: &Path,
    runtime: &SyncRuntimeState,
    db_service: &crate::db_service::DbServiceState,
) {
    let session = match load_session() {
        Ok(Some(s)) if s.sync_enabled => s,
        Ok(_) => return,
        Err(e) => {
            tracing::warn!("sync: keychain read failed at boot: {e}");
            return;
        }
    };
    let vault_key = match session.vault_key() {
        Ok(k) => k,
        Err(e) => {
            tracing::error!("sync: {e}");
            return;
        }
    };
    // Already-enabled migration (A3): if this device is enabled but the live DB is not
    // yet CRR (old copy architecture, or enabled before this build), run the cutover
    // ONCE now — same backup + rollback discipline as the Enable button.
    match live_is_crr_prepared(live_db) {
        Ok(false) => {
            tracing::info!(
                "sync: enabled device with a non-CRR live DB — running one-time A3 cutover"
            );
            if let Err(e) = perform_cutover(live_db, db_service) {
                tracing::error!("sync: auto-cutover failed at boot; drain not started: {e}");
                return;
            }
        }
        Ok(true) => discard_legacy_sync_copy(live_db),
        // Indeterminate: never auto-cut over on a probe error (it would swap the file and
        // zero the watermarks on a DB that may already be prepared and merely locked).
        Err(e) => {
            tracing::error!(
                "sync: could not determine whether the live DB is sync-prepared ({e}); \
                 auto-cutover skipped and drain not started"
            );
            return;
        }
    }
    // Item 1: reconcile the DB's account binding OUTSIDE the CRR idempotency gate above — an
    // account SWITCH since the last boot (or a DB that never recorded a binding) resets the
    // watermarks + outbox before the drain starts, so the boot drain can never silently
    // zero-sync a new account behind account A's stale watermark. Same-account boot is a no-op.
    if let Err(e) = reconcile_account_binding(live_db, session.tenant_id) {
        tracing::error!("sync: account-binding reconcile failed at boot; drain not started: {e}");
        return;
    }
    match spawn_drain(
        applied_announcer(app.clone()),
        app_audio_dir(app),
        live_db.to_path_buf(),
        session.server_url,
        session.bearer,
        vault_key,
        session.epoch,
        session.tenant_id,
        session.client_id,
    ) {
        Ok(handle) => {
            runtime.lock().unwrap_or_else(|e| e.into_inner()).drain = Some(handle);
        }
        Err(e) => tracing::error!("sync: drain spawn failed at boot: {e}"),
    }
}

/// Spawn the drain on its own OS thread with a **current-thread** tokio runtime.
/// The `rusqlite::Connection` (and thus the `!Send` `drain_once` future) lives
/// entirely on this thread — never crossing a thread boundary. After each cycle
/// that applied or replayed changes we run `cascade_gc` + `enforce_uniqueness`
/// (the drain itself only replays quarantine; the merge-time invariants are the
/// desktop's responsibility per the T010 handoff).
// The drain is parameterised by the full session tuple plus the AppHandle it emits
// `sync://applied` on; grouping these into a struct would not aid clarity here.
#[allow(clippy::too_many_arguments)]
fn spawn_drain(
    announce: impl Fn(SyncAppliedEvent) + Send + 'static,
    // The app's own audio folder, one of the folders whose recordings this device uploads.
    app_audio: Option<PathBuf>,
    sync_db: PathBuf,
    server_url: String,
    bearer: String,
    vault_key: [u8; 32],
    epoch: u32,
    tenant_id: Uuid,
    // This install's persistent §7.1 client_id (from the identity keychain entry, via the
    // session). Passed in — rather than minted per-DB by `state::client_id` — so the device
    // that AUTHORS changesets is the SAME device listed in the signed roster (§7.5).
    client_id: Uuid,
) -> Result<DrainHandle, String> {
    // A fresh drain starts from a clean health slate (clears any lingering auth-expired
    // / failing state from a previously stopped drain, e.g. after a re-login) and a clean
    // progress slate (session ack count resets; no stale backlog shown, T024). The relay
    // levels start from what this workspace persisted (ADR 0006 §5.6).
    reset_published_lane_state(persisted_relay_capability(&sync_db, tenant_id));
    // Re-arm the boot-stagger latch BEFORE the audio lane is spawned, so THIS drain's first
    // cycle (not a previous spawn's) is what releases the backfill walk.
    reset_first_drain_cycle();

    // S2: spawn the INDEPENDENT audio-upload lane before the changeset drain consumes the
    // session tuple. It opens its own connection to the same CRR live DB on its own thread
    // (a 599 MB upload must never block the changeset drain), and shares the persisted
    // bearer (reloaded when stale) rather than refreshing itself — two independent refreshers
    // would race the reuse-detection family revocation (T009). Best-effort: an uploader
    // spawn failure is logged and the changeset drain still starts.
    let (audio_shutdown, audio_join) = match spawn_audio_uploader(
        app_audio,
        sync_db.clone(),
        server_url.clone(),
        bearer.clone(),
        vault_key,
        epoch,
        tenant_id,
    ) {
        Ok((sd, jh)) => (sd, Some(jh)),
        Err(e) => {
            tracing::error!("sync: audio uploader spawn failed (upload lane disabled): {e}");
            (Arc::new(AtomicBool::new(true)), None)
        }
    };

    // Deliverable 1: the SSE wakeup subscriber. Best-effort — a spawn failure logs and leaves
    // the interval-only drain running (SSE only ADDS wakes). Uses its own copy of the
    // server_url + bearer (the drain closure below moves the originals).
    let (sse_shutdown, sse_join) = match spawn_sse_subscriber(server_url.clone(), bearer.clone()) {
        Ok((sd, jh)) => (Some(sd), Some(jh)),
        Err(e) => {
            tracing::error!("sync: sse subscriber spawn failed (live wakeups disabled): {e}");
            (None, None)
        }
    };
    // Deliverable 2: the local-write kick debouncer.
    let (kick_shutdown, kick_join) = match spawn_write_kick_debouncer() {
        Ok((sd, jh)) => (Some(sd), Some(jh)),
        Err(e) => {
            tracing::error!("sync: write-kick debouncer spawn failed (local kicks disabled): {e}");
            (None, None)
        }
    };

    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = shutdown.clone();

    let join = std::thread::Builder::new()
        .name("yapstack-sync-drain".into())
        .spawn(move || {
            let Some(rt) = current_thread_rt("sync drain") else {
                return;
            };

            // Open the CRR copy on THIS thread; the connection never leaves it.
            let db = match CrsqlDb::open(&sync_db) {
                Ok(db) => db,
                Err(e) => {
                    tracing::error!("sync drain: cannot open CRR db: {e}");
                    return;
                }
            };
            let conn = db.conn();
            if let Err(e) =
                prepare_drain_connection(conn, crate::db_service::SyncTableSetupFailures::process())
            {
                tracing::error!("sync drain: {e}");
                return;
            }
            let cipher = ChangesetCipher::new(
                vault_key,
                epoch,
                tenant_id,
                SYNC_SCHEMA_VERSION,
                CRSQLITE_ENGINE_VERSION,
            );
            let sv = SYNC_SCHEMA_VERSION as i32;
            let ev = CRSQLITE_ENGINE_VERSION as i32;

            // A5: if the persisted access token is already expired/near-expiry, refresh
            // proactively so the first cycle doesn't have to eat a 401 first. Staleness is
            // only a scheduling hint (unverified `exp`).
            let stale = access_token_stale(&bearer, 60);
            let info_url = server_url.clone();
            let transport = HttpTransport::new(server_url, bearer);
            let mut advisory = AdvisoryRefresher::new(transport.http_client(), info_url);
            let mut list_watch = ListWatch::new();
            // ADR 0006 §5: start from what earlier runs persisted for this workspace, so the
            // nudge and the version advisory show even before the relay answers.
            // (`RELAY_CAPABILITY` was seeded from the same row by the spawn's reset.)
            CAPABILITY_NOTICE.set_if_changed(seeded_capability_notice(
                yapstack_sync::state::relay_capability(conn, tenant_id).unwrap_or(None),
                yapstack_sync::SYNC_CAPABILITY_LEVEL,
            ));
            let mut last_min_client_version =
                yapstack_sync::state::relay_min_client_version(conn, tenant_id).unwrap_or(None);
            VERSION_ADVISORY.set_if_changed(advisory_for(
                env!("CARGO_PKG_VERSION"),
                last_min_client_version.as_deref(),
            ));
            if stale {
                match rt.block_on(token_instead_of(&transport.bearer())) {
                    Ok((new_access, _)) => transport.set_bearer(&new_access),
                    // R3 (HIGH — crash-window lockout): a stale access token we cannot refresh
                    // at BOOT because the relay REJECTED the refresh token is terminal. This is
                    // the exact crash-window case — the persisted refresh token was already
                    // rotated before we could save its replacement, so the relay's reuse
                    // detection revoked the family. Land on the AuthExpired surface and stop;
                    // do NOT enter the loop just to hot-eat 401s against a dead token.
                    Err(RefreshFailure::Rejected(e)) => {
                        if expire_session_terminally() {
                            tracing::warn!(
                                "sync drain: refresh token rejected at start — session expired; sign in again ({e})"
                            );
                        }
                        return;
                    }
                    // Unreachable / transient: the refresh token is still valid, so keep the
                    // (stale) bearer and let the in-loop 401 path retry once connectivity is
                    // back. A momentary outage must never sign the owner out.
                    Err(RefreshFailure::Network(e)) | Err(RefreshFailure::Transient(e)) => {
                        tracing::warn!("sync drain: proactive token refresh deferred (transient): {e}")
                    }
                }
            }

            // R12: seed the last-known relay tip so a device that booted BEHIND on the PULL
            // side shows an honest "catching up" state during the (possibly long) first drain
            // instead of a stale "up to date". ONE cheap `GET /sync/completeness` at spawn;
            // it is refreshed every cycle thereafter from the drain report (push tip /
            // clean-pull watermark), so this is the only added round-trip. A device that has
            // NEVER reached the relay must not read "up to date": a connectivity failure here
            // lands the existing amber `Unreachable` health (which takes precedence over both
            // catching-up and up-to-date), so the pre-first-sync window is honest.
            let mut last_server_max: Option<i64> = match rt.block_on(transport.completeness()) {
                Ok(c) => Some(c.max_changeset_seq),
                Err(e) => {
                    if e.is_network() {
                        DRAIN_HEALTH.set_if_changed(DrainHealth::Unreachable(e.to_string()));
                    }
                    tracing::debug!("sync: initial relay tip unknown (completeness failed): {e}");
                    None
                }
            };
            // Behind = last-known tip − pull watermark, clamped at 0 (0 when caught up or the
            // tip is unknown). This is the PULL backlog the up-to-date gate now honours.
            let behind_now = |server_max: Option<i64>| -> u64 {
                match (server_max, state::pull_watermark(conn)) {
                    (Some(m), Ok(wm)) => (m - wm).max(0) as u64,
                    _ => 0,
                }
            };
            let initial_behind = behind_now(last_server_max);
            // One-shot "catching up" transition log, mirroring `had_backlog` for the push side.
            let mut announced_catch_up = initial_behind > 0;
            if initial_behind > 0 {
                tracing::info!(
                    "sync: catching up — {initial_behind} changeset(s) behind the relay"
                );
            }

            // T024: measure the pre-existing backlog ONCE so a big initial sync announces
            // itself in the log and shows "syncing" in the UI immediately. `had_backlog`
            // gates the one-shot "up to date" transition log; `acked_session` is the
            // cumulative this-session ack count surfaced in the status payload.
            let mut had_backlog = match outbox::pending(conn) {
                Ok(p) => {
                    if p.entries > 0 {
                        tracing::info!(
                            "sync: pushing {} pending {} ({:.1} MiB)",
                            p.entries,
                            if p.entries == 1 { "entry" } else { "entries" },
                            p.bytes as f64 / (1024.0 * 1024.0)
                        );
                    }
                    DRAIN_PROGRESS.set(DrainProgress {
                        pending_entries: p.entries,
                        pending_bytes: p.bytes,
                        acked_this_session: 0,
                        syncing: p.entries > 0,
                        last_success: None,
                        catching_up: p.entries == 0 && initial_behind > 0,
                        pull_behind: initial_behind,
                        crypto_quarantined: outbox::crypto_quarantine_pending(conn).unwrap_or(0),
                        too_big_to_sync: too_big_to_sync(conn),
                    });
                    p.entries > 0
                }
                Err(e) => {
                    tracing::warn!("sync: initial backlog read failed: {e}");
                    false
                }
            };
            let mut acked_session: u64 = 0;
            // F2: consecutive cycles that hit a (non-fatal) transport error in either
            // direction. Flips the panel to a distinct failing state past the threshold; any
            // clean cycle resets it.
            let mut consecutive_errors: u32 = 0;
            let mut ran_out_in_a_row = RanOutInARow::default();

            // Set whenever a cycle merged work; consumed by the next CLEAN (fully-drained) cycle
            // so deterministic maintenance still runs when the merge and the drained-to-tip cycle
            // fall apart (a pull that failed mid-backlog advances the watermark but returns an
            // error). In-memory, so it starts armed: a skip recorded before a restart is lost.
            let mut maintenance = MaintenanceSchedule::at_startup();

            // Seed the SSE lane's watermark gate with our starting local pull position so an
            // early wake for an already-merged seq is skipped (deliverable 1).
            if let Ok(wm) = state::pull_watermark(conn) {
                pull_watermark_pub().store(wm, Ordering::Release);
            }

            let mut tip = TipCheck::default();

            while !stop.load(Ordering::SeqCst) {
                if let Err(e) = rt.block_on(hold_drain_or_end_while_removed(&stop)) {
                    tracing::warn!("sync drain: this device was removed; stopping drain ({e})");
                    break;
                }
                if stop.load(Ordering::SeqCst) {
                    break;
                }

                // After a wake or reconnect, say so before the first page lands. A failed
                // ask leaves the count unknown; this cycle's pull surfaces the failure.
                if tip.start_cycle(&DRAIN_PROGRESS) {
                    match rt.block_on(transport.completeness()) {
                        Ok(c) => last_server_max = Some(c.max_changeset_seq),
                        Err(e) => tracing::debug!("sync: relay tip unknown after resume: {e}"),
                    }
                }

                // R12: BEFORE the (possibly long, multi-page) drain, publish the catching-up
                // state if the last-known tip already says we are behind on the PULL. Without
                // this, a big catch-up pull would leave the UI on the PRIOR state (e.g. a stale
                // "up to date") for its whole grind — the exact display-honesty bug. Only
                // touches progress when actually behind, so a caught-up device never strobes.
                let start_behind = behind_now(last_server_max);
                if start_behind > 0 {
                    if !announced_catch_up {
                        tracing::info!(
                            "sync: catching up — {start_behind} changeset(s) behind the relay"
                        );
                        announced_catch_up = true;
                    }
                    let prev = DRAIN_PROGRESS.get();
                    DRAIN_PROGRESS.set(DrainProgress {
                        catching_up: prev.pending_entries == 0,
                        pull_behind: start_behind,
                        ..prev
                    });
                }

                CAPABILITY_RESETS.apply(conn);

                // A cycle now ALWAYS attempts BOTH push and pull (F1); a per-direction
                // transport error rides on the report rather than aborting the cycle. Only a
                // cycle-fatal LOCAL (sqlite/replay) fault returns `Err` — never crash the
                // thread on it; count it toward the failing threshold and retry next cycle.
                let mut recovery_tip = None;
                let mut on_progress = cycle_progress(
                    conn,
                    &DRAIN_PROGRESS,
                    last_server_max,
                    &mut recovery_tip,
                    applied_progress_emitter(&announce),
                );
                let mut report =
                    match rt.block_on(outbox::drain_once_with_progress(
                        conn, &cipher, &transport, client_id, sv, ev, &mut on_progress,
                    )) {
                        Ok(r) => r,
                        Err(e) => {
                            let msg = e.to_string();
                            if fail_surface_step(&mut consecutive_errors, true) == FailSurface::Surface
                                && DRAIN_HEALTH.set_if_changed(DrainHealth::Failing(msg.clone()))
                            {
                                tracing::warn!("sync drain cycle failed: {msg}");
                            }
                            std::thread::sleep(DRAIN_INTERVAL);
                            continue;
                        }
                    };

                // Bug A (T023), now covering BOTH directions (F1): a 401 in push OR pull →
                // refresh the access token once and retry the whole cycle.
                let mut lifetime = None;
                let watermark_before = state::pull_watermark(conn).unwrap_or(i64::MAX);
                if report.has_unauthorized() {
                    let retried = rt.block_on(async {
                        loop {
                            let token;
                            (token, lifetime) = token_instead_of(&transport.bearer()).await?;
                            transport.set_bearer(&token);
                            let again = outbox::drain_once_with_progress(
                                conn,
                                &cipher,
                                &transport,
                                client_id,
                                sv,
                                ev,
                                &mut on_progress,
                            )
                            .await;
                            let refused = again.as_ref().is_ok_and(|r| r.has_unauthorized());
                            if lifetime.is_some() || !refused {
                                return Ok(again);
                            }
                        }
                    });
                    match retried {
                        Ok(again) => {
                            report = match again {
                                Ok(r) => r,
                                Err(e) => {
                                    tracing::warn!("sync drain cycle failed after refresh: {e}");
                                    std::thread::sleep(DRAIN_INTERVAL);
                                    continue;
                                }
                            };
                        }
                        // R3 (HIGH): the relay REJECTED the refresh token (401 — reuse
                        // detection revoked the family after the crash-rotation window), or
                        // there is none. Terminal: strip the spent credentials + raise
                        // AuthExpired ("sign in again"), then stop. NEVER hot-loop a dead token,
                        // and never re-present the spent token on the next boot.
                        Err(RefreshFailure::Rejected(e)) => {
                            if expire_session_terminally() {
                                tracing::warn!(
                                    "sync drain: refresh token rejected — session expired; stopping drain (sign in again) ({e})"
                                );
                            }
                            break;
                        }
                        // R3: couldn't refresh RIGHT NOW (relay unreachable / 5xx), but the
                        // refresh token is still valid — a connectivity blip, not auth expiry.
                        // Surface it (unreachable vs failing) and retry next cycle; do NOT sign
                        // out. `retryable_refresh_health` never returns None here (Rejected is
                        // handled above).
                        Err(fail) => {
                            if let Some(health) = retryable_refresh_health(&fail) {
                                if fail_surface_step(&mut consecutive_errors, true)
                                    == FailSurface::Surface
                                    && DRAIN_HEALTH.set_if_changed(health)
                                {
                                    tracing::warn!(
                                        "sync drain: token refresh deferred — {fail:?}"
                                    );
                                }
                            }
                            std::thread::sleep(DRAIN_INTERVAL);
                            continue;
                        }
                    }
                }
                // Refresh succeeded but a direction STILL 401'd. If the new token ran out during
                // a long cycle or a sleep, the next cycle renews again. Refused while in date,
                // the token is truly dead. Terminal, same treatment as a rejected refresh.
                let refused = report.has_unauthorized();
                let ran_out = refused && lifetime.is_some_and(Lifetime::ran_out);
                if !refused {
                    ran_out_in_a_row = RanOutInARow::default();
                }
                let worked = report.pushed > 0 || report.pull_watermark > watermark_before;
                if refused && !(ran_out && ran_out_in_a_row.renew_again(worked)) {
                    if expire_session_terminally() {
                        tracing::warn!(
                            "sync drain: refreshed token still rejected — session expired; stopping drain"
                        );
                    }
                    break;
                }

                // Reinstate the stripped FK cascade + UNIQUE invariants deterministically after a
                // merge (R4/R5). The proven-guards make maintenance safe against SYNTHETIC-DEFAULT
                // partial rows (cascade only touches PROVEN-DELETED parents; dedup only rows whose
                // relevant columns are PROVEN-MERGED). But `proven ⇏ fresh`: a proven-but-STALE
                // editable LWW winner (notes.updated_at, tags.name) read on a PARTIAL pull can pick
                // the wrong winner and permanently tombstone a genuine row. So only run on a CLEAN,
                // fully-drained pull (`pull_error.is_none()` — the same drained-to-tip signal
                // `drain_once` uses), where every column's latest edit up to the tip is present.
                // FP1: also held while stashed rows fail to replay (a later value may be
                // stuck behind an earlier one), and rerun once a table it skipped appears.
                if maintenance.due(&report, || schema::crr_sync_tables(conn).ok()) {
                    let mut skipped = 0usize;
                    match cascade::cascade_gc(conn) {
                        Ok(s) => skipped += s.skipped,
                        Err(e) => tracing::warn!("sync drain: cascade_gc: {e}"),
                    }
                    match uniqueness::enforce_uniqueness(conn) {
                        Ok(s) => skipped += s.skipped,
                        Err(e) => tracing::warn!("sync drain: enforce_uniqueness: {e}"),
                    }
                    maintenance.ran(skipped, schema::crr_sync_tables(conn).ok());
                }

                // Item 3 (R6): pull-side observability. The push transitions log above; before
                // this the PULL/apply half was a black box (Round-5 Windows logs had ZERO pull
                // lines across hours of syncing). Log per cycle ONLY when a merge actually landed
                // — never per idle cycle, counts only, no row content or secrets.
                if report.applied > 0 || report.quarantined > 0 || report.replayed > 0 {
                    tracing::info!(
                        "sync: pulled and applied {} change(s) ({} quarantined, {} replayed; \
                         {} waiting for an app update, {} failed to apply)",
                        report.applied,
                        report.quarantined,
                        report.replayed,
                        report.replay_waiting,
                        report.replay_failed
                    );
                }

                // Item 2 (R6): tell the frontend a merge landed so it can refresh the affected
                // views WITHOUT an app restart. Only when peer rows were actually applied
                // (`applied > 0`); a purely-quarantine/replay cycle changes no visible rows.
                // Best-effort emit — a missing webview (not yet mounted) must never wedge the
                // drain, exactly like `device_broker`'s `devices-changed`.
                if let Some(ev) = applied_event_for(&report) {
                    announce(ev);
                }

                // ADR 0006 §5: the capability notice for lane status (update required, held
                // push with its blockers, or the "another device needs you to update" nudge),
                // and the levels persisted per workspace for UX (never for authorization).
                CAPABILITY_NOTICE.set_if_changed(capability_notice(
                    &report,
                    CAPABILITY_NOTICE.get(),
                    yapstack_sync::SYNC_CAPABILITY_LEVEL,
                ));
                publish_relay_capability(
                    &RELAY_CAPABILITY,
                    conn,
                    tenant_id,
                    report.relay_capability,
                );
                // ADR 0006 §5.9: refresh the version advisory on the first cycle, on a
                // reachability flip, and otherwise every 15 min, without ever waiting on it;
                // keep the last-seen minimum while the relay is unreachable.
                let reachable = !report
                    .first_transport_error()
                    .is_some_and(yapstack_sync::SyncError::is_network);
                if let Some(fetched) = advisory.tick(&rt, Instant::now(), reachable) {
                    apply_min_client_version(
                        conn,
                        tenant_id,
                        &mut last_min_client_version,
                        fetched,
                    );
                }
                VERSION_ADVISORY.set_if_changed(advisory_for(
                    env!("CARGO_PKG_VERSION"),
                    last_min_client_version.as_deref(),
                ));
                // CRYPTO_SPEC §15.9: a device added elsewhere is noticed within 15 minutes.
                if reachable {
                    list_watch.tick(&rt, Instant::now());
                }

                // A refusal can mean this device was removed. Only the device list can tell.
                let removed = report.is_forbidden()
                    && rt.block_on(check_if_removed()).unwrap_or_else(|e| {
                        tracing::debug!("sync drain: device list: {e}");
                        false
                    });

                // F2: surface the tolerated push/pull transport errors via the existing
                // DrainHealth channel — before this the owner had ZERO feedback while a push or
                // pull silently failed every cycle.
                match reportable_error(&report) {
                    _ if removed || ran_out => consecutive_errors = 0,
                    // A transient relay error (push OR pull): count it, and after a
                    // short run flip the panel to a distinct state carrying the VERBATIM error.
                    // R3: a transport-layer CONNECTIVITY failure (typed
                    // `SyncError::Network`, classified in the transport — never by string
                    // match) becomes the amber "unreachable" state; every other relay error
                    // stays the destructive "failing" state.
                    Some(e) => {
                        let msg = e.to_string();
                        let health = if e.is_network() {
                            DrainHealth::Unreachable(msg.clone())
                        } else {
                            DrainHealth::Failing(msg.clone())
                        };
                        if fail_surface_step(&mut consecutive_errors, true) == FailSurface::Surface
                            && DRAIN_HEALTH.set_if_changed(health)
                        {
                            tracing::warn!(
                                "sync drain: relay error on {consecutive_errors} consecutive cycles: {msg}"
                            );
                        }
                    }
                    // A fully clean cycle — clear the run and any prior failing state.
                    // A clean relay cycle still isn't healthy while stashed peer changes keep
                    // failing to apply (FP1): that is a possible corruption signal, distinct from
                    // rows merely waiting for an app update, which stay Ok.
                    None => {
                        fail_surface_step(&mut consecutive_errors, false);
                        let health = replay_health(report.replay_failed);
                        if DRAIN_HEALTH.set_if_changed(health.clone()) {
                            if let DrainHealth::Failing(msg) = &health {
                                tracing::warn!("sync drain: {msg}");
                            }
                        }
                    }
                }

                drop(on_progress);
                last_server_max = relay_tip_after(recovery_tip.or(last_server_max), &report);
                tip.after_cycle(report.pull_error.as_ref());
                // Behind after this cycle: the last-known tip minus the watermark we reached.
                // A CLEAN full pull drives this to 0; a failed/partial pull leaves the honest
                // shortfall so we never claim "up to date" over an un-merged peer backlog.
                let pull_behind = last_server_max
                    .map_or(0i64, |m| (m - report.pull_watermark).max(0)) as u64;
                // Publish the LOCAL pull watermark for the SSE lane's wake gate (deliverable 1):
                // a subsequent wake at or below this seq is already merged and skipped.
                pull_watermark_pub().store(report.pull_watermark, Ordering::Release);

                // T024 progress: recompute the backlog from the outbox after this cycle's
                // push, accumulate the session ack count, and log ONLY on real progress /
                // transitions — never every idle 5s cycle.
                acked_session += report.pushed as u64;
                match outbox::pending(conn) {
                    Ok(p) => {
                        if report.pushed > 0 {
                            tracing::info!(
                                "sync: pushed {} {}, {} remaining",
                                report.pushed,
                                if report.pushed == 1 { "entry" } else { "entries" },
                                p.entries
                            );
                            had_backlog = true;
                        } else if !had_backlog && p.entries > 0 {
                            // Fresh local writes appeared this cycle but could not be pushed
                            // yet — announce the new backlog once.
                            tracing::info!(
                                "sync: pushing {} pending {} ({:.1} MiB)",
                                p.entries,
                                if p.entries == 1 { "entry" } else { "entries" },
                                p.bytes as f64 / (1024.0 * 1024.0)
                            );
                            had_backlog = true;
                        }
                        // "Up to date" (R12) counts ONLY when ALL hold:
                        //   1. the outbox is empty (`p.entries == 0`) — push fully acked;
                        //   2. the PULL watermark has reached the last-known relay tip
                        //      (`pull_behind == 0`) — the fix: an empty outbox is NOT up to
                        //      date while a peer's changesets remain un-merged;
                        //   3. no transport error this cycle (`clean`) — else we'd claim success
                        //      mid-failure.
                        // Item 1: a crypto-quarantined changeset does NOT block "up to date". The
                        // pull ADVANCED past it (watermark at the tip), so the device IS caught up
                        // — honestly, WITH a standing "N unreadable" warning surfaced separately
                        // via `crypto_quarantined`. This is the deliberate change from the old R5
                        // halt (which kept the device perpetually "catching up"): caught-up and
                        // a durable warning now coexist.
                        // While (2) fails we publish a DISTINCT `catching_up` state carrying the
                        // honest `pull_behind` count; connectivity/auth health (Unreachable /
                        // Failing / AuthExpired) already takes precedence over both in
                        // `build_status_dto` (unreachable/failing > catching-up > up-to-date).
                        let clean = report.first_transport_error().is_none();
                        let caught_up = p.entries == 0 && pull_behind == 0 && clean;
                        let last_success = if caught_up {
                            if had_backlog || announced_catch_up {
                                tracing::info!("sync: up to date");
                                had_backlog = false;
                                announced_catch_up = false;
                            }
                            Some(chrono::Utc::now().to_rfc3339())
                        } else {
                            DRAIN_PROGRESS.get().last_success
                        };
                        DRAIN_PROGRESS.set(DrainProgress {
                            pending_entries: p.entries,
                            pending_bytes: p.bytes,
                            acked_this_session: acked_session,
                            syncing: p.entries > 0,
                            last_success,
                            // Catching-up is a PULL-side state; a pending PUSH backlog
                            // (`syncing`) takes visual precedence, so only flag it when the
                            // outbox is empty but the pull is still behind (or, after a wake
                            // or reconnect, hasn't yet reached the tip).
                            catching_up: tip.catching_up(p.entries, pull_behind),
                            pull_behind,
                            // Item 1: the durable crypto-quarantine total drives the persistent
                            // "N unreadable" warning, refreshed every cycle from the table.
                            crypto_quarantined: outbox::crypto_quarantine_pending(conn)
                                .unwrap_or(0),
                            too_big_to_sync: too_big_to_sync(conn),
                        });
                    }
                    Err(e) => tracing::warn!("sync: backlog read failed: {e}"),
                }

                // Boot stagger: one full cycle is done, so the boot burst (catch-up merge +
                // capture + self-heal) has had the write lock to itself. Releases the audio
                // lane's backfill walk. Idempotent — only the first call latches.
                note_first_drain_cycle_done();

                // Idle wait: wake EARLY on an SSE wakeup or a debounced local-write kick, else
                // fall through after DRAIN_INTERVAL (the fallback floor — the poll never stops).
                // A wake stored during the cycle above returns this immediately (coalesced to
                // one follow-up). `stop` is re-checked at the loop head; `DrainHandle::stop`
                // also notifies to break this wait promptly.
                DRAIN_IDLE_SINCE_MS.store(wall_ms(), Ordering::Release);
                rt.block_on(async {
                    tokio::select! {
                        () = drain_wake().notified() => {}
                        () = tokio::time::sleep(DRAIN_INTERVAL) => {}
                    }
                });
                tip.after_wait(DRAIN_IDLE_SINCE_MS.swap(0, Ordering::AcqRel), wall_ms());
            }
            DRAIN_IDLE_SINCE_MS.store(0, Ordering::Release);
            // The drain is gone (stopped, or terminal auth expiry). Release the boot-stagger
            // latch so the audio lane never waits out its budget for a cycle that will never
            // come.
            note_first_drain_cycle_done();
            tracing::info!("sync drain stopped");
        })
        .map_err(|e| e.to_string())?;

    Ok(DrainHandle {
        shutdown,
        join: Some(join),
        audio_shutdown,
        audio_join,
        sse_shutdown,
        sse_join,
        kick_shutdown,
        kick_join,
    })
}

/// The relay tip to measure "behind" against after a cycle (R12). A clean pull drained to the
/// tip, so it is exact, and lower than before when the relay was restored from a backup. Any
/// other cycle can only raise it: one that learned nothing keeps the previous tip.
fn relay_tip_after(previous: Option<i64>, report: &outbox::DrainReport) -> Option<i64> {
    if report.pull_error.is_none() {
        return report.server_max;
    }
    previous.max(report.server_max)
}

// ----- Audio upload lane (S2 — independent background uploader) -----

/// The folders this device records into. Read from the library rather than from
/// `TrustedAudioDirs`, which the lane can start before.
fn recording_dirs(app_audio: Option<&Path>, conn: &rusqlite::Connection) -> Vec<PathBuf> {
    let mut dirs = crate::db::recorded_into(conn);
    dirs.extend(app_audio.map(Path::to_path_buf));
    dirs
}

/// The app's own audio folder.
fn app_audio_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|dir| dir.join("audio"))
}

/// What is at `path`: a recording of `owner_id` this device uploads, nothing, or a file it
/// doesn't, because it isn't in a folder this device records into.
fn find_recording(dirs: &[PathBuf], path: &str, owner_id: &str) -> yapstack_sync::audio::Found {
    use crate::own_audio::{is_named_after, locate, Place};
    let path = Path::new(path);
    match locate(dirs, path) {
        Place::Own(_) if is_named_after(path, owner_id) => yapstack_sync::audio::Found::Own,
        Place::Missing => yapstack_sync::audio::Found::Missing,
        Place::Own(_) | Place::Elsewhere => {
            tracing::debug!("not uploading {}", path.display());
            yapstack_sync::audio::Found::NotOwn
        }
    }
}

fn is_own_recording(dirs: &[PathBuf], path: &str, owner_id: &str) -> bool {
    find_recording(dirs, path, owner_id) == yapstack_sync::audio::Found::Own
}

/// Queue every recording of this device's that isn't uploaded yet.
fn queue_own_recordings(
    conn: &rusqlite::Connection,
    dirs: &[PathBuf],
) -> Result<yapstack_sync::audio::BackfillReport, yapstack_sync::SyncError> {
    yapstack_sync::audio::backfill_walk(conn, |path: &str, owner: &str| {
        find_recording(dirs, path, owner)
    })
}

/// How the uploader opens a queued recording.
fn open_for_upload(dirs: &[PathBuf]) -> impl Fn(&str, &str) -> std::io::Result<std::fs::File> + '_ {
    |path, owner| crate::own_audio::open(dirs, Path::new(path), owner)
}

/// Upload the next queued recording, opening it only from `dirs`. Publishes the lane into
/// `lane` first, so an upload in flight (a long one most of all) already counts as
/// outstanding while it runs, not only once it is done.
fn upload_next_recording<T: SyncTransport + ?Sized>(
    rt: &tokio::runtime::Runtime,
    conn: &rusqlite::Connection,
    transport: &T,
    ctx: &yapstack_sync::audio::AudioSealContext,
    temp_dir: &Path,
    dirs: &[PathBuf],
    lane: &PubCell<AudioLaneSnapshot>,
) -> Result<yapstack_sync::audio::DrainStep, yapstack_sync::SyncError> {
    publish_audio_lane_to(conn, lane);
    let open = open_for_upload(dirs);
    rt.block_on(yapstack_sync::audio::drain_one(
        conn, transport, ctx, temp_dir, &open,
    ))
}

/// The parts of `session_id` this device recorded. A session resumed on two devices has parts
/// of both.
fn own_session_parts(
    conn: &rusqlite::Connection,
    dirs: &[PathBuf],
    session_id: &str,
) -> Result<Vec<(String, String)>, String> {
    let mut stmt = conn
        .prepare("SELECT id, file_path FROM session_audio_parts WHERE session_id = ?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([session_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    Ok(rows
        .filter_map(Result::ok)
        .filter(|(_, path)| is_own_recording(dirs, path, session_id))
        .collect())
}

/// The recording of dictation `dictation_id`, if this device made it.
fn own_dictation_recording(
    conn: &rusqlite::Connection,
    dirs: &[PathBuf],
    dictation_id: &str,
) -> Option<String> {
    conn.query_row(
        "SELECT wav_file_path FROM dictation_history WHERE id = ?1 AND wav_file_path IS NOT NULL",
        [dictation_id],
        |r| r.get::<_, String>(0),
    )
    .ok()
    .filter(|wav| is_own_recording(dirs, wav, dictation_id))
}

/// Where a downloaded part is kept. The part id is checked first, since it's part of the
/// file name.
fn fetch_cache_path(db_path: &Path, part_id: &str, ext: &str) -> Result<PathBuf, String> {
    uuid16(part_id)?;
    Ok(fetch_cache_dir(db_path).join(format!("{part_id}.{ext}")))
}

/// Publish the current audio-lane counts to the status cell (read by `build_status_dto`).
/// Reads are cheap sqlite `count(*)`s on the local, non-CRR queue table.
fn publish_audio_lane(conn: &rusqlite::Connection) {
    publish_audio_lane_to(conn, &AUDIO_LANE);
}

/// [`publish_audio_lane`] into `lane`.
fn publish_audio_lane_to(conn: &rusqlite::Connection, lane: &PubCell<AudioLaneSnapshot>) {
    use yapstack_sync::audio;
    let counts = match audio::lane_status(conn) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("audio uploader: lane_status: {e}");
            return;
        }
    };
    // The low-priority backfill lane's still-outstanding share (for the "backfilling library"
    // copy). A direct query keeps the engine's `AudioLaneStatus` untouched. `recheck` rows
    // (every upload checked again after a relay restore) count here too: `lane_status` counts
    // them as outstanding, and they are the library, not new recordings.
    let backfill_outstanding: u64 = conn
        .query_row(
            "SELECT count(*) FROM _yapstack_audio_upload_queue \
             WHERE (priority = ?1 AND state IN ('pending','sealing','uploading')) \
                OR state = 'recheck'",
            [audio::PRIORITY_BACKFILL],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n.max(0) as u64)
        .unwrap_or(0);
    let backfill_complete = audio::backfill_walk_completed(conn).unwrap_or(false);
    lane.set(AudioLaneSnapshot {
        outstanding: counts.outstanding(),
        backfill_outstanding,
        failed: counts.failed,
        uploaded_total: counts.done,
        backfill_complete,
    });
}

/// Spawn the audio-upload lane on its own OS thread with a current-thread runtime (the
/// `rusqlite::Connection` and the `!Send` `drain_one` future never leave it — same pattern
/// as the changeset drain). At start it sweeps orphaned seal temps (A3), re-arms crashed +
/// failed entries (D9 app-start retry), and runs the idempotent backfill walk (D9), then
/// drains ONE blob at a time, NORMAL before LOW (the engine's ordering), publishing lane
/// counts to the status cell. It NEVER refreshes the token itself — it reloads the bearer
/// the changeset drain persisted when it is near expiry (two independent refreshers would
/// race reuse-detection, T009).
#[allow(clippy::too_many_arguments)]
fn spawn_audio_uploader(
    app_audio: Option<PathBuf>,
    sync_db: PathBuf,
    server_url: String,
    bearer: String,
    vault_key: [u8; 32],
    epoch: u32,
    tenant_id: Uuid,
) -> Result<(Arc<AtomicBool>, std::thread::JoinHandle<()>), String> {
    use yapstack_sync::audio::{self, AudioSealContext, DrainStep};
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = shutdown.clone();
    let join = std::thread::Builder::new()
        .name("yapstack-audio-uploader".into())
        .spawn(move || {
            let Some(rt) = current_thread_rt("audio uploader") else {
                return;
            };
            // Own connection to the same CRR live DB (extension loaded on THIS connection).
            let db = match CrsqlDb::open(&sync_db) {
                Ok(db) => db,
                Err(e) => {
                    tracing::error!("audio uploader: cannot open CRR db: {e}");
                    return;
                }
            };
            let conn = db.conn();
            if let Err(e) = audio::ensure_queue_table(conn) {
                tracing::error!("audio uploader: queue table: {e}");
                return;
            }
            // Seal temps live beside the live DB (THIS device's dir, D2) — never the source
            // file's dir, never the source device's path.
            let temp_dir = sync_db.with_file_name("audio-upload-tmp");
            // A3: reclaim seal temps a crash left mid-seal (only files with OUR prefix).
            match audio::sweep_orphan_temps(&temp_dir) {
                Ok(n) if n > 0 => {
                    tracing::info!("audio uploader: swept {n} orphaned seal temp(s)")
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("audio uploader: temp sweep: {e}"),
            }
            // App-start recovery (D9): re-arm crashed in-flight + retry failed entries.
            if let Err(e) = audio::reset_in_flight(conn) {
                tracing::warn!("audio uploader: reset_in_flight: {e}");
            }
            if let Err(e) = audio::retry_failed(conn) {
                tracing::warn!("audio uploader: retry_failed: {e}");
            }
            // Boot stagger: let the changeset drain finish ONE cycle before walking the
            // library. The walk is idempotent, re-runnable, and nothing waits on it, so it is
            // the lane that yields — this keeps it out of the boot burst that made two
            // writers time out on the owner's log. Fail-open: after the budget (or if the
            // drain stops/never cycles) the walk runs regardless, protected by its own
            // per-part busy-retry.
            if !stop.load(Ordering::SeqCst) {
                let opened = wait_for_first_drain_cycle(&stop, BACKFILL_STAGGER_BUDGET);
                if !opened && !stop.load(Ordering::SeqCst) {
                    tracing::debug!(
                        "audio backfill: starting without a completed drain cycle (waited {}s)",
                        BACKFILL_STAGGER_BUDGET.as_secs()
                    );
                }
            }
            // Backfill walk (owner: idempotent, on EVERY device that ever recorded — the
            // server-completeness invariant). Enqueues every local part whose file exists on
            // THIS device at LOW priority, behind new recordings. Per-part failures are
            // STEPPED OVER (`skipped`) and leave the pass unmarked, so the next start retries
            // exactly those — one locked row can no longer abandon the whole walk.
            if !stop.load(Ordering::SeqCst) {
                match queue_own_recordings(conn, &recording_dirs(app_audio.as_deref(), conn)) {
                    Ok(r) => {
                        if r.enqueued > 0 || r.missing_file > 0 || r.skipped > 0 || r.not_own > 0 {
                            tracing::info!(
                                "audio backfill: examined {} part(s), enqueued {}, {} missing here, {} outside the recording folders, {} deferred to next start",
                                r.examined,
                                r.enqueued,
                                r.missing_file,
                                r.not_own,
                                r.skipped
                            );
                        }
                    }
                    Err(e) => tracing::warn!("audio backfill walk failed: {e}"),
                }
            }
            let ctx = AudioSealContext {
                vault_key,
                tenant_id: *tenant_id.as_bytes(),
                epoch,
            };
            let transport = HttpTransport::new(server_url, bearer.clone());
            let mut current_bearer = bearer;
            publish_audio_lane(conn);

            while !stop.load(Ordering::SeqCst) {
                // Drain to Idle, ONE blob at a time (so a 599 MB upload never starves the UI
                // poll or the changeset lane). Between blobs, reload the shared bearer only
                // when it is near expiry — never refresh (rotate) it here.
                loop {
                    if stop.load(Ordering::SeqCst) || REMOVED.get() {
                        break;
                    }
                    if access_token_stale(&current_bearer, 60) {
                        if let Ok(Some(s)) = load_session() {
                            if s.bearer != current_bearer {
                                current_bearer = s.bearer.clone();
                                transport.set_bearer(&current_bearer);
                            }
                        }
                    }
                    let dirs = recording_dirs(app_audio.as_deref(), conn);
                    match upload_next_recording(
                        &rt,
                        conn,
                        &transport,
                        &ctx,
                        &temp_dir,
                        &dirs,
                        &AUDIO_LANE,
                    ) {
                        Ok(DrainStep::Idle) => break,
                        Ok(
                            DrainStep::Uploaded { .. }
                            | DrainStep::DroppedDeleted { .. }
                            | DrainStep::Rechecked { .. },
                        ) => {
                            publish_audio_lane(conn);
                        }
                        Ok(DrainStep::Failed { part_id, error }) => {
                            tracing::warn!("audio upload failed for part {part_id}: {error}");
                            publish_audio_lane(conn);
                        }
                        Err(e) => {
                            // A sqlite/bookkeeping fault — back off and retry next cycle; never
                            // crash the lane.
                            tracing::warn!("audio uploader cycle error: {e}");
                            break;
                        }
                    }
                }
                publish_audio_lane(conn);
                // Idle wait in <=250 ms slices, re-checking `stop`, so a sign-out's
                // `DrainHandle::stop()` join never waits out a full interval on this lane
                // (same discipline as the SSE lane's reconnect backoff).
                let mut waited = Duration::ZERO;
                while waited < AUDIO_DRAIN_INTERVAL && !stop.load(Ordering::SeqCst) {
                    let slice = (AUDIO_DRAIN_INTERVAL - waited).min(Duration::from_millis(250));
                    std::thread::sleep(slice);
                    waited += slice;
                }
            }
            tracing::info!("audio uploader stopped");
        })
        .map_err(|e| e.to_string())?;
    Ok((shutdown, join))
}

// ----- Auth-ceremony crypto + roster helpers (CRYPTO_SPEC §3/§4/§6/§7) -----
//
// All key derivation runs CLIENT-SIDE with the pinned `yapstack-crypto` primitives.
// The client transmits ONLY `auth_key` / `recovery_auth_key` (HKDF-derived, second-
// hashed server-side) and opaque committing-envelope blobs + the signed roster. The
// password, `master_key`, `vault_key`, `recovery_key`, and the recovery code itself
// NEVER leave this process (CRYPTO_SPEC §3.1/§3.2).

/// Split the 160-bit recovery code into the recovery WRAP key and the recovery AUTH
/// key by HKDF-Expand over the `yapstack.recovery.v1` PRK (§6.2). Block 1 (`[0..32]`)
/// is byte-identical to `kdf::recovery_key` (the vault-wrap key); block 2 (`[32..64]`)
/// is the domain-separated `recovery_auth_key` sent to `/auth/recover`, mirroring the
/// password path's auth/master split (§2.3) so the code's wrap key is never exposed as
/// an auth token. Delegates to the shared `kdf::recovery_split` primitive so this ceremony
/// and the §13.7 KAT vectors can never drift (no local crypto).
fn recovery_key_and_auth(recovery_bytes: &[u8; 20]) -> ([u8; 32], [u8; 32]) {
    yapstack_crypto::kdf::recovery_split(recovery_bytes)
}

/// Committing-envelope wrap of the vault key under `k_root` (master or recovery key),
/// AAD = `LP(version, domain)` (§4.2, C1 version-first).
fn wrap_vault_key(
    k_root: &[u8; 32],
    vault_key: &[u8; 32],
    domain: &[u8],
) -> Result<Vec<u8>, String> {
    let mut nonce = [0u8; 24];
    OsRng.fill_bytes(&mut nonce);
    let aad = yapstack_crypto::aead::lp(&[&[yapstack_crypto::VERSION], domain]);
    yapstack_crypto::aead::seal_committing(k_root, &nonce, vault_key, &aad)
        .map_err(|e| e.to_string())
}

/// Unwrap a committing-envelope vault key blob (§4.2). Decrypt failure = quarantine
/// (§11.3), surfaced verbatim; the caller never proceeds with a forged key.
fn unwrap_vault_key(k_root: &[u8; 32], blob: &[u8], domain: &[u8]) -> Result<[u8; 32], String> {
    let aad = yapstack_crypto::aead::lp(&[&[yapstack_crypto::VERSION], domain]);
    let pt =
        yapstack_crypto::aead::open_committing(k_root, blob, &aad).map_err(|e| e.to_string())?;
    pt.try_into()
        .map_err(|_| "unwrapped vault key has wrong length".to_string())
}

/// The CRYPTO_SPEC §7.5.5 fingerprint: `SHA-256(bytes)[..10]` → RFC4648 base32 (upper, no
/// pad) → 16 chars, returned ungrouped (the UI groups it 4×4). Applied to a device's
/// `ed25519_pub` (device fingerprint) and to a roster's canonical bytes (roster
/// fingerprint / "security code", shown next to `vault_key_epoch`).
fn sha256_fingerprint(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(bytes);
    data_encoding::BASE32_NOPAD.encode(&hash[..10])
}

/// A friendly device label (best-effort; not security-relevant).
/// The roster label for this device: the computer name the user knows it by ("Sam's
/// MacBook Pro", "DESKTOP-4F2K"), falling back to the hostname. `HOSTNAME` is a shell
/// variable that GUI launches rarely export, which left every device labelled
/// "macos device" and the roster rows indistinguishable.
fn device_label() -> String {
    let nonblank = |s: String| (!s.trim().is_empty()).then_some(s);
    whoami::fallible::devicename()
        .ok()
        .and_then(nonblank)
        .or_else(|| whoami::fallible::hostname().ok().and_then(nonblank))
        .unwrap_or_else(|| format!("{} device", std::env::consts::OS))
}

// ----- Signed device roster (§7.3). The types and canonical encoder are shared with the
// relay in `yapstack_crypto::roster`.

/// The public half of the vault-derived Ed25519 roster signing key (§7.2). This is the
/// key a bootstrapping device derives from the vault key it just unwrapped and verifies
/// the served roster against (§7.5 step 2) — the relay holds no such key and cannot forge.
fn roster_verifying_pub(vault_key: &[u8; 32]) -> [u8; 32] {
    yapstack_crypto::sign::roster_signing_key(vault_key)
        .verifying_key()
        .to_bytes()
}

/// What [`verify_roster_signed`] says about a list that this vault key didn't sign.
const LIST_NOT_SIGNED_BY_KEY: &str =
    "roster signature verification FAILED — refusing hostile/forged roster";

/// The verification core (§7.5 step 2), returning the FULLY
/// PARSED verified roster and its fingerprint. The approval path needs the whole verified
/// membership so it can carry it forward (never re-deriving membership from the untrusted
/// `GET /devices` index). Derive the roster public key from the locally unwrapped vault key and
/// check the Ed25519 signature over the canonical bytes. The §7.4 comparison with the saved
/// list is `saved_list::save_list` and `saved_list::store_signed_in`.
fn verify_roster_signed(
    device_list: Option<&serde_json::Value>,
    signature_b64: Option<&str>,
    vault_key: &[u8; 32],
) -> Result<(SignedRoster, String), String> {
    let (Some(value), Some(sig_b64)) = (device_list, signature_b64) else {
        return Err("relay served no signed roster for this account".into());
    };
    let roster: SignedRoster =
        serde_json::from_value(value.clone()).map_err(|e| format!("malformed roster JSON: {e}"))?;
    let canonical = roster::canonical_bytes(&roster)?;
    let sig_bytes = B64
        .decode(sig_b64.as_bytes())
        .map_err(|_| "roster signature: invalid base64".to_string())?;
    let sig: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "roster signature: expected 64 bytes".to_string())?;
    let pubk = roster_verifying_pub(vault_key);
    // §7.5 step 2: the vault-derived roster key must have authored this roster.
    yapstack_crypto::sign::verify_roster(&pubk, &canonical, &sig)
        .map_err(|_| LIST_NOT_SIGNED_BY_KEY.to_string())?;
    // Whether it is older than or different from the saved one is checked where it is saved
    // (`saved_list`), against what is saved at that moment.
    let fp = sha256_fingerprint(&canonical);
    Ok((roster, fp))
}

/// The signed list must be for the account the relay signed this device in to. The saved list
/// is looked up by that account, so a relay must not be able to name another one.
/// The first list of an account is signed before the relay assigns the tenant, so it names
/// the nil tenant (signup, below). Returns whether the list is that one.
fn check_roster_names_account(roster: &SignedRoster, tenant_id: Uuid) -> Result<bool, String> {
    let first = roster.counter == 0 && roster.tenant_id.is_nil();
    if roster.tenant_id != tenant_id && !first {
        return Err(
            "The device list on your Relay belongs to another account. Nothing was saved."
                .to_string(),
        );
    }
    Ok(first)
}

/// Tamper check on a fetched roster (§5.4): the relay's plaintext `counter` column must
/// match the signature-bound counter inside the verified canonical roster. A mismatch means
/// the advisory column diverged from the signed content (only possible via tampering or a
/// relay bug) — refuse to sign on it and surface.
fn check_relay_counter_matches_signed(plaintext: i64, verified: u64) -> Result<(), String> {
    if plaintext as u64 != verified {
        return Err(
            "relay's plaintext roster counter disagrees with the signed \
             roster — refusing to sign (possible tamper)"
                .to_string(),
        );
    }
    Ok(())
}

/// Canonicalise and sign a roster with the vault-derived key (CRYPTO_SPEC §7.2), returning
/// the JSON `device_list`, the base64 signature and the roster fingerprint (§7.5.5) that
/// every upload path (signup, approval, removal, recovery re-bootstrap) sends and persists.
fn sign_roster_for_upload(
    roster: &SignedRoster,
    vault_key: &[u8; 32],
) -> Result<(serde_json::Value, String, String), String> {
    let canonical = roster::canonical_bytes(roster)?;
    let signature = yapstack_crypto::sign::sign_roster(vault_key, &canonical);
    let roster_fp = sha256_fingerprint(&canonical);
    let device_list_value =
        serde_json::to_value(roster).map_err(|e| format!("roster encode: {e}"))?;
    Ok((device_list_value, B64.encode(signature), roster_fp))
}

/// Plain names for the rows too big to push. Shown to the user, never logged.
fn too_big_to_sync(conn: &Connection) -> Vec<String> {
    let held = yapstack_sync::held::held_rows(conn).unwrap_or_else(|e| {
        tracing::warn!("sync: couldn't read what is too big to sync: {e}");
        Vec::new()
    });
    held.iter()
        .map(|(table, id)| {
            let (sql, prefix, unnamed) = match table.as_str() {
                "sessions" => ("SELECT title FROM sessions WHERE id=?1", "", "A note"),
                "notes" => (
                    "SELECT s.title FROM notes x JOIN sessions s ON s.id=x.session_id WHERE x.id=?1",
                    "",
                    "A note",
                ),
                "note_versions" => (
                    "SELECT s.title FROM note_versions x JOIN notes n ON n.id=x.note_id \
                     JOIN sessions s ON s.id=n.session_id WHERE x.id=?1",
                    "An earlier version of ",
                    "An earlier version of a note",
                ),
                "segments" => (
                    "SELECT s.title FROM segments x JOIN sessions s ON s.id=x.session_id WHERE x.id=?1",
                    "The transcript of ",
                    "A transcript",
                ),
                "chat_messages" => (
                    "SELECT s.title FROM chat_messages x JOIN sessions s ON s.id=x.session_id \
                     WHERE x.id=?1",
                    "A chat message in ",
                    "A chat message",
                ),
                "dictation_history" => return "A dictation".to_string(),
                _ => return "Something in your library".to_string(),
            };
            let title = conn
                .query_row(sql, [id], |r| r.get::<_, String>(0))
                .unwrap_or_default();
            // The title can be the part that is too big.
            match title.trim().chars().take(60).collect::<String>() {
                t if t.is_empty() => unnamed.to_string(),
                t => format!("{prefix}“{t}”"),
            }
        })
        .collect()
}

/// Drain health for a cycle with no relay error, given the stashed rows that failed to apply
/// (or are held behind one) in this cycle's replay.
fn replay_health(replay_failed: usize) -> DrainHealth {
    if replay_failed == 0 {
        return DrainHealth::Ok;
    }
    DrainHealth::Failing(format!(
        "{replay_failed} change(s) from another device couldn't be applied and are held on this \
         device. Other changes keep syncing. This can mean the data is damaged."
    ))
}

/// When deterministic maintenance runs, across drain cycles.
#[derive(Debug, Default)]
struct MaintenanceSchedule {
    /// A merge or replay happened that a clean cycle hasn't maintained yet.
    pending: bool,
    /// Set when the last run skipped passes for tables that weren't CRRs: the CRR'd sync
    /// tables it saw. A change to that set reruns maintenance even on an idle cycle.
    skipped_at: Option<Vec<&'static str>>,
}

impl MaintenanceSchedule {
    /// The schedule a drain starts with: one pass armed. The schedule is in memory, so a skip
    /// recorded before a restart is gone; arming once covers a table that appeared meanwhile.
    /// It still waits for a clean cycle with no failing replay rows, like any other pass.
    fn at_startup() -> Self {
        Self {
            pending: true,
            skipped_at: None,
        }
    }

    /// Whether maintenance runs after this cycle. Held while the pull failed or stashed rows
    /// failed to replay: a column's newer value may be stuck behind an older one that already
    /// landed, and a dedup on the stale value could tombstone the real winner. `crr_now` is
    /// called only when the last run skipped something.
    fn due(
        &mut self,
        report: &outbox::DrainReport,
        crr_now: impl FnOnce() -> Option<Vec<&'static str>>,
    ) -> bool {
        let readiness_changed = self
            .skipped_at
            .as_ref()
            .is_some_and(|prev| crr_now().is_some_and(|now| &now != prev));
        maintenance_ready(
            report.applied + report.replayed > 0 || readiness_changed,
            report.pull_error.is_none() && report.replay_failed == 0,
            &mut self.pending,
        )
    }

    /// Record a run: `skipped` passes were skipped for tables that weren't CRRs, against the
    /// CRR set `crr_now`.
    fn ran(&mut self, skipped: usize, crr_now: Option<Vec<&'static str>>) {
        self.skipped_at = if skipped > 0 { crr_now } else { None };
    }
}

/// Whether deterministic maintenance (`cascade_gc` / `enforce_uniqueness`) may run this drain
/// cycle. It runs ONLY on a clean, fully-drained pull (`pull_error_none`): the proven-guards make
/// it safe against synthetic-default partial rows, but a proven-but-STALE editable LWW winner read
/// on a partial (mid-backlog-failed) pull could pick the wrong winner and permanently tombstone a
/// genuine row. `pending` carries a merge that happened on a non-clean cycle forward, so the next
/// clean cycle still maintains even if it merged nothing itself.
fn maintenance_ready(merged: bool, pull_error_none: bool, pending: &mut bool) -> bool {
    if merged {
        *pending = true;
    }
    if pull_error_none && *pending {
        *pending = false;
        return true;
    }
    false
}

/// Build the NEW roster membership for an approval (§7.5 step 3), from the VERIFIED
/// previous roster carried forward + the single fingerprint-verified target device.
///
/// The relay's `GET /devices` index is used ONLY to discover the pending target's public
/// material; it is NEVER the membership source (a compromised relay can flip any row's
/// advisory `status` to `active`, so folding on that value would sign a membership the
/// vault-key holder never intended). Existing members are copied verbatim from the last
/// VERIFIED roster (no v1 eviction: every prior member carries forward), so their keys
/// come solely from the signed roster and the relay's `/devices` view of them is never
/// consulted.
fn build_roster_membership(
    verified_prev: &[RosterDeviceEntry],
    get_devices: &[DeviceInfo],
    target: &DeviceInfo,
) -> Result<Vec<RosterDeviceEntry>, String> {
    let mut entries: Vec<RosterDeviceEntry> = Vec::with_capacity(verified_prev.len() + 1);
    for prev in verified_prev {
        // Tamper check (§0 hostile-relay threat model): if the relay reports this member with a
        // different key than the one the last verified roster bound, refuse to sign and surface.
        if let Some(relay) = get_devices.iter().find(|d| d.client_id == prev.client_id) {
            if relay.ed25519_pub != prev.ed25519_pub {
                return Err(format!(
                    "relay reports a different ed25519_pub for existing member {} than the \
                     last signed roster — refusing to sign (possible tamper)",
                    prev.client_id
                ));
            }
        }
        entries.push(prev.clone());
    }
    // Add the fingerprint-verified target (unless it is already a carried-forward member).
    if !entries.iter().any(|e| e.client_id == target.client_id) {
        entries.push(RosterDeviceEntry {
            client_id: target.client_id,
            ed25519_pub: target.ed25519_pub.clone(),
            label: target.label.clone(),
            added_at: target.added_at.clone(),
        });
    }
    Ok(entries)
}

// ----- Two-round login state + HTTP helpers -----

#[derive(Clone)]
struct PendingLogin {
    server_url: String,
    email: String,
    salt_enc: Vec<u8>,
    /// A10 proof-of-possession nonce from `login/begin` — 32 bytes, valid 5 minutes.
    nonce: Vec<u8>,
    /// When the nonce was issued (local clock), so a stale one is refreshed transparently.
    issued_at: Instant,
}

/// Decode the relay's A10 login nonce, failing closed when it is absent or malformed.
fn decode_login_nonce(nonce_b64: Option<&str>) -> Result<Vec<u8>, String> {
    let Some(n) = nonce_b64 else {
        return Err(
            "This relay didn't issue a sign-in challenge. It is older than this app — \
             update the relay (deploy/), then try again."
                .to_string(),
        );
    };
    let bytes = B64
        .decode(n.as_bytes())
        .map_err(|_| "relay nonce: invalid base64".to_string())?;
    if bytes.len() != 32 {
        return Err("relay nonce: expected 32 bytes".to_string());
    }
    Ok(bytes)
}

/// Nonces are valid for 5 minutes relay-side; refresh ours before it gets close.
const LOGIN_NONCE_MAX_AGE: Duration = Duration::from_secs(4 * 60);

/// A10 proof of possession: `(nonce_b64, proof_b64)` for a login/recover request.
fn login_pop(
    nonce: &[u8],
    dev_seed: &[u8; 32],
    client_id: Uuid,
    dev_pub: &[u8; 32],
    email: &str,
) -> (Option<String>, Option<String>) {
    let msg = yapstack_crypto::sign::login_pop_message(
        nonce,
        client_id.as_bytes(),
        dev_pub,
        &email.to_lowercase(),
    );
    let sig = yapstack_crypto::sign::sign_login_pop(dev_seed, &msg);
    (Some(B64.encode(nonce)), Some(B64.encode(sig)))
}

/// Re-run `login/begin` for a pending login to obtain a fresh nonce. The served salt MUST
/// equal the one the pending login stretched under (C3 hard-stop otherwise — a changed salt
/// mid-login is a substitution, not a refresh).
async fn refresh_login_nonce(pending: &PendingLogin) -> Result<Vec<u8>, String> {
    let url = format!("{}/auth/login/begin", pending.server_url);
    let resp: LoginBeginResponse =
        send_json(reqwest::Client::new().post(&url).json(&LoginBeginRequest {
            email: pending.email.clone(),
        }))
        .await?;
    let served_salt = B64
        .decode(resp.salt_enc.as_bytes())
        .map_err(|_| "relay salt_enc: invalid base64".to_string())?;
    if served_salt != pending.salt_enc {
        return Err(
            "Your Relay returned a different encryption salt mid sign-in — stopping for \
             your safety."
                .to_string(),
        );
    }
    decode_login_nonce(resp.nonce.as_deref())
}

fn pending_login_cell() -> &'static Mutex<Option<PendingLogin>> {
    static CELL: OnceLock<Mutex<Option<PendingLogin>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(None))
}

/// Canonicalize a relay base URL: lowercase the case-insensitive scheme + authority (RFC 3986)
/// and strip any trailing slash, leaving the case-sensitive path verbatim. This is the SINGLE
/// URL-normalization site — reused for request routing AND (via `anchor_account_name`) for the
/// per-account keychain anchor key, so https://SYNC.example.com and https://sync.example.com
/// resolve to ONE identity instead of silently splitting into two TOFU baselines.
fn base_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    match trimmed.find("://") {
        Some(sep) => {
            let scheme = &trimmed[..sep];
            let rest = &trimmed[sep + 3..];
            let (authority, path) = match rest.find('/') {
                Some(p) => (&rest[..p], &rest[p..]),
                None => (rest, ""),
            };
            format!(
                "{}://{}{}",
                scheme.to_ascii_lowercase(),
                authority.to_ascii_lowercase(),
                path
            )
        }
        None => trimmed.to_ascii_lowercase(),
    }
}

/// Send a request and decode JSON, surfacing a relay error body VERBATIM on non-2xx
/// (never auto-routed or masked — the user fixes a broken connection, per privacy posture).
async fn send_json<Resp: serde::de::DeserializeOwned>(
    rb: reqwest::RequestBuilder,
) -> Result<Resp, String> {
    let resp = rb.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("relay error {}: {}", status.as_u16(), body.trim()));
    }
    resp.json::<Resp>().await.map_err(|e| e.to_string())
}

/// A relay ties this install to one account. Say so, instead of the refusal it sends for a
/// second one. Creating an account can also get a bare 500 for that, which only means it when
/// this install has had an account before.
fn explain_second_account(error: String, creating: bool, had_account: bool) -> String {
    if error.contains("already enrolled under a different account") {
        "This device already has another account on this Relay. Sign in to that one, or use \
         another Relay."
            .to_string()
    } else if creating && had_account && error.starts_with("relay error 500") {
        "Your Relay couldn't create the account. If this device already has one there, sign in \
         to that one or use another Relay."
            .to_string()
    } else {
        error
    }
}

/// `GET /devices` with the session bearer (§7.5 step 3).
async fn http_get_devices(session: &Session) -> Result<DevicesResponse, String> {
    let url = format!("{}/devices", base_url(&session.server_url));
    // Limited: Turn off sync and the status poll wait on this.
    send_json(relay_client().get(&url).bearer_auth(&session.bearer)).await
}

/// The relay won't renew the sign-in. The status shows it as the `auth_expired` phase.
const SIGN_IN_EXPIRED: &str = "Your sign-in expired. Sign in again.";

/// [`http_get_devices`], renewing the sign-in if it expired. That happens every 15 minutes, so
/// only a refused renewal, or a refusal after it, is worth showing.
async fn devices_renewing(session: &Session) -> Result<DevicesResponse, String> {
    let mut session = session.clone();
    let mut renewed = None;
    loop {
        let devices = http_get_devices(&session).await;
        let refused = matches!(&devices, Err(e) if e.starts_with("relay error 401"));
        if renewed.is_some() || !refused {
            return devices;
        }
        (session.bearer, renewed) =
            token_instead_of(&session.bearer)
                .await
                .map_err(|e| match e {
                    RefreshFailure::Rejected(_) => SIGN_IN_EXPIRED.to_string(),
                    RefreshFailure::Network(e) | RefreshFailure::Transient(e) => e,
                })?;
        // Someone may have signed in elsewhere while this waited. That token is only for the
        // relay it came from.
        let stayed = |s: Session| same_account(&s, &session) && s.server_url == session.server_url;
        if !load_session()?.is_some_and(stayed) {
            return Err("the sign-in changed meanwhile".to_string());
        }
    }
}

/// `GET /devices/roster` with the session bearer (§7.5) — the authoritative signed roster
/// and its anti-rollback watermarks, used to re-anchor the counter before an approval.
async fn http_get_roster(session: &Session) -> Result<RosterFetchResponse, String> {
    let url = format!("{}/devices/roster", base_url(&session.server_url));
    send_json(
        reqwest::Client::new()
            .get(&url)
            .timeout(Duration::from_secs(30))
            .bearer_auth(&session.bearer),
    )
    .await
}

/// Outcome of a `PUT /devices/roster` attempt. `Conflict` is the §7.4 anti-rollback 409
/// (our counter was not newer than the stored one) — a re-anchor-and-retry signal, not a
/// hard error.
enum RosterPutOutcome {
    Ok(RosterUploadResponse),
    Conflict,
}

/// `PUT /devices/roster`, distinguishing the anti-rollback 409 from other failures so the
/// caller can re-anchor and retry ONCE. Non-2xx-non-409 bodies are surfaced verbatim
/// (never auto-routed or masked, per privacy posture).
async fn http_put_roster(
    session: &Session,
    req: &RosterUploadRequest,
) -> Result<RosterPutOutcome, String> {
    let url = format!("{}/devices/roster", base_url(&session.server_url));
    let resp = reqwest::Client::new()
        .put(&url)
        .bearer_auth(&session.bearer)
        .json(req)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    if status == reqwest::StatusCode::CONFLICT {
        // An approval that names a declined request is refused with its own code (§15.10).
        // Retrying can't change that.
        let body = resp.text().await.unwrap_or_default();
        if refused_as_declined(&body) {
            return Err(DECLINED_ON_ANOTHER_DEVICE.to_string());
        }
        return Ok(RosterPutOutcome::Conflict);
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("relay error {}: {}", status.as_u16(), body.trim()));
    }
    let parsed = resp
        .json::<RosterUploadResponse>()
        .await
        .map_err(|e| e.to_string())?;
    Ok(RosterPutOutcome::Ok(parsed))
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
/// Because the identity survives sign-out, a re-login on the SAME install presents the SAME
/// `client_id` and is recognised as the existing device — NOT re-enrolled as PENDING. A
/// genuinely NEW install has neither entry, so it mints a fresh id and DOES enrol as a
/// PENDING device (§7.5) — the approval flow for a new machine (e.g. a Windows join) is
/// unaffected.
fn load_or_create_device_identity() -> Result<([u8; 32], Uuid), String> {
    // 1. Authoritative identity entry.
    if let Some(id) = load_identity()? {
        if let Ok(seed) = id.seed() {
            return Ok((seed, id.client_id));
        }
        // Corrupt identity entry — fall through and re-mint below.
    }
    // 2. Migrate a pre-upgrade session-only identity into the identity entry.
    if let Some(s) = load_session()? {
        if !s.device_sk_b64.is_empty() {
            let id = DeviceIdentity {
                client_id: s.client_id,
                device_sk_b64: s.device_sk_b64,
            };
            if let Ok(seed) = id.seed() {
                store_identity(&id)?;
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
    store_identity(&id)?;
    Ok((seed, id.client_id))
}

/// Build the UI status DTO for a signed-in session, fetching the live device index
/// (`GET /devices`) so pending-device approvals surface (§7.5). A relay error is
/// surfaced in `last_error` (roster falls back to empty) rather than failing the call.
async fn build_status_dto(session: &Session) -> SyncStatusDto {
    // S2: the audio-upload lane's latest published counts (own one-way cell, like progress).
    let audio = AUDIO_LANE.get();
    let mut roster = Vec::new();
    let mut last_error = None;
    let mut declined = was_declined(session).unwrap_or(false);
    let mut fingerprints: std::collections::HashMap<Uuid, String> =
        std::collections::HashMap::new();
    match devices_renewing(session).await {
        Ok(devs) => {
            let offers_decline = devs.devices.iter().any(|d| d.status == "pending")
                && relay_offers_decline(&session.server_url).await;
            // O3: once every device a refused raise named has updated or left, ask again now
            // rather than at the end of the backoff.
            if roster_clears_capability_blockers(&CAPABILITY_NOTICE.get(), &devs.devices) {
                CAPABILITY_RESETS.request_raise_backoff_reset();
                drain_wake().notify_one();
            }
            // A list that names this device and doesn't say it was removed outweighs a
            // refusal remembered earlier.
            if !note_if_removed(&devs.devices, session.client_id)
                && devs
                    .devices
                    .iter()
                    .any(|d| d.client_id == session.client_id)
                && was_removed(session).unwrap_or(false)
            {
                let _ = clear_removed(&session.server_url, &session.email);
            }
            let numbers = pairing::paired_numbers(session);
            for d in devs.devices {
                // A REVOKED row (§15.D) is not a device tile: removed peers vanish from
                // the list; a removed SELF is surfaced as a distinct flag instead.
                if d.status == "revoked" {
                    if d.client_id == session.client_id && d.declined {
                        // N ignores a decline when its own key is on the signed list: then
                        // the relay's answer is wrong (§15.10). Removal is `note_if_removed`.
                        let own = session.device_fingerprint.as_deref().unwrap_or_default();
                        if !on_saved_list(session, own).unwrap_or(false) {
                            declined = true;
                        }
                    }
                    continue;
                }
                let pk = B64.decode(d.ed25519_pub.as_bytes()).unwrap_or_default();
                let fingerprint = sha256_fingerprint(&pk);
                fingerprints.insert(d.client_id, fingerprint.clone());
                let is_self = d.client_id == session.client_id;
                let pending = d.status == "pending";
                let can_decline = pending
                    && !is_self
                    && offers_decline
                    && d.request_id.is_some()
                    && !on_saved_list(session, &fingerprint).unwrap_or(true);
                let paired_number = numbers
                    .iter()
                    .find(|n| n.fingerprint == fingerprint)
                    .map(|n| n.number.clone());
                roster.push(DeviceRosterEntryDto {
                    request_id: d.request_id.map(|id| id.to_string()),
                    can_decline,
                    paired_number,
                    fingerprint,
                    is_self,
                    pending,
                    label: if d.label.is_empty() {
                        None
                    } else {
                        Some(d.label)
                    },
                    platform: if d.platform.is_empty() {
                        None
                    } else {
                        Some(d.platform)
                    },
                    last_seen: d.capability_seen_at,
                });
            }
        }
        Err(e) => last_error = Some(e),
    }
    // Fold in the drain's self-reported health (Bug A/B): an expired session becomes a
    // distinct `auth_expired` phase with an actionable message; a held-back oversized
    // entry surfaces as `last_error` without changing the connected phase.
    let connected_phase = if session.sync_enabled {
        "connected".to_string()
    } else {
        "connecting".to_string()
    };
    // T024: read the drain's push-progress snapshot and, when the drain is healthy and a
    // backlog remains, surface a distinct `syncing` phase (the owner had no way to tell a
    // push was in flight). auth_expired / failing keep their T023 treatment (they take
    // precedence over syncing — an expired session is not "syncing").
    let progress = progress_for_status(wall_ms());
    // Once the sign-in can't be renewed, the list can't be read, so a removal the relay gave
    // as the reason it refused the renewal counts too.
    let removed = REMOVED.get() || was_removed(session).unwrap_or(false);
    let (phase, last_error) = match DRAIN_HEALTH.get() {
        // Being removed explains everything else that fails.
        _ if removed => (connected_phase, None),
        _ if last_error.as_deref() == Some(SIGN_IN_EXPIRED) => {
            ("auth_expired".to_string(), last_error)
        }
        DrainHealth::AuthExpired => (
            "auth_expired".to_string(),
            Some("Your session expired. Sign in again to resume sync.".to_string()),
        ),
        // R3: a mid-session relay that became UNREACHABLE (typed transport `Network` error,
        // classified at the transport — no string parsing) surfaces as a distinct
        // `unreachable` phase. `deriveSyncDisplay` maps it to the amber "Can't reach relay"
        // state instead of the destructive red "Sync error". DTO vehicle: a new `phase` string
        // value only — `SyncStatusDto.phase` is already `string`, so NO DTO shape / types.ts
        // regen is needed.
        DrainHealth::Unreachable(msg) => ("unreachable".to_string(), Some(msg)),
        // A persistently failing relay (F2) surfaces its verbatim error as `last_error` on
        // the connected phase; `deriveSyncDisplay` renders any set `last_error` as the
        // distinct "Sync error — needs attention" state, no DTO/contract change needed.
        DrainHealth::Failing(msg) => (connected_phase, Some(msg)),
        // A PUSH backlog (outbox not yet drained) is the `syncing` phase, as before.
        DrainHealth::Ok if session.sync_enabled && progress.syncing => {
            ("syncing".to_string(), last_error)
        }
        // R12: the outbox is empty but the PULL is still behind the relay tip — a DISTINCT
        // `catching_up` phase (never the green "up to date"). Ranks below the connectivity /
        // auth states above and below `syncing`, giving the precedence
        // unreachable/failing/auth > syncing > catching-up > up-to-date.
        DrainHealth::Ok if session.sync_enabled && progress.catching_up => {
            ("catching_up".to_string(), last_error)
        }
        DrainHealth::Ok => (connected_phase, last_error),
    };
    SyncStatusDto {
        phase,
        server_url: session.server_url.clone(),
        email: Some(session.email.clone()),
        device_fingerprint: session.device_fingerprint.clone(),
        roster,
        vault_key_epoch: Some(session.epoch),
        roster_fingerprint: session.roster_fingerprint.clone(),
        sync_enabled: session.sync_enabled,
        last_error,
        pending_entries: progress.pending_entries,
        pending_bytes: progress.pending_bytes,
        acked_this_session: progress.acked_this_session,
        last_success: progress.last_success,
        pull_behind: progress.pull_behind,
        crypto_quarantined: progress.crypto_quarantined,
        too_big_to_sync: progress.too_big_to_sync,
        audio_upload_outstanding: audio.outstanding,
        audio_backfill_outstanding: audio.backfill_outstanding,
        audio_upload_failed: audio.failed,
        audio_uploaded_total: audio.uploaded_total,
        audio_backfill_complete: audio.backfill_complete,
        removed,
        declined,
        added_devices: added_devices(session).unwrap_or_default(),
        capability_notice: capability_notice_dto(CAPABILITY_NOTICE.get(), &fingerprints),
        version_advisory: VERSION_ADVISORY.get(),
        sync_table_setup_failures: crate::db_service::SyncTableSetupFailures::process().tables(),
        relay_capability: RELAY_CAPABILITY.get().map(RelayCapabilityDto::from),
    }
}

fn capability_notice_dto(
    notice: CapabilityNotice,
    fingerprints: &std::collections::HashMap<Uuid, String>,
) -> Option<SyncCapabilityNoticeDto> {
    let non_empty = |s: String| if s.is_empty() { None } else { Some(s) };
    match notice {
        CapabilityNotice::None => None,
        CapabilityNotice::UpdateRequired => Some(SyncCapabilityNoticeDto::UpdateRequired),
        CapabilityNotice::AnotherDeviceNeedsUpdate => {
            Some(SyncCapabilityNoticeDto::AnotherDeviceNeedsUpdate)
        }
        CapabilityNotice::RelayNeedsUpdate => Some(SyncCapabilityNoticeDto::RelayNeedsUpdate),
        CapabilityNotice::WaitingFor { blockers, .. } => {
            Some(SyncCapabilityNoticeDto::WaitingForDevices {
                blockers: blockers
                    .into_iter()
                    .map(|b| CapabilityBlockerDto {
                        fingerprint: fingerprints.get(&b.client_id).cloned(),
                        label: non_empty(b.label),
                        platform: non_empty(b.platform),
                        last_seen: b.capability_seen_at,
                    })
                    .collect(),
            })
        }
    }
}

// ----- Tauri commands (contract mirrors apps/desktop/src/lib/sync.ts) -----

/// Normalize a user-entered relay URL before probing: trim, prepend `https://` when
/// schemeless (never downgrade an explicit scheme — an http retry is the user's choice,
/// §1a), and strip trailing slashes so `{url}/sync/info` is well-formed.
fn normalize_relay_url(input: &str) -> String {
    let trimmed = input.trim();
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    with_scheme.trim_end_matches('/').to_string()
}

/// A parsed semver-ish version: the `major.minor.patch` core (missing minor/patch read as 0)
/// plus the dot-separated pre-release identifiers. Build metadata (`+…`) is dropped, as
/// semver precedence ignores it. `None` on a non-numeric core, so an unparseable value
/// yields NO advisory rather than a fake one.
fn parse_semver(v: &str) -> Option<((u64, u64, u64), Vec<String>)> {
    let v = v.trim();
    let v = v.split('+').next().unwrap_or(v);
    let (core, pre) = v.split_once('-').map_or((v, ""), |(c, p)| (c, p));
    let mut parts = core.split('.');
    let major = parts.next()?.trim().parse().ok()?;
    let minor = parts.next().unwrap_or("0").trim().parse().ok()?;
    let patch = parts.next().unwrap_or("0").trim().parse().ok()?;
    let pre = if pre.is_empty() {
        Vec::new()
    } else {
        pre.split('.').map(str::to_owned).collect()
    };
    Some(((major, minor, patch), pre))
}

/// Semver 2.0.0 §11 precedence of two pre-release identifier lists. An empty list (a
/// release) ranks above any pre-release of the same core.
fn cmp_prerelease(a: &[String], b: &[String]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    for (x, y) in a.iter().zip(b) {
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(n), Ok(m)) => n.cmp(&m),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

/// True when `app_version` is strictly older than the relay's published
/// `min_client_version` (→ "update this app"), by semver precedence. Unparseable inputs →
/// `false` (no advisory); we never manufacture an advisory from garbage.
///
/// Prerelease-aware (ADR 0006 §5.9): `1.0.0-alpha.11 < 1.0.0-alpha.12 < 1.0.0`. This
/// replaces the T029 cores-only compare, under which every alpha compared equal and the
/// relay couldn't express "at least alpha.12". The relay's default floor is a prerelease
/// (`1.0.0-alpha.0`), so alpha builds aren't nagged by a relay left at its default.
fn client_is_older(app_version: &str, min_client_version: &str) -> bool {
    let (Some((a_core, a_pre)), Some((m_core, m_pre))) =
        (parse_semver(app_version), parse_semver(min_client_version))
    else {
        return false;
    };
    a_core
        .cmp(&m_core)
        .then_with(|| cmp_prerelease(&a_pre, &m_pre))
        .is_lt()
}

/// Build the version advisory when this client is behind the relay's minimum. Advisory
/// only — the direction is "update this app" because the relay publishes the MINIMUM
/// client version (§0.3), never "the server is behind".
fn compute_version_advisory(
    app_version: &str,
    min_client_version: &str,
) -> Option<VersionAdvisory> {
    if client_is_older(app_version, min_client_version) {
        Some(VersionAdvisory {
            min_client_version: min_client_version.to_string(),
            raw: format!(
                "This app is version {app_version}; your Relay requires at least \
                 {min_client_version}. Update YapStack to keep syncing."
            ),
        })
    } else {
        None
    }
}

/// Flatten a reqwest error's full source chain into one verbatim string. The hard product
/// rule is that the underlying detail (rustls alert, refused syscall, …) always reaches the
/// UI, so we never collapse to just the top-level `Display`.
fn error_chain(err: &reqwest::Error) -> String {
    let mut parts = vec![err.to_string()];
    let mut source = std::error::Error::source(err);
    while let Some(s) = source {
        parts.push(s.to_string());
        source = s.source();
    }
    parts.join(": ")
}

/// Heuristic TLS classifier over the flattened error chain.
///
/// TLS DISTINGUISHABILITY (verified for this dep config): reqwest is built with
/// `default-features = false, features = ["json", "rustls-tls"]` (Cargo.toml). In that
/// config reqwest exposes NO typed TLS-error variant — a handshake/cert failure surfaces as
/// a *connect* error (`err.is_connect() == true`) whose SOURCE chain terminates in a
/// `rustls::Error`. So `is_connect()` alone cannot separate "certificate rejected" from
/// "port refused"; the only signal available without adding a rustls dependency is the
/// chain text. We match rustls' documented alert/cert phrasings here. When the chain
/// carries none of these markers we fall back to `Unreachable` but keep the verbatim chain
/// — per T025, TLS that is genuinely indistinguishable degrades to Unreachable, never to a
/// swallowed error.
fn chain_looks_like_tls(chain: &str) -> bool {
    let c = chain.to_ascii_lowercase();
    [
        "certificate",
        "tls handshake",
        "handshakefailure",
        "invalid peer certificate",
        "unknownissuer",
        "notvalidforname",
        "received fatal alert",
        "corrupt message",
        "self-signed",
        "self signed",
        "rustls",
        "bad certificate",
    ]
    .iter()
    .any(|m| c.contains(m))
}

/// Map a send-time reqwest error to a typed probe error. Order matters: timeout first
/// (explicit 5s budget), then TLS (chain heuristic), then everything else → Unreachable.
fn classify_send_error(err: &reqwest::Error) -> RelayProbeError {
    let raw = error_chain(err);
    if err.is_timeout() {
        return RelayProbeError::Unreachable { raw };
    }
    if chain_looks_like_tls(&raw) {
        return RelayProbeError::TlsError { raw };
    }
    // `is_connect()` covers DNS/refused; anything else at send time (redirect loop, etc.)
    // is still "couldn't complete the request" → Unreachable with the verbatim chain.
    RelayProbeError::Unreachable { raw }
}

/// Cap a response body for inclusion in a verbatim `raw` message so an HTML error page
/// can't blow up the surfaced string; the status/endpoint context is always kept.
fn body_snippet(body: &str) -> String {
    const MAX: usize = 300;
    let trimmed = body.trim();
    if trimmed.chars().count() > MAX {
        let head: String = trimmed.chars().take(MAX).collect();
        format!("{head}…")
    } else {
        trimmed.to_string()
    }
}

/// Core of `sync_probe`, parameterized on the app version + request budget so tests can
/// drive it against a local socket with a short timeout. See `sync_probe` for the contract.
async fn probe_relay(
    server_url: &str,
    app_version: &str,
    timeout: Duration,
) -> Result<RelayProbeOk, RelayProbeError> {
    let normalized_url = normalize_relay_url(server_url);
    let endpoint = format!("{normalized_url}/sync/info");
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| RelayProbeError::Unreachable { raw: e.to_string() })?;

    let started = Instant::now();
    let resp = match client.get(&endpoint).send().await {
        Ok(r) => r,
        Err(e) => return Err(classify_send_error(&e)),
    };
    let latency_ms = started.elapsed().as_millis() as u64;

    let status = resp.status();
    // Read the body verbatim regardless of status so `raw` can carry the real detail.
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(RelayProbeError::NotARelay {
            raw: format!("HTTP {status} from {endpoint}: {}", body_snippet(&body)),
        });
    }

    // Sentinel: a 2xx is a relay ONLY if the body carries protocol_version + engine_version.
    let parsed: RelayProbeBody = match serde_json::from_str(&body) {
        Ok(b) => b,
        Err(e) => {
            return Err(RelayProbeError::NotARelay {
                raw: format!(
                    "2xx from {endpoint} but the body is not a YapStack relay info document \
                     ({e}): {}",
                    body_snippet(&body)
                ),
            });
        }
    };

    let version_advisory = parsed
        .min_client_version
        .as_deref()
        .and_then(|min| compute_version_advisory(app_version, min));

    Ok(RelayProbeOk {
        engine_version: parsed.engine_version,
        protocol_version: parsed.protocol_version,
        latency_ms,
        normalized_url,
        version_advisory,
    })
}

/// The relay's published `min_client_version` (`GET /sync/info`), for the per-cycle
/// advisory refresh. `Ok(None)` when the relay publishes none; `Err` when it can't be read.
async fn fetch_min_client_version(
    client: reqwest::Client,
    server_url: String,
) -> Result<Option<String>, String> {
    let endpoint = format!("{}/sync/info", normalize_relay_url(&server_url));
    let resp = client
        .get(&endpoint)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let body: RelayProbeBody = resp.json().await.map_err(|e| e.to_string())?;
    Ok(body.min_client_version)
}

/// The LIVE `yapstack.db` path from managed state — the one DB every sync command touches
/// (post-A3 the live DB *is* the CRR database).
fn live_db_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .try_state::<crate::DbPath>()
        .ok_or_else(|| "db path unavailable".to_string())?
        .inner()
        .as_ref()
        .clone())
}

/// A short-lived PLAIN connection to the live DB for a command that only touches local,
/// non-CRR tables (the audio queue). Deliberately NOT `CrsqlDb::open`: a command whose writes
/// must merge as changesets needs the CRR engine registered on its own connection and opens it
/// itself. The busy timeout is best-effort — a failure to set it only costs retries.
fn ad_hoc_conn(db: &Path) -> Result<rusqlite::Connection, String> {
    // No CREATE: an empty file here would hide a library that boot recovery can still restore.
    let conn = Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(|e| e.to_string())?;
    let _ = conn.busy_timeout(AD_HOC_BUSY_TIMEOUT);
    Ok(conn)
}

/// The session IFF sync is enabled on this device, else `None`. `None` is not an error — the
/// gated commands are no-ops without a relay, and each supplies its OWN honest early value.
fn enabled_session() -> Result<Option<Session>, String> {
    Ok(load_session()?.filter(|s| s.sync_enabled))
}

/// Typed relay connection probe (T025). Returns a TYPED result the UI branches on:
/// `Unreachable` / `TlsError` / `NotARelay` are distinct classes, and a version gap is
/// advisory metadata on SUCCESS — never a failure. 5s request budget; the app version is
/// read the same way as `commands::health_check` (`env!("CARGO_PKG_VERSION")`, kept in
/// lockstep with tauri.conf.json by the build).
#[tauri::command]
#[specta::specta]
pub async fn sync_probe(server_url: String) -> Result<RelayProbeOk, RelayProbeError> {
    probe_relay(
        &server_url,
        env!("CARGO_PKG_VERSION"),
        Duration::from_secs(5),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn sync_status() -> Result<SyncStatusDto, String> {
    match load_session()? {
        None => Ok(SyncStatusDto {
            phase: "disconnected".into(),
            server_url: String::new(),
            email: None,
            device_fingerprint: None,
            roster: vec![],
            vault_key_epoch: None,
            roster_fingerprint: None,
            sync_enabled: false,
            last_error: None,
            pending_entries: 0,
            pending_bytes: 0,
            acked_this_session: 0,
            last_success: None,
            pull_behind: 0,
            crypto_quarantined: 0,
            too_big_to_sync: vec![],
            audio_upload_outstanding: 0,
            audio_backfill_outstanding: 0,
            audio_upload_failed: 0,
            audio_uploaded_total: 0,
            audio_backfill_complete: false,
            removed: false,
            declined: false,
            added_devices: vec![],
            capability_notice: None,
            version_advisory: None,
            sync_table_setup_failures: vec![],
            relay_capability: None,
        }),
        // Signed in: surface the live device index (incl. pending approvals, §7.5).
        Some(s) => Ok(build_status_dto(&s).await),
    }
}

/// A device still PENDING approval (§7.5) does not turn on sync: the drain would push
/// as an unapproved member, which is exactly what the ceremony exists to prevent. The
/// Sync page reads the same device index and shows the waiting state instead of the
/// control; this is the decision at the command boundary.
async fn require_approved(session: &Session) -> Result<(), String> {
    let devices = devices_renewing(session).await?;
    let me = devices
        .devices
        .iter()
        .find(|d| d.client_id == session.client_id);
    match me {
        Some(d) if d.status == "pending" => {
            return Err(
                "This device is still waiting for approval from one of your other devices."
                    .to_string(),
            );
        }
        Some(d) if d.status == "revoked" => {
            return Err(
                "This device was removed from the account on another device. Sign out, \
                 then sign in again to request approval."
                    .to_string(),
            );
        }
        Some(_) => {}
        // Not in the device index at all. Since A7 a recovery sign-in enrols the device
        // and since A10 a sign-in without a valid proof binds no device at all, so the
        // only ways here are a relay older than this app (it ignored the identity
        // fields) or a device row that vanished. The relay refuses pushes and audio
        // uploads from an unenrolled device, so turning sync on would only surface a
        // permanent error; say so instead.
        None => {
            return Err(
                "The relay doesn't list this device, so it can't sync yet. This usually \
                 means the app or the relay needs updating; sign out and sign in again \
                 once both are current."
                    .to_string(),
            );
        }
    }
    Ok(())
}

/// What turning on sync would leave behind (see [`account_switch`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountSwitchDto {
    /// Recordings in this library whose audio isn't on this device, so they stay with the old
    /// account. `None` when they can't be counted.
    recordings_left: Option<u64>,
}

/// The switch that turning on sync for `tenant` would make, or `None` when this library isn't
/// synced with another account. Reads only; [`reconcile_account_binding`] makes the switch.
fn account_switch(live_db: &Path, tenant: Uuid) -> Result<Option<AccountSwitchDto>, String> {
    let conn = ad_hoc_conn(live_db)?;
    if !schema::table_exists(&conn, "_yapstack_sync_meta").map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let bound = state::get_meta(&conn, K_BOUND_TENANT).map_err(|e| e.to_string())?;
    if bound.is_none_or(|b| b == tenant.to_string()) {
        return Ok(None);
    }
    let cache_dir = fetch_cache_dir(live_db);
    // `downloaded_parts` reads an unreadable folder as empty, which would count too many.
    let readable = !cache_dir.exists() || std::fs::read_dir(&cache_dir).is_ok();
    let recordings_left = readable
        .then(|| {
            let downloaded = yapstack_sync::audio::downloaded_parts(&cache_dir);
            yapstack_sync::audio::recordings_not_here(&conn, &downloaded)
                .inspect_err(|e| tracing::warn!("sync: counting recordings to leave behind: {e}"))
                .ok()
        })
        .flatten();
    Ok(Some(AccountSwitchDto { recordings_left }))
}

/// Ask before `sync_enable`: what the old account keeps if this device switches to the
/// signed-in one. `None` when turning on sync isn't a switch.
#[tauri::command]
#[specta::specta]
pub async fn sync_account_switch(
    app: tauri::AppHandle,
) -> Result<Option<AccountSwitchDto>, String> {
    let session = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    let db_path = live_db_path(&app)?;
    tokio::task::spawn_blocking(move || account_switch(&db_path, session.tenant_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
#[specta::specta]
pub async fn sync_enable(
    app: tauri::AppHandle,
    runtime: State<'_, SyncRuntimeState>,
) -> Result<SyncStatusDto, String> {
    let runtime = runtime.inner().clone();
    let stops_seen = runtime.lock().unwrap_or_else(|e| e.into_inner()).stops;
    let session = load_session()?.ok_or_else(|| "Sign in before enabling sync.".to_string())?;

    if !session.sync_enabled {
        require_approved(&session).await?;
    }

    let db_path = live_db_path(&app)?;
    let db_service = app
        .try_state::<crate::db_service::DbServiceState>()
        .ok_or_else(|| "db service unavailable".to_string())?
        .inner()
        .clone();

    // A3 cutover: turn the LIVE yapstack.db INTO the CRR database (backup kept), so the
    // drain captures every UI write. Runs on a blocking thread (VACUUM/checkpoint/rename).
    //
    // Then, unless sync was stopped or the account changed meanwhile, bind the library to the
    // account (a SWITCH or first bind resets the watermarks + outbox before the drain starts; a
    // same-account re-enable is a no-op), start the drain on its own thread and record it.
    let session = tokio::task::spawn_blocking(move || -> Result<Session, String> {
        perform_cutover(&db_path, &db_service)?;
        start_unless_stopped(&runtime, stops_seen, || {
            // Read again: the tokens may have been renewed since.
            let current = load_session()?
                .filter(|s| same_account(s, &session))
                .ok_or_else(|| STOPPED_MEANWHILE.to_string())?;
            reconcile_account_binding(&db_path, current.tenant_id)?;
            let app_audio = app_audio_dir(&app);
            let mut drain = spawn_drain(
                applied_announcer(app),
                app_audio,
                db_path,
                current.server_url.clone(),
                current.bearer.clone(),
                current.vault_key()?,
                current.epoch,
                current.tenant_id,
                current.client_id,
            )?;
            match update_session(|s| s.sync_enabled = true) {
                Ok(session) => Ok((drain, session)),
                Err(e) => {
                    drain.stop();
                    Err(e)
                }
            }
        })
    })
    .await
    .map_err(|e| e.to_string())??;

    // Item 1: refresh the per-account anchor (survives sign-out) with this account's current
    // tenant binding + anti-substitution baselines.
    persist_account_anchor(&session)?;
    Ok(build_status_dto(&session).await)
}

fn same_account(a: &Session, b: &Session) -> bool {
    a.tenant_id == b.tenant_id && a.client_id == b.client_id
}

/// Sign out. ASYNC (item 3) so `DrainHandle::stop()` — which JOINS the audio/SSE/kick lanes —
/// runs on a blocking pool thread, NEVER on the Tauri event loop; a synchronous command body
/// would freeze the whole UI for as long as a lane takes to reach its stop check. The per-
/// account anchor is deliberately NOT cleared (item 1): a routine sign-out preserves the
/// account's anti-substitution baselines so the next sign-in stays a known device, not TOFU.
/// `sync_forget_account` is the explicit path that clears an anchor.
#[tauri::command]
#[specta::specta]
pub async fn sync_sign_out(runtime: State<'_, SyncRuntimeState>) -> Result<(), String> {
    let runtime = runtime.inner().clone();
    let signed_in = load_session().ok().flatten();
    tokio::task::spawn_blocking(move || stop_sync(&runtime, clear_session))
        .await
        .map_err(|e| e.to_string())??;
    recovery_code::drop_waiting_code();
    // After the device has signed out, which never waits for the relay (§15.8).
    if let Some(s) = signed_in {
        sign_out_at_relay(&s);
    }
    Ok(())
}

/// Remove another device from the account (SYNC_SPEC §15.D). The human chose the device by
/// its tile; this ACTIVE device re-anchors on the authoritative signed roster, drops the
/// target from the VERIFIED membership (never from the relay's index), signs `counter + 1`
/// at the current epoch, and uploads with `revoked_devices = [target]`. The relay marks the
/// row revoked and kills its refresh families; its writes are refused at once and its reads
/// stop when its access token expires. Relay-side eviction only: the removed device keeps
/// what it already synced (retiring its key is vault-key rotation, deferred). Refuses to
/// remove this device itself.
#[tauri::command]
#[specta::specta]
pub async fn sync_remove_device(
    fingerprint: String,
    password: String,
) -> Result<SyncStatusDto, String> {
    let mut session = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    let vault_key = session.vault_key()?;
    // Re-authentication (the relay requires the current auth key for any removal).
    let salt_b64 = session
        .salt_enc_b64
        .clone()
        .ok_or_else(|| "Sign in again first.".to_string())?;
    let salt_enc = B64
        .decode(salt_b64.as_bytes())
        .map_err(|_| "corrupt cached salt".to_string())?;
    let stretch = yapstack_crypto::kdf::client_stretch(password.as_bytes(), &salt_enc)
        .map_err(|e| e.to_string())?;
    let (current_auth_key, _) = yapstack_crypto::kdf::split_keys(&stretch);
    let current_auth_key_b64 = B64.encode(current_auth_key);
    if session.device_fingerprint.as_deref() == Some(fingerprint.as_str()) {
        return Err("You can't remove the device you're using. Sign out instead.".to_string());
    }
    let mut attempts = 0;
    loop {
        attempts += 1;
        let prev_roster = reanchor_roster(&mut session, &vault_key).await?;
        let verified_counter = prev_roster.counter;

        // The target is located in the VERIFIED roster by fingerprint — never in the
        // relay's advisory index.
        let target = prev_roster
            .devices
            .iter()
            .find(|d| {
                B64.decode(d.ed25519_pub.as_bytes())
                    .map(|pk| sha256_fingerprint(&pk) == fingerprint)
                    .unwrap_or(false)
            })
            .cloned()
            .ok_or_else(|| "That device isn't on this account anymore.".to_string())?;
        if target.client_id == session.client_id {
            return Err("You can't remove the device you're using. Sign out instead.".to_string());
        }
        let entries: Vec<RosterDeviceEntry> = prev_roster
            .devices
            .iter()
            .filter(|d| d.client_id != target.client_id)
            .cloned()
            .collect();
        let active_ids: Vec<Uuid> = entries.iter().map(|e| e.client_id).collect();
        let new_counter = verified_counter as i64 + 1;
        let roster = SignedRoster {
            version: 1,
            tenant_id: session.tenant_id,
            vault_key_epoch: session.epoch,
            counter: new_counter as u64,
            devices: entries,
        };
        let (device_list_value, signature_b64, roster_fp) =
            sign_roster_for_upload(&roster, &vault_key)?;
        match http_put_roster(
            &session,
            &RosterUploadRequest {
                device_list: device_list_value,
                signature: signature_b64,
                counter: new_counter,
                vault_key_epoch: session.epoch as i64,
                active_devices: active_ids,
                revoked_devices: vec![target.client_id],
                current_auth_key: Some(current_auth_key_b64.clone()),
            },
        )
        .await
        .map_err(|e| {
            if e.starts_with("relay error 401") {
                "That password is wrong.".to_string()
            } else {
                e
            }
        })? {
            RosterPutOutcome::Ok(_) => {
                save_uploaded_list(&mut session, &roster, &roster_fp)?;
                break;
            }
            RosterPutOutcome::Conflict if attempts < 2 => continue,
            RosterPutOutcome::Conflict => {
                return Err(
                    "roster upload kept losing to a concurrent change — please try again".into(),
                )
            }
        }
    }
    // The removed device may have been what held a floor raise: ask again now (O3).
    CAPABILITY_RESETS.request_raise_backoff_reset();
    drain_wake().notify_one();
    Ok(build_status_dto(&session).await)
}

/// Turn sync OFF on this device while staying signed in (SYNC_SPEC §15.E): stop every lane
/// (off the event loop, like sign-out) and persist `sync_enabled = false` so neither this
/// session nor the next boot starts a drain. The database stays CRR-prepared and keeps its
/// watermarks and account binding, so turning sync back on (`sync_enable`) resumes where it
/// left off instead of re-syncing history. Tokens, the vault key and the roster are untouched.
#[tauri::command]
#[specta::specta]
pub async fn sync_disable(runtime: State<'_, SyncRuntimeState>) -> Result<SyncStatusDto, String> {
    let runtime = runtime.inner().clone();
    let session = tokio::task::spawn_blocking(move || {
        stop_sync(&runtime, || {
            // Clear the lanes' published state so the next status poll does not show a stale
            // backlog or health from the drain that just stopped.
            reset_published_lane_state(None);
            update_session(|s| s.sync_enabled = false)
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(build_status_dto(&session).await)
}

/// "Forget this account on this device", after the relay seems to have been set up again: the
/// salt this device knows no longer stops a sign-in. The anchors stay, marked forgotten: a
/// first list, or one of the same tenant (or salt, with a password), is still compared with
/// the saved list, and a list that brings back a removed device always needs the restore
/// prompt (`saved_list::store_signed_in`). Distinct from `sync_sign_out`, which keeps the
/// anchor as it is.
#[tauri::command]
#[specta::specta]
pub fn sync_forget_account(server_url: String, email: String) -> Result<(), String> {
    forget_account_anchor(&server_url, &email)
}

/// After a sign-in was refused because the server's device list is older than or different
/// from the saved one, the person can say they restored the server from a backup. The next
/// sign-in to that account then takes exactly that list and saves it as the account's only
/// baseline. Any other list is still compared as before. A list that brings back a device
/// this install saw removed needs `bring_back_removed` (CRYPTO_SPEC §7.4 exception).
#[tauri::command]
#[specta::specta]
pub fn sync_accept_device_list(bring_back_removed: bool) -> Result<(), String> {
    accept_refused_list(bring_back_removed)
}

/// The device list the last sign-in was refused for, compared with the one this device saved:
/// which devices are new and which come back after they were removed. `None` if there is none.
#[tauri::command]
#[specta::specta]
pub fn sync_refused_device_list() -> Option<RefusedDeviceListDto> {
    refused_device_list()
}

/// Decline a device that asks to join (CRYPTO_SPEC §15.10), naming the request the person
/// saw. It gives nobody access, so it needs no password.
#[tauri::command]
#[specta::specta]
pub async fn sync_decline_device(
    fingerprint: String,
    request_id: String,
) -> Result<SyncStatusDto, String> {
    decline_device(&fingerprint, &request_id).await
}

/// Dismiss the notice that a device was added (CRYPTO_SPEC §15.9).
#[tauri::command]
#[specta::specta]
pub fn sync_dismiss_added_device(fingerprint: String) -> Result<(), String> {
    dismiss_added(&fingerprint)
}

// ----- Pairing (CRYPTO_SPEC §15) -----
//
// The trusted computer (T) shows a code, asks for the number the new device shows, checks the
// user and adds the device. The new device (N) reads the code, shows its number, and asks the
// question in step 14 before anything syncs. The screens poll the `status` commands.

/// Whether the signed-in relay offers pairing, needs an update for it, or can't be reached.
#[tauri::command]
#[specta::specta]
pub async fn sync_pairing_offered() -> Result<pairing::PairingOfferDto, String> {
    let s = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    Ok(pairing::pairing_offer(&s.server_url).await)
}

/// T: make a code for a new device (step 2).
#[tauri::command]
#[specta::specta]
pub async fn sync_pair_start() -> Result<pairing::TrustedPairingDto, String> {
    pairing::start_trusted().await
}

/// T: where its side is. `None` when no pairing is open.
#[tauri::command]
#[specta::specta]
pub async fn sync_pair_status() -> Option<pairing::TrustedPairingDto> {
    pairing::trusted_status().await
}

/// T: the number typed from the new device (step 9). One try.
#[tauri::command]
#[specta::specta]
pub async fn sync_pair_compare(number: String) -> Result<pairing::TrustedPairingDto, String> {
    pairing::compare_number(&number).await
}

/// T: how the identity check will be made (PD1). `None` when nothing waits for it.
#[tauri::command]
#[specta::specta]
pub async fn sync_pair_identity_check() -> Option<pairing_check::IdentityCheckDto> {
    pairing_check::identity_check().await
}

/// T: check with a fingerprint or face, then add the device.
#[tauri::command]
#[specta::specta]
pub async fn sync_pair_add_with_biometrics() -> Result<pairing::TrustedPairingDto, String> {
    pairing_check::add_with_biometrics().await
}

/// T: check with the account password, then add the device.
#[tauri::command]
#[specta::specta]
pub async fn sync_pair_add_with_password(
    password: String,
) -> Result<pairing::TrustedPairingDto, String> {
    pairing_check::add_with_password(password).await
}

/// T: stop. Before M5 nothing is sent; after it, nothing can be called back.
#[tauri::command]
#[specta::specta]
pub async fn sync_pair_cancel() {
    pairing::cancel_trusted().await
}

/// N: read a pasted code. Nothing is sent until the relay it names is accepted.
#[tauri::command]
#[specta::specta]
pub async fn sync_pair_read_code(text: String) -> Result<pairing::NewPairingDto, String> {
    pairing::read_code(&text).await
}

/// N: accept the relay the code names and start.
#[tauri::command]
#[specta::specta]
pub async fn sync_pair_accept() -> Result<pairing::NewPairingDto, String> {
    pairing::accept_relay().await
}

/// N: where its side is. `None` when no pairing is open.
#[tauri::command]
#[specta::specta]
pub async fn sync_pair_new_status() -> Option<pairing::NewPairingDto> {
    pairing::new_status().await
}

/// N: "Start again as a new device", after the other computer said this device's own id
/// belongs to another account. The next code pairs it under a new id, which Yes keeps.
#[tauri::command]
#[specta::specta]
pub fn sync_pair_start_as_new_device() -> Result<(), String> {
    pairing::start_as_new_device()
}

/// N: stop.
#[tauri::command]
#[specta::specta]
pub async fn sync_pair_new_cancel() {
    pairing::cancel_new().await
}

/// N: the question in step 14, while a paired session waits for it.
#[tauri::command]
#[specta::specta]
pub fn sync_paired_question() -> Option<pairing_staged::StagedQuestionDto> {
    pairing_staged::staged_question()
}

/// N: Yes. The session is published; sync is then turned on as after a sign-in.
#[tauri::command]
#[specta::specta]
pub async fn sync_paired_yes() -> Result<(), pairing_staged::PairedYesRefusedDto> {
    pairing_staged::answer_yes()
        .await
        .map_err(|why| why.refused())
}

/// N: No. Ends the sign-in at the relay and clears what was staged, also when it can't be
/// reached.
#[tauri::command]
#[specta::specta]
pub async fn sync_paired_no() {
    pairing_staged::answer_no().await
}

/// Where the account's recovery code stands, and anything to tell the person about it.
#[tauri::command]
#[specta::specta]
pub async fn sync_recovery_code_status(
) -> Result<recovery_code::RecoveryCodeStatusDto, recovery_code::RecoveryCodeStop> {
    recovery_code::status().await
}

/// The person read a notice from `sync_recovery_code_status`.
#[tauri::command]
#[specta::specta]
pub fn sync_dismiss_recovery_code_notice(version: u32) -> Result<(), String> {
    recovery_code::dismiss_notice(version)
}

/// Check the owner and return a new recovery code (CRYPTO_SPEC §16.7). It is not active until
/// `sync_activate_recovery_code`. Without a password, asks for a fingerprint or face.
#[tauri::command]
#[specta::specta]
pub async fn sync_make_recovery_code(
    password: Option<String>,
) -> Result<recovery_code::NewRecoveryCodeDto, recovery_code::RecoveryCodeStop> {
    recovery_code::make(password).await
}

/// The person saved the code from `sync_make_recovery_code`: replace the old one with it.
#[tauri::command]
#[specta::specta]
pub async fn sync_activate_recovery_code() -> recovery_code::RecoveryCodeOutcome {
    recovery_code::activate().await
}

/// Drop the code from `sync_make_recovery_code`.
#[tauri::command]
#[specta::specta]
pub fn sync_cancel_recovery_code() {
    recovery_code::cancel();
}

/// S2 producer seam: enqueue every finalized audio part of `session_id` onto the durable
/// upload queue at NORMAL priority (jumps ahead of the LOW-priority backfill). Called
/// FIRE-AND-FORGET from the frontend on session finalize — recording is never blocked by
/// this, and the durable queue survives a restart. Idempotent (INSERT-OR-IGNORE by
/// `part_id`), so a re-finalize or an overlap with the backfill walk never double-uploads.
/// A no-op when sync is not enabled on this device (nothing drains the queue yet; the
/// backfill walk will re-enqueue on next enable). Opens a lightweight plain connection to
/// the live DB and only ever writes the local, non-CRR queue table.
#[tauri::command]
#[specta::specta]
pub fn audio_enqueue_session(app: tauri::AppHandle, session_id: String) -> Result<u32, String> {
    // Only meaningful once sync is on — otherwise the queue has no drainer.
    if enabled_session()?.is_none() {
        return Ok(0);
    }
    let db_path = live_db_path(&app)?;
    let conn = ad_hoc_conn(&db_path)?;
    yapstack_sync::audio::ensure_queue_table(&conn).map_err(|e| e.to_string())?;

    let parts = own_session_parts(
        &conn,
        &recording_dirs(app_audio_dir(&app).as_deref(), &conn),
        &session_id,
    )?;

    let mut enqueued = 0u32;
    for (part_id, file_path) in parts {
        match yapstack_sync::audio::enqueue_on_save(&conn, &part_id, &file_path, &session_id) {
            Ok(true) => enqueued += 1,
            Ok(false) => {}
            Err(e) => tracing::warn!("audio_enqueue_session: enqueue {part_id}: {e}"),
        }
    }
    if enqueued > 0 {
        publish_audio_lane(&conn);
    }
    Ok(enqueued)
}

/// S2 manual-retry seam for the Sync panel: re-arm every `failed` audio-upload entry so the
/// uploader picks them up on its next cycle (D9 — failed entries retry on app start PLUS
/// manual retry). Returns the number re-armed. No-op when sync is disabled.
#[tauri::command]
#[specta::specta]
pub fn audio_retry_failed_uploads(app: tauri::AppHandle) -> Result<u32, String> {
    if enabled_session()?.is_none() {
        return Ok(0);
    }
    let db_path = live_db_path(&app)?;
    let conn = ad_hoc_conn(&db_path)?;
    let n = yapstack_sync::audio::retry_failed(&conn).map_err(|e| e.to_string())?;
    Ok(n as u32)
}

/// Item 1 manual retry seam for the Sync panel's crypto-quarantine warning row. Re-attempts
/// decryption of EVERY quarantined changeset under the CURRENT vault key + epoch — the
/// key-epoch recovery path: a device that pulled peer writes before its key was reconciled can
/// drain the "unreadable" backlog once the right key arrives. Recovered changesets merge (their
/// original clock intact, so cr-sqlite LWW converges) and leave the quarantine; genuinely
/// corrupt/tampered ones stay flagged as a durable tamper signal, never dropped. Opens the LIVE
/// CRR DB (same DB the drain quarantines into) with the CRR engine registered so the recovered
/// merges apply. Returns the number recovered. No-op when sync is disabled.
#[tauri::command]
#[specta::specta]
pub fn sync_retry_crypto_quarantine(app: tauri::AppHandle) -> Result<u32, String> {
    let Some(session) = enabled_session()? else {
        return Ok(0);
    };
    let vault_key = session.vault_key()?;
    let db_path = live_db_path(&app)?;
    // CrsqlDb::open registers the pinned CRR engine + sync pragmas (busy_timeout/WAL), so this
    // second connection merges recovered changesets safely alongside the running drain.
    let db = CrsqlDb::open(&db_path).map_err(|e| e.to_string())?;
    let cipher = ChangesetCipher::new(
        vault_key,
        session.epoch,
        session.tenant_id,
        SYNC_SCHEMA_VERSION,
        CRSQLITE_ENGINE_VERSION,
    );
    let report = outbox::retry_crypto_quarantine(db.conn(), &cipher).map_err(|e| e.to_string())?;
    if report.recovered > 0 {
        // Recovered changesets changed visible rows: nudge the UI to refresh and wake the drain
        // so the status DTO re-publishes the now-lower quarantine count promptly.
        if let Err(e) = app.emit(SYNC_APPLIED_EVENT, ()) {
            tracing::warn!("sync_retry_crypto_quarantine: emit {SYNC_APPLIED_EVENT} failed: {e}");
        }
        drain_wake().notify_one();
    }
    Ok(report.recovered as u32)
}

/// S3 dictation fold-in — FIRE-AND-FORGET enqueue of a saved dictation's WAV onto the upload
/// queue (NORMAL priority). Dictation audio has no `session_audio_parts` row; the part
/// identity IS the `dictation_history.id` (self-referential AAD `session_id`, matching the
/// backfill walk + fetch path). Idempotent (INSERT-OR-IGNORE by part_id). No-op when sync is
/// off. Returns 1 if newly enqueued, else 0.
#[tauri::command]
#[specta::specta]
pub fn audio_enqueue_dictation(app: tauri::AppHandle, dictation_id: String) -> Result<u32, String> {
    if enabled_session()?.is_none() {
        return Ok(0);
    }
    let db_path = live_db_path(&app)?;
    let conn = ad_hoc_conn(&db_path)?;
    yapstack_sync::audio::ensure_queue_table(&conn).map_err(|e| e.to_string())?;
    let Some(wav) = own_dictation_recording(
        &conn,
        &recording_dirs(app_audio_dir(&app).as_deref(), &conn),
        &dictation_id,
    ) else {
        return Ok(0);
    };
    // session_id == part_id (self): dictation has no owning session.
    match yapstack_sync::audio::enqueue_on_save(&conn, &dictation_id, &wav, &dictation_id) {
        Ok(true) => {
            publish_audio_lane(&conn);
            Ok(1)
        }
        Ok(false) => Ok(0),
        Err(e) => Err(e.to_string()),
    }
}

// ----- Fetch-on-demand playback (S3, D2/D3) -----
//
// The single-flight registry + fetch worker live here (the desktop owns the transport, the
// vault key, and the cache dir); the coalescing/decrypt-to-cache primitives are the engine's
// (`yapstack_sync::audio`). Player views POLL `audio_prepare_part` per missing part — it
// resolves D2 order (cache hit → same-device path is handled FE-side via `audio_files_exist`
// → fetch), joins/starts the single in-flight fetch, and reports progress or a terminal
// state. `audio_cancel_part` cancels an in-flight fetch AND clears the slot (the retry seam).

/// Process-wide single-flight fetch registry (one in-flight download per part_id).
fn fetch_registry() -> &'static yapstack_sync::audio::FetchRegistry {
    static CELL: OnceLock<yapstack_sync::audio::FetchRegistry> = OnceLock::new();
    CELL.get_or_init(yapstack_sync::audio::FetchRegistry::new)
}

/// Keep-until-clear fetch cache dir (this device's dir, D2 — never the source device's path).
fn fetch_cache_dir(db_path: &Path) -> PathBuf {
    db_path.with_file_name("audio-fetch-cache")
}

/// Encrypted-download scratch dir (beside the cache, on this device).
fn fetch_temp_dir(db_path: &Path) -> PathBuf {
    db_path.with_file_name("audio-fetch-tmp")
}

/// Player-facing fetch state for one part (polled). Distinct honest states, never silent.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AudioPreparePartDto {
    /// The decrypted audio is in the local cache (or was already local) — `path` is a
    /// trusted absolute path the `audio-stream://` protocol serves.
    Ready { path: String },
    /// A download is in flight; `received`/`total` (bytes) drive the "Fetching N%" bar
    /// (`total == 0` = not yet known).
    Fetching { received: u64, total: u64 },
    /// Admitted but not yet started — the global concurrency cap (2) is busy and this part
    /// waits in the FIFO admission queue. The player renders "waiting".
    Queued,
    /// The relay has no blob for this part (source device hasn't uploaded it) — the
    /// honest "audio is on <device>" state. NOT a stable terminal anymore: the slot is
    /// cleared so the player's 30s re-probe re-attempts, and the fetch starts by itself
    /// once the source device's upload lands.
    NotOnServer,
    /// The cache volume positively reported insufficient space (disk precheck) — `needed`
    /// bytes is the full clean-disk budget for the "Not enough disk space (need ~X)" copy.
    /// Slot cleared, so a retry after freeing space starts fresh.
    NoSpace { needed: u64 },
    /// Can't reach the sync server (relay unreachable).
    Unreachable,
    /// The relay rejected the bearer (HTTP 401) mid-fetch. Distinct from a generic error:
    /// the drain refreshes the token on its own cycle, so the player shows "Sync session
    /// expired — reconnecting…" and simply re-probes; the slot is cleared so the re-probe
    /// re-attempts with the freshly-persisted bearer (self-healing, no user action).
    AuthExpired,
    /// The blob failed to decrypt/verify — a tamper signal (logged at warn server-side of the
    /// fetch worker). Distinct copy: "audio failed verification". Sticky until the user
    /// explicitly retries (the bar's Retry clears the slot via `audio_cancel_part`) — a
    /// tamper signal must never auto-retry.
    VerificationFailed,
    /// Any other fetch/IO fault, surfaced verbatim (never auto-routed).
    Error { message: String },
}

/// Parse a hyphenated- or simple-format UUID string into its 16 raw bytes for the crypto AAD.
fn uuid16(s: &str) -> Result<[u8; 16], String> {
    Uuid::parse_str(s)
        .map(|u| *u.as_bytes())
        .map_err(|_| format!("not a UUID: {s}"))
}

/// The part's owning-session id (for the AAD) + file extension, resolved from the local DB.
/// Session recordings come from `session_audio_parts`; dictation audio's identity is its own
/// `dictation_history.id` (self-referential session_id) — the S3 dictation fold-in.
fn resolve_part_identity(conn: &rusqlite::Connection, part_id: &str) -> Option<(String, String)> {
    if let Ok((session_id, format)) = conn.query_row(
        "SELECT session_id, format FROM session_audio_parts WHERE id = ?1",
        [part_id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    ) {
        let ext = if format.eq_ignore_ascii_case("mp3") {
            "mp3"
        } else {
            "wav"
        };
        return Some((session_id, ext.to_string()));
    }
    if let Ok(wav) = conn.query_row(
        "SELECT wav_file_path FROM dictation_history WHERE id = ?1",
        [part_id],
        |r| r.get::<_, String>(0),
    ) {
        let ext = if wav.to_ascii_lowercase().ends_with(".mp3") {
            "mp3"
        } else {
            "wav"
        };
        // session_id == part_id (self) — matches the enqueue + backfill dictation identity.
        return Some((part_id.to_string(), ext.to_string()));
    }
    None
}

/// Build the player-facing DTO from a slot's live progress + terminal outcome. On a retryable
/// terminal (unreachable / auth-expired / not-on-server / no-space / other error) the slot is
/// cleared so the NEXT poll (a user retry, or the player's automatic 30s re-probe for
/// not-on-server and auth-expired) starts fresh; `Ready` and `VerificationFailed` are the only
/// stable terminals here — `VerificationFailed` because a re-download of a tampered blob would
/// fail identically (recoverable ONLY via the bar's explicit Retry → `audio_cancel_part`),
/// and `Fetched` slots are cleaned up by the WORKER at finish (see the worker in
/// `audio_prepare_part`), so this arm only serves the brief window before that removal.
fn slot_to_dto(
    part_id: &str,
    slot: &yapstack_sync::audio::FetchSlot,
    cache_path: &Path,
) -> AudioPreparePartDto {
    use yapstack_sync::audio::FetchResult;
    match slot.outcome() {
        None if slot.is_queued() => AudioPreparePartDto::Queued,
        None => {
            let (received, total) = slot.progress.snapshot();
            AudioPreparePartDto::Fetching { received, total }
        }
        Some(Ok(FetchResult::Fetched)) => AudioPreparePartDto::Ready {
            path: cache_path.to_string_lossy().into_owned(),
        },
        Some(Ok(FetchResult::NotOnServer)) => {
            // Clear the slot (auto-fetch S3.5): the source device may simply not have
            // uploaded YET, so the player re-probes on a 30s cadence and each probe must be
            // a real re-attempt, not a read of this stale terminal.
            fetch_registry().remove(part_id);
            AudioPreparePartDto::NotOnServer
        }
        Some(Ok(FetchResult::NoSpace { needed })) => {
            // Clear so a retry AFTER the user frees space starts a fresh download.
            fetch_registry().remove(part_id);
            AudioPreparePartDto::NoSpace { needed }
        }
        Some(Ok(FetchResult::Cancelled)) => {
            // A cancel leaves the slot idle; clear it so a replay starts a fresh fetch.
            fetch_registry().remove(part_id);
            AudioPreparePartDto::NotOnServer
        }
        Some(Err(code)) => {
            let dto = match code.as_str() {
                "unreachable" => AudioPreparePartDto::Unreachable,
                "auth_expired" => AudioPreparePartDto::AuthExpired,
                "verification" => AudioPreparePartDto::VerificationFailed,
                other => AudioPreparePartDto::Error {
                    message: other.strip_prefix("error:").unwrap_or(other).to_string(),
                },
            };
            // Verification is a stable terminal (re-download would fail identically); the
            // transient errors clear so a manual retry re-attempts.
            if !matches!(dto, AudioPreparePartDto::VerificationFailed) {
                fetch_registry().remove(part_id);
            }
            dto
        }
    }
}

/// Available bytes on the volume holding `path` (walking up to the nearest existing
/// ancestor), or `None` when the platform can't say — the disk precheck FAILS OPEN on
/// `None` (engine contract: never fabricate a NoSpace). Unix: `statvfs` (`f_bavail *
/// f_frsize` — the unprivileged-available figure, matching what a write can actually use).
/// Windows: `GetDiskFreeSpaceExW`'s caller-available counter.
fn volume_free_space(path: &Path) -> Option<u64> {
    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(probe.as_os_str().as_bytes()).ok()?;
        let mut st = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: `c` is a valid NUL-terminated path and `st` is sized for statvfs; the
        // struct is only read after a 0 (success) return.
        let rc = unsafe { libc::statvfs(c.as_ptr(), st.as_mut_ptr()) };
        if rc != 0 {
            return None;
        }
        let st = unsafe { st.assume_init() };
        // Field widths differ per libc target (u32 on macOS, u64 on Linux) — widen to u64.
        // The cast is a no-op on targets where the field is already u64, hence the allow.
        #[allow(clippy::unnecessary_cast)]
        Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = probe
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut avail: u64 = 0;
        // SAFETY: `wide` is a NUL-terminated UTF-16 path; `avail` outlives the call; the
        // two totals are explicitly optional (null) per the API contract.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut avail,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(avail)
    }
}

/// S3 fetch-on-demand entry point (polled per missing part). Resolves D2 order, joins the
/// single in-flight fetch (starting it on the first call), and returns the current state.
/// `high_priority` (default false) puts the part in the queue's HIGH class — the session
/// view the user is looking at passes true so its ordered parts start ahead of queued
/// background dictation prefetches; a poll of an already-QUEUED normal part with
/// `high_priority` promotes it in place (FETCH POLISH item 5).
#[tauri::command]
#[specta::specta]
pub fn audio_prepare_part(
    app: tauri::AppHandle,
    part_id: String,
    high_priority: Option<bool>,
) -> Result<AudioPreparePartDto, String> {
    let high = high_priority.unwrap_or(false);
    // No server to fetch from → stays the honest on-device state.
    let Some(session) = enabled_session()? else {
        return Ok(AudioPreparePartDto::NotOnServer);
    };
    let db_path = live_db_path(&app)?;
    let conn = ad_hoc_conn(&db_path)?;
    let Some((session_id, ext)) = resolve_part_identity(&conn, &part_id) else {
        return Err(format!("unknown audio part: {part_id}"));
    };
    drop(conn);

    let cache_path = fetch_cache_path(&db_path, &part_id, &ext)?;
    let cache_dir = fetch_cache_dir(&db_path);

    // D2 step 1: a present cache file wins outright. Register the cache dir as trusted so the
    // audio-stream:// handler serves it, then hand back the path.
    if yapstack_sync::audio::cache_hit(&cache_path) {
        crate::register_trusted_audio_dir(&app, &cache_dir);
        return Ok(AudioPreparePartDto::Ready {
            path: cache_path.to_string_lossy().into_owned(),
        });
    }

    // Coalesce onto an existing slot (queued or in flight) without re-reading the keychain.
    // A high-priority poll of a part that is still admission-queued in the NORMAL class
    // promotes it (e.g. the user opens a session whose dictation-prefetched parts queued
    // earlier) — a no-op for running/terminal/already-high slots.
    if let Some(slot) = fetch_registry().get(&part_id) {
        if high {
            fetch_registry().promote(&part_id);
        }
        return Ok(slot_to_dto(&part_id, &slot, &cache_path));
    }

    // Build the deferred starter: when the registry admits this part (immediately if a
    // permit is free, else FIFO after a running fetch finishes) it spawns the ONE download
    // worker thread (a 599 MB download must not block the command runtime). Every started
    // worker calls `task_finished` exactly once so the global cap (2) frees correctly.
    let vault_key = session.vault_key()?;
    let id = yapstack_crypto::audio_stream::AudioIdentity {
        tenant_id: *session.tenant_id.as_bytes(),
        session_id: uuid16(&session_id)?,
        part_id: uuid16(&part_id)?,
        epoch: session.epoch,
    };
    let server_url = session.server_url.clone();
    let bearer = session.bearer.clone();
    let temp_dir = fetch_temp_dir(&db_path);
    let cache_for_worker = cache_path.clone();
    let part_for_worker = part_id.clone();
    let app_for_worker = app.clone();
    let cache_dir_for_worker = cache_dir.clone();
    let part_for_starter = part_id.clone();
    let starter: yapstack_sync::audio::FetchStarter = Box::new(move || {
        // The slot exists by the time the registry runs any starter; a missing slot means
        // it was removed while queued, which cancel_if_queued prevents for queued entries —
        // guard anyway so a race can only ever no-op (still releasing the permit).
        let Some(slot_for_worker) = fetch_registry().get(&part_for_starter) else {
            fetch_registry().task_finished();
            return;
        };
        let spawn = std::thread::Builder::new()
            .name("yapstack-audio-fetch".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        slot_for_worker.finish(Err(format!("error:runtime: {e}")));
                        fetch_registry().task_finished();
                        return;
                    }
                };
                let transport = HttpTransport::new(server_url, bearer);
                // Disk precheck probe (S3 auto-fetch): platform free-space, fail-open.
                let probe = |p: &Path| volume_free_space(p);
                let result = rt.block_on(yapstack_sync::audio::fetch_blob_to_cache(
                    &transport,
                    &vault_key,
                    &id,
                    &part_for_worker,
                    &temp_dir,
                    &cache_for_worker,
                    &slot_for_worker.progress,
                    Some(&probe),
                ));
                let terminal = match result {
                    Ok(r) => Ok(r),
                    Err(e) if e.is_network() => Err("unreachable".to_string()),
                    // 401 mid-fetch: the bearer expired. Its own terminal (not a generic
                    // error) so the player can show "reconnecting…" and re-probe — the
                    // drain refreshes the token; the cleared slot makes the next probe a
                    // real re-attempt with the reloaded bearer (self-healing).
                    Err(yapstack_sync::SyncError::Unauthorized) => Err("auth_expired".to_string()),
                    Err(yapstack_sync::SyncError::Crypto(_)) => {
                        tracing::warn!(
                            "audio fetch: decrypt/verification failed for part {part_for_worker} \
                             (tamper signal)"
                        );
                        Err("verification".to_string())
                    }
                    Err(e) => Err(format!("error:{e}")),
                };
                let fetched = matches!(terminal, Ok(yapstack_sync::audio::FetchResult::Fetched));
                if fetched {
                    crate::register_trusted_audio_dir(&app_for_worker, &cache_dir_for_worker);
                }
                slot_for_worker.finish(terminal);
                if fetched {
                    // Fetched-slot cleanup (bounded-leak fix): the cache file is fully
                    // persisted BEFORE `Fetched` is returned, so once the slot is gone every
                    // later prepare short-circuits on the cache hit (no re-download) and a
                    // still-held Arc keeps serving Ready from its outcome. Removing here —
                    // after finish, before task_finished — is the race-free point: the slot
                    // stays `is_active` through the whole download+decrypt window (so
                    // cache_clear can never touch a partial), and the permit accounting is
                    // untouched (task_finished still runs exactly once below). A concurrent
                    // cache_clear after this removal deletes only the COMPLETE file — a
                    // legitimate clear outcome, never corruption.
                    fetch_registry().remove(&part_for_worker);
                }
                fetch_registry().task_finished();
            });
        if let Err(e) = spawn {
            // Can't run: record the honest error terminal on the slot and free the permit
            // (the starter may have been run from the queue, long after the command call).
            if let Some(slot) = fetch_registry().get(&part_for_starter) {
                slot.finish(Err(format!("error:audio fetch spawn failed: {e}")));
            }
            fetch_registry().task_finished();
        }
    });
    let slot = fetch_registry().submit_with_priority(&part_id, starter, high);
    Ok(slot_to_dto(&part_id, &slot, &cache_path))
}

/// Cancel an in-flight fetch AND clear the part's slot (the user-facing X / retry-reset
/// seam: a subsequent `audio_prepare_part` starts a fresh download). Also purges a queued,
/// not-yet-started entry.
#[tauri::command]
#[specta::specta]
pub fn audio_cancel_part(part_id: String) -> Result<(), String> {
    if let Some(slot) = fetch_registry().get(&part_id) {
        slot.progress.request_cancel();
    }
    fetch_registry().remove(&part_id);
    Ok(())
}

/// Navigate-away semantics (auto-fetch S3.5): drop the part ONLY if it is still waiting in
/// the admission queue; an in-flight download is left to complete into the cache (bounded
/// by the global cap), so reopening the session finds it cached or nearly there. Returns
/// whether a queued entry was dropped.
#[tauri::command]
#[specta::specta]
pub fn audio_release_part(part_id: String) -> Result<bool, String> {
    Ok(fetch_registry().cancel_if_queued(&part_id))
}

/// Fetched-audio cache footprint for the sync panel row ("Fetched audio: N MB — Clear").
#[derive(Debug, Clone, Copy, serde::Serialize, specta::Type)]
pub struct AudioCacheStatsDto {
    pub bytes: u64,
    pub files: u64,
}

/// Total bytes + file count of this device's audio-fetch cache (decrypt temps excluded).
#[tauri::command]
#[specta::specta]
pub fn audio_cache_stats(app: tauri::AppHandle) -> Result<AudioCacheStatsDto, String> {
    let db_path = live_db_path(&app)?;
    let s = yapstack_sync::audio::cache_stats(&fetch_cache_dir(&db_path));
    Ok(AudioCacheStatsDto {
        bytes: s.bytes,
        files: s.files,
    })
}

/// Clear the audio-fetch cache: deletes settled cache files ONLY — never the fetch-tmp of
/// in-flight downloads (a sibling dir this command doesn't touch), never in-cache-dir
/// decrypt temps, and never a file whose part has a live fetch slot (in-flight or
/// unobserved-terminal — the simplest rule that can't corrupt a running fetch). Source
/// audio is untouched by construction (the cache dir only ever holds fetched copies). A copy
/// still to be uploaded, after a switch to another account, stays too.
/// Returns the remaining footprint (what the skips kept).
#[tauri::command]
#[specta::specta]
pub fn audio_cache_clear(app: tauri::AppHandle) -> Result<AudioCacheStatsDto, String> {
    clear_downloads(&live_db_path(&app)?)
}

fn clear_downloads(db_path: &Path) -> Result<AudioCacheStatsDto, String> {
    let cache_dir = fetch_cache_dir(db_path);
    let to_upload =
        yapstack_sync::audio::parts_to_upload(&ad_hoc_conn(db_path)?).map_err(|e| e.to_string())?;
    let _removed = yapstack_sync::audio::cache_clear(&cache_dir, |part| {
        fetch_registry().is_active(part) || to_upload.contains(part)
    });
    let s = yapstack_sync::audio::cache_stats(&cache_dir);
    Ok(AudioCacheStatsDto {
        bytes: s.bytes,
        files: s.files,
    })
}

// --- Relay auth ceremony (CRYPTO_SPEC §3/§6/§7). All key derivation is client-side;
//     the client transmits only auth_key / recovery_auth_key + opaque wrapped blobs +
//     the signed roster. Password / master_key / vault_key / recovery code never leave
//     this process. The vault key is stored in the OS keychain only (§10).

/// Create the account (§3.2 signup). Derives auth+master keys from the password, mints a
/// random vault key and a CSPRNG recovery code, wraps the vault key under BOTH the master
/// key and the recovery key (committing envelopes, §4.2/§6.2), authors the epoch-0 signed
/// roster (§7.5 first-device self-enrollment), and POSTs the verifier inputs + wraps +
/// roster. Returns the one-time recovery code (for forced capture) + this device's
/// fingerprint. NEVER sends the password / master_key / vault_key / recovery code.
#[tauri::command]
#[specta::specta]
pub async fn sync_signup(req: SignupArgs) -> Result<SignupResultDto, String> {
    let server_url = base_url(&req.server_url);

    // §2.3 client stretch → auth/master split.
    let mut salt_enc = [0u8; 16];
    OsRng.fill_bytes(&mut salt_enc);
    let stretch = yapstack_crypto::kdf::client_stretch(req.password.as_bytes(), &salt_enc)
        .map_err(|e| e.to_string())?;
    let (auth_key, master_key_v) = yapstack_crypto::kdf::split_keys(&stretch);
    let master_key: [u8; 32] = master_key_v
        .as_slice()
        .try_into()
        .map_err(|_| "master_key length".to_string())?;

    // §4.1 random vault key.
    let mut vault_key = [0u8; 32];
    OsRng.fill_bytes(&mut vault_key);

    // §6.1 recovery code (160-bit CSPRNG) → wrap key + auth key (§6.2).
    let mut recovery_bytes = [0u8; 20];
    OsRng.fill_bytes(&mut recovery_bytes);
    let (recovery_key, recovery_auth_key) = recovery_key_and_auth(&recovery_bytes);

    // §4.2/§6.2 committing wraps of the vault key.
    let wrapped_pw = wrap_vault_key(&master_key, &vault_key, WRAP_VAULT_PW_DOMAIN)?;
    let wrapped_rec = wrap_vault_key(&recovery_key, &vault_key, WRAP_VAULT_REC_DOMAIN)?;

    // §7.1 device identity (persistent, survives sign-out) + §7.5 first-device self-enrolled
    // roster (counter 0, epoch 0). Sourcing from the identity entry means a re-login on this
    // same install later presents the SAME client_id and is recognised, not re-enrolled.
    let had_account = load_identity()?.is_some();
    let (dev_seed, client_id) = load_or_create_device_identity()?;
    let dev_pub = SigningKey::from_bytes(&dev_seed).verifying_key().to_bytes();
    let dev_pub_b64 = B64.encode(dev_pub);
    let label = device_label();
    let added_at = chrono::Utc::now().to_rfc3339();
    // The server assigns the workspace/tenant id at signup, so it is not known here; the
    // epoch-0 roster is signed with tenant_id=nil and re-anchored to the real tenant when
    // an existing device first re-signs (approval, §7.5). Client verification checks the
    // Ed25519 signature + §7.4 counter, not tenant equality, so this is sound for v1.
    let roster = SignedRoster {
        version: 1,
        tenant_id: Uuid::nil(),
        vault_key_epoch: 0,
        counter: 0,
        devices: vec![RosterDeviceEntry {
            client_id,
            ed25519_pub: dev_pub_b64.clone(),
            label: label.clone(),
            added_at,
        }],
    };
    let (device_list_value, signature_b64, roster_fp) =
        sign_roster_for_upload(&roster, &vault_key)?;

    let body = SignupRequest {
        email: req.email.clone(),
        auth_key: B64.encode(auth_key),
        recovery_auth_key: B64.encode(recovery_auth_key),
        salt_enc: B64.encode(salt_enc),
        wrapped_vault_key_password: B64.encode(&wrapped_pw),
        wrapped_vault_key_recovery: B64.encode(&wrapped_rec),
        device_list: RosterEnvelope {
            device_list: device_list_value,
            signature: signature_b64,
            counter: 0,
            vault_key_epoch: 0,
            client_id,
            ed25519_pub: dev_pub_b64,
            label,
            platform: std::env::consts::OS.to_string(),
        },
    };

    let url = format!("{server_url}/auth/signup");
    let tokens: TokenResponse = send_json(reqwest::Client::new().post(&url).json(&body))
        .await
        .map_err(|e| explain_second_account(e, true, had_account))?;

    let device_fingerprint = sha256_fingerprint(&dev_pub);
    let session = Session {
        server_url,
        email: req.email,
        vault_key_b64: B64.encode(vault_key),
        epoch: 0,
        tenant_id: tokens.tenant_id,
        bearer: tokens.access_token,
        refresh_token: Some(tokens.refresh_token),
        device_fingerprint: Some(device_fingerprint.clone()),
        sync_enabled: false,
        client_id,
        device_sk_b64: B64.encode(dev_seed),
        salt_enc_b64: Some(B64.encode(salt_enc)),
        roster_counter: 0,
        roster_fingerprint: Some(roster_fp),
    };
    store_session(&session)?;
    // A new account: its anchor replaces any that this address and email had before.
    replace_account_anchor(&session, &roster)?;
    if let Err(e) = recovery_code::forget_recovery_code_notices(&session.server_url, &session.email)
    {
        tracing::warn!("recovery code: couldn't clear an earlier account's records: {e}");
    }
    // A staged pairing doesn't survive a new account (CRYPTO_SPEC §15.4).
    drop_staged_for_sign_in();
    // The account password was typed here: save the enrolled set (CRYPTO_SPEC PD1).
    pairing_check::save_enrolled_set();

    // The recovery code is displayed once and never persisted (§6.1). base32, ungrouped;
    // the UI groups it 8×4.
    Ok(SignupResultDto {
        recovery_code: data_encoding::BASE32_NOPAD.encode(&recovery_bytes),
        device_fingerprint,
    })
}

/// Round 1 of two-round login (§3.2): fetch `salt_enc`, run the §3.2-C3 known-device
/// salt-mismatch check (a changed salt for an established account = hostile-relay signal),
/// and cache the round-1 state for `sync_login_finish`.
#[tauri::command]
#[specta::specta]
pub async fn sync_login_begin(
    server_url: String,
    email: String,
) -> Result<LoginBeginResultDto, String> {
    let server_url = base_url(&server_url);
    let url = format!("{server_url}/auth/login/begin");
    let resp: LoginBeginResponse =
        send_json(reqwest::Client::new().post(&url).json(&LoginBeginRequest {
            email: email.clone(),
        }))
        .await?;
    let served_salt = B64
        .decode(resp.salt_enc.as_bytes())
        .map_err(|_| "relay salt_enc: invalid base64".to_string())?;

    // §3.2-C3: on a known device, a changed salt is a tamper/downgrade signal. Item 1: read the
    // baseline salt from the PER-ACCOUNT ANCHOR (survives sign-out) first, falling back to the
    // live session — so a routine sign-out no longer reverts a known device to silent TOFU.
    let salt_mismatch = salt_is_unexpected(&server_url, &email, &served_salt)?;

    // A10: the relay MUST issue a nonce. Fail closed — a relay (or a relay-in-the-middle)
    // that omits it would otherwise silently downgrade this sign-in to a device-less token
    // that can never sync. There are no pre-A10 relays to stay compatible with.
    let nonce = decode_login_nonce(resp.nonce.as_deref())?;
    *pending_login_cell()
        .lock()
        .map_err(|_| "login state lock".to_string())? = Some(PendingLogin {
        server_url,
        email,
        salt_enc: served_salt,
        nonce,
        issued_at: Instant::now(),
    });
    Ok(LoginBeginResultDto { salt_mismatch })
}

/// Round 2 of login (§3.2): derive `auth_key`, present this device's Ed25519 pubkey +
/// client_id (so an unknown device enrolls PENDING, §7.5 step 1), authenticate, unwrap the
/// vault key, VERIFY the served roster signature (§7.5 step 2), and store the session. A
/// device not yet in the roster is PENDING and surfaces as such (needs approval).
#[tauri::command]
#[specta::specta]
pub async fn sync_login_finish(password: String) -> Result<SyncStatusDto, String> {
    let pending = pending_login_cell()
        .lock()
        .map_err(|_| "login state lock".to_string())?
        .clone()
        .ok_or_else(|| "Call login_begin first.".to_string())?;

    let stretch = yapstack_crypto::kdf::client_stretch(password.as_bytes(), &pending.salt_enc)
        .map_err(|e| e.to_string())?;
    let (auth_key, master_key_v) = yapstack_crypto::kdf::split_keys(&stretch);
    let master_key: [u8; 32] = master_key_v
        .as_slice()
        .try_into()
        .map_err(|_| "master_key length".to_string())?;

    let (dev_seed, client_id) = load_or_create_device_identity()?;
    let dev_pub = SigningKey::from_bytes(&dev_seed).verifying_key().to_bytes();

    // A10 proof of possession over the login/begin nonce (device key, never the vault key).
    // A nonce older than ~4 min (the user paused on the password field) is refreshed
    // transparently — re-running begin with the C3 salt check against the salt we already
    // stretched under — and a 401 is retried once the same way before it is attributed to
    // the password. A wrong password never consumes the nonce (verifier fails first).
    let url = format!("{}/auth/login/finish", pending.server_url);
    let auth_key_b64 = B64.encode(auth_key);
    let mut nonce = pending.nonce.clone();
    if pending.issued_at.elapsed() > LOGIN_NONCE_MAX_AGE {
        nonce = refresh_login_nonce(&pending).await?;
    }
    let mut attempts = 0;
    let resp: LoginFinishResponse = loop {
        attempts += 1;
        let (nonce_b64, proof_b64) =
            login_pop(&nonce, &dev_seed, client_id, &dev_pub, &pending.email);
        let sent = reqwest::Client::new()
            .post(&url)
            .json(&LoginFinishRequest {
                email: pending.email.clone(),
                auth_key: auth_key_b64.clone(),
                client_id: Some(client_id),
                ed25519_pub: Some(B64.encode(dev_pub)),
                label: Some(device_label()),
                platform: Some(std::env::consts::OS.to_string()),
                nonce: nonce_b64,
                proof: proof_b64,
            })
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = sent.status();
        if status == reqwest::StatusCode::UNAUTHORIZED && attempts < 2 {
            nonce = refresh_login_nonce(&pending).await?;
            continue;
        }
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err("That password is wrong.".to_string());
        }
        if !status.is_success() {
            let body = sent.text().await.unwrap_or_default();
            let error = format!("relay error {}: {}", status.as_u16(), body.trim());
            return Err(explain_second_account(error, false, true));
        }
        break sent.json().await.map_err(|e| e.to_string())?;
    };

    let wrapped_pw = B64
        .decode(resp.wrapped_vault_key_password.as_bytes())
        .map_err(|_| "wrapped_vault_key_password: invalid base64".to_string())?;
    let vault_key = unwrap_vault_key(&master_key, &wrapped_pw, WRAP_VAULT_PW_DOMAIN)?;

    // §7.5 step 2: verify the roster with the vault-derived key we just unwrapped.
    let (roster, roster_fp) = verify_roster_signed(
        resp.device_list.as_ref(),
        resp.signature.as_deref(),
        &vault_key,
    )?;
    let first_list = check_roster_names_account(&roster, resp.tenant_id)?;
    let (epoch, counter) = (roster.vault_key_epoch, roster.counter);
    let this_active = roster.devices.iter().any(|d| d.client_id == client_id);

    let served_salt = B64
        .decode(resp.salt_enc.as_bytes())
        .map_err(|_| "relay salt_enc: invalid base64".to_string())?;
    let device_fingerprint = sha256_fingerprint(&dev_pub);
    let session = Session {
        server_url: pending.server_url,
        email: pending.email,
        vault_key_b64: B64.encode(vault_key),
        epoch,
        tenant_id: resp.tenant_id,
        bearer: resp.access_token,
        refresh_token: Some(resp.refresh_token),
        device_fingerprint: Some(device_fingerprint),
        // A newly-enrolled device is PENDING (not yet a roster member) and must not run
        // the drain until approved; keep sync disabled until this device is active.
        sync_enabled: keeps_sync_on(
            load_session()?.as_ref(),
            resp.tenant_id,
            client_id,
            this_active,
        ),
        client_id,
        device_sk_b64: B64.encode(dev_seed),
        salt_enc_b64: Some(B64.encode(served_salt)),
        roster_counter: counter as i64,
        roster_fingerprint: Some(roster_fp),
    };
    // Compared with what this install saved for the account, and saved with its anchor.
    store_signed_in(&session, &roster, first_list)?;
    Ok(build_status_dto(&session).await)
}

/// Recover access with the base32 recovery code (§6.2) when the password is lost:
/// authenticate via `recovery_auth_key`, receive `wrapped_vault_key_recovery`, unwrap the
/// vault key with the recovery key, verify the roster, and store the session (vault key →
/// keychain). The raw recovery code and recovery key never leave this process.
#[tauri::command]
#[specta::specta]
pub async fn sync_recover(
    server_url: String,
    email: String,
    recovery_code: String,
) -> Result<SyncStatusDto, String> {
    let server_url = base_url(&server_url);
    let normalized: String = recovery_code
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(char::to_uppercase)
        .collect();
    let decoded = data_encoding::BASE32_NOPAD
        .decode(normalized.as_bytes())
        .map_err(|_| "recovery code: not valid base32".to_string())?;
    let recovery_bytes: [u8; 20] = decoded
        .as_slice()
        .try_into()
        .map_err(|_| "recovery code: expected 160 bits".to_string())?;
    let (recovery_key, recovery_auth_key) = recovery_key_and_auth(&recovery_bytes);

    // A7: present this device's identity so the relay enrols it (pending + a one-shot
    // recovery grant) and binds `client_id` into the tokens — the recovery code proves we
    // hold the vault key, so this device may admit itself to the roster below.
    let (dev_seed, client_id) = load_or_create_device_identity()?;
    let dev_pub = SigningKey::from_bytes(&dev_seed).verifying_key().to_bytes();

    // A10: fetch a fresh nonce (login/begin also serves the salt, unused here) and prove
    // possession of this device's key; a relay that issues no nonce is refused (A10).
    let begin_url = format!("{server_url}/auth/login/begin");
    let begin: LoginBeginResponse = send_json(reqwest::Client::new().post(&begin_url).json(
        &LoginBeginRequest {
            email: email.clone(),
        },
    ))
    .await?;
    let nonce_bytes = decode_login_nonce(begin.nonce.as_deref())?;
    let (nonce_b64, proof_b64) = login_pop(&nonce_bytes, &dev_seed, client_id, &dev_pub, &email);
    let url = format!("{server_url}/auth/recover");
    let resp: RecoverResponse =
        send_json(reqwest::Client::new().post(&url).json(&RecoverRequest {
            email: email.clone(),
            recovery_auth_key: B64.encode(recovery_auth_key),
            client_id: Some(client_id),
            ed25519_pub: Some(B64.encode(dev_pub)),
            label: Some(device_label()),
            platform: Some(std::env::consts::OS.to_string()),
            nonce: nonce_b64,
            proof: proof_b64,
        }))
        .await
        .map_err(|e| explain_second_account(e, false, true))?;

    let wrapped_rec = B64
        .decode(resp.wrapped_vault_key_recovery.as_bytes())
        .map_err(|_| "wrapped_vault_key_recovery: invalid base64".to_string())?;
    let vault_key = unwrap_vault_key(&recovery_key, &wrapped_rec, WRAP_VAULT_REC_DOMAIN)?;
    let (prev_roster, prev_fp) = verify_roster_signed(
        resp.device_list.as_ref(),
        resp.signature.as_deref(),
        &vault_key,
    )?;
    let first_list = check_roster_names_account(&prev_roster, resp.tenant_id)?;
    let epoch = prev_roster.vault_key_epoch;
    let already_member = prev_roster.devices.iter().any(|d| d.client_id == client_id);

    let served_salt = B64
        .decode(resp.salt_enc.as_bytes())
        .map_err(|_| "relay salt_enc: invalid base64".to_string())?;
    let mut session = Session {
        server_url,
        email,
        vault_key_b64: B64.encode(vault_key),
        epoch,
        tenant_id: resp.tenant_id,
        bearer: resp.access_token,
        refresh_token: Some(resp.refresh_token),
        device_fingerprint: Some(sha256_fingerprint(&dev_pub)),
        sync_enabled: keeps_sync_on(
            load_session()?.as_ref(),
            resp.tenant_id,
            client_id,
            already_member,
        ),
        client_id,
        device_sk_b64: B64.encode(dev_seed),
        salt_enc_b64: Some(B64.encode(served_salt)),
        roster_counter: prev_roster.counter as i64,
        roster_fingerprint: Some(prev_fp),
    };

    // The session is stored FIRST: the recovery sign-in itself succeeded, so even if the
    // self-admission below cannot complete (an older relay that enrols nothing, a
    // concurrent approval) the user is signed in and the honest state shows — pending
    // (wizard approval step) or "not enrolled" (`sync_enable`).
    store_signed_in(&session, &prev_roster, first_list)?;

    // A7 recovery re-bootstrap: if this device is not a roster member, admit it ourselves.
    // The verified membership is carried forward verbatim (no eviction), this device is
    // appended, the counter advances by exactly one at the SAME epoch, and the roster is
    // signed with the vault-derived key we just unwrapped. The relay accepts this single
    // upload from a still-pending caller only because the recovery login set its one-shot
    // grant; the security code changes, and any surviving device sees an ordinary
    // counter advance. A 409 means a concurrent approval moved the counter: surface it
    // (the user can simply sign in again with the code) rather than skipping ahead.
    // An older relay ignores the identity fields and enrols nothing; `GET /devices` then
    // lacks this device, and we skip the upload it would refuse. A device that is already
    // a roster member has nothing to admit and never consults the index.
    let enrolled_here = if already_member {
        false
    } else {
        http_get_devices(&session)
            .await?
            .devices
            .iter()
            .any(|d| d.client_id == client_id)
    };
    if !already_member && !enrolled_here {
        tracing::warn!(
            "sync recover: relay did not enrol this device (older relay?) — signed in, \
             cannot self-admit; another device must approve it"
        );
    }
    if !already_member && enrolled_here {
        let mut entries = prev_roster.devices.clone();
        entries.push(RosterDeviceEntry {
            client_id,
            ed25519_pub: B64.encode(dev_pub),
            label: device_label(),
            added_at: chrono::Utc::now().to_rfc3339(),
        });
        let active_ids: Vec<Uuid> = entries.iter().map(|e| e.client_id).collect();
        let new_counter = prev_roster.counter as i64 + 1;
        let roster = SignedRoster {
            version: 1,
            tenant_id: resp.tenant_id,
            vault_key_epoch: epoch,
            counter: new_counter as u64,
            devices: entries,
        };
        let (device_list_value, signature_b64, roster_fp) =
            sign_roster_for_upload(&roster, &vault_key)?;
        let put = http_put_roster(
            &session,
            &RosterUploadRequest {
                device_list: device_list_value,
                signature: signature_b64,
                counter: new_counter,
                vault_key_epoch: epoch as i64,
                active_devices: active_ids,
                revoked_devices: Vec::new(),
                current_auth_key: None,
            },
        )
        .await;
        match put {
            Ok(RosterPutOutcome::Ok(_)) => {
                save_uploaded_list(&mut session, &roster, &roster_fp)?;
            }
            Ok(RosterPutOutcome::Conflict) => {
                return Err(
                    "Another device changed the device list while this one was recovering. \
                     Enter the recovery code again to retry."
                        .to_string(),
                );
            }
            // No grant for this device: it was REMOVED from the account (re-enrolled pending,
            // must be approved again) or the relay is older. Signed in, not self-admitted —
            // the status shows pending and the wizard's approval step takes over.
            Err(e) if e.starts_with("relay error 403") => {
                tracing::warn!(
                    "sync recover: relay refused self-admission ({e}); waiting for approval"
                );
            }
            Err(e) => return Err(e),
        }
    }

    Ok(build_status_dto(&session).await)
}

/// Change the account password (CRYPTO_SPEC §4.3 as amended by A9). Re-derives the
/// auth/master split from the NEW password under the account's EXISTING `salt_enc` (so
/// every known device's C3 salt baseline stays valid), re-wraps the vault key under the
/// new master key, and uploads the new second-hash input + wrap. `current_password` is
/// required for re-authentication except within 15 minutes of a recovery-code sign-in
/// (the forgotten-password case). Nothing changes locally: the salt, vault key and
/// tokens are all unchanged. NEVER sends the password / master_key / vault_key.
#[tauri::command]
#[specta::specta]
pub async fn sync_change_password(
    current_password: Option<String>,
    new_password: String,
) -> Result<(), String> {
    let session = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    let salt_b64 = session
        .salt_enc_b64
        .clone()
        .ok_or_else(|| "Sign in again first.".to_string())?;
    let salt_enc = B64
        .decode(salt_b64.as_bytes())
        .map_err(|_| "corrupt cached salt".to_string())?;
    let vault_key = session.vault_key()?;

    let stretch = yapstack_crypto::kdf::client_stretch(new_password.as_bytes(), &salt_enc)
        .map_err(|e| e.to_string())?;
    let (auth_key, master_key_v) = yapstack_crypto::kdf::split_keys(&stretch);
    let master_key: [u8; 32] = master_key_v
        .as_slice()
        .try_into()
        .map_err(|_| "master_key length".to_string())?;
    let wrapped_pw = wrap_vault_key(&master_key, &vault_key, WRAP_VAULT_PW_DOMAIN)?;

    let current_auth_key = match current_password {
        Some(cur) => {
            let s = yapstack_crypto::kdf::client_stretch(cur.as_bytes(), &salt_enc)
                .map_err(|e| e.to_string())?;
            let (cur_auth, _) = yapstack_crypto::kdf::split_keys(&s);
            Some(B64.encode(cur_auth))
        }
        None => None,
    };

    let url = format!("{}/auth/password", base_url(&session.server_url));
    let body = ChangePasswordRequest {
        current_auth_key: current_auth_key.clone(),
        auth_key: B64.encode(auth_key),
        wrapped_vault_key_password: B64.encode(&wrapped_pw),
    };
    let send = |bearer: String| {
        let url = url.clone();
        let body = body.clone();
        async move {
            reqwest::Client::new()
                .put(&url)
                .bearer_auth(bearer)
                .json(&body)
                .send()
                .await
                .map_err(|e| e.to_string())
        }
    };
    let mut resp = send(session.bearer.clone()).await?;
    // A 401 may be a STALE BEARER (the wizard runs before any drain exists to rotate it;
    // the Account row may sit idle past the access TTL): refresh once and retry, so the
    // residual 401 below can honestly be attributed to the credential, not the token.
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        if let Ok(fresh) = refresh_access_token().await {
            resp = send(fresh).await?;
        }
    }
    let status = resp.status();
    match status {
        reqwest::StatusCode::UNAUTHORIZED if current_auth_key.is_some() => {
            Err("The current password is wrong.".to_string())
        }
        reqwest::StatusCode::UNAUTHORIZED => Err(
            "The 15-minute window after a recovery sign-in has passed. Sign in with your \
             recovery code again to set a new password, or enter your current password."
                .to_string(),
        ),
        reqwest::StatusCode::FORBIDDEN => Err(
            "This device isn't approved yet. Approve it from another device, then change \
             the password from Settings → Sync."
                .to_string(),
        ),
        s if !s.is_success() => {
            let body = resp.text().await.unwrap_or_default();
            Err(format!("relay error {}: {}", s.as_u16(), body.trim()))
        }
        _ => Ok(()),
    }
}

/// Approve a pending device (§7.5 step 3/4). The human has already compared the
/// fingerprint OUT-OF-BAND in the UI (DeviceApprovalDialog); this existing active device
/// re-verifies the fingerprint matches a real pending device, adds it to the roster,
/// bumps the monotonic counter, re-signs with the vault-derived roster key, and uploads.
#[tauri::command]
#[specta::specta]
pub async fn sync_approve_device(fingerprint: String) -> Result<SyncStatusDto, String> {
    let mut session = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    let vault_key = session.vault_key()?;

    // Re-anchor from the AUTHORITATIVE roster before signing (ends the cached-counter
    // 409-lock): fetch + verify the current signed roster, then base the new counter on
    // its VERIFIED counter, and carry its VERIFIED membership forward. A single bounded
    // retry covers a concurrent approval that advanced the counter between our GET and PUT.
    let mut attempts = 0;
    loop {
        attempts += 1;

        // (a) GET + (b) verify + ratchet-and-persist (`reanchor_roster`). The counter we
        // build on is the SIGNATURE-BOUND one — never the relay's plaintext column.
        let prev_roster = reanchor_roster(&mut session, &vault_key).await?;
        let verified_counter = prev_roster.counter;

        // (c) GET /devices ONLY to discover the pending target by its out-of-band-verified
        // fingerprint (§7.5 step 4) — never as the membership source.
        let devices = http_get_devices(&session).await?;
        let target = devices
            .devices
            .iter()
            .find(|d| {
                d.status == "pending"
                    && B64
                        .decode(d.ed25519_pub.as_bytes())
                        .map(|pk| sha256_fingerprint(&pk) == fingerprint)
                        .unwrap_or(false)
            })
            .ok_or_else(|| {
                "That device's request is gone. It may have been approved or cancelled.".to_string()
            })?;

        // Membership = verified previous roster carried forward + the verified target,
        // hard-failing on any relay-reported key substitution for an existing member (f).
        let entries = build_roster_membership(&prev_roster.devices, &devices.devices, target)?;
        let active_ids: Vec<Uuid> = entries.iter().map(|e| e.client_id).collect();

        // (d) new counter = verified (signature-bound) counter + 1.
        let new_counter = verified_counter as i64 + 1;
        let roster = SignedRoster {
            version: 1,
            tenant_id: session.tenant_id,
            vault_key_epoch: session.epoch,
            counter: new_counter as u64,
            devices: entries,
        };
        let (device_list_value, signature_b64, roster_fp) =
            sign_roster_for_upload(&roster, &vault_key)?;

        let outcome = http_put_roster(
            &session,
            &RosterUploadRequest {
                device_list: device_list_value,
                signature: signature_b64,
                counter: new_counter,
                vault_key_epoch: session.epoch as i64,
                active_devices: active_ids,
                revoked_devices: Vec::new(),
                current_auth_key: None,
            },
        )
        .await?;

        match outcome {
            RosterPutOutcome::Ok(_resp) => {
                // Save the counter this device signed (verified_counter + 1), never the relay's
                // echoed `resp.counter`, and never below what is saved by then.
                save_uploaded_list(&mut session, &roster, &roster_fp)?;
                break;
            }
            // (e) A concurrent approval advanced the counter after our re-anchor. Retry
            // ONCE — re-fetch/verify/rebuild — then give up (bounded, no spin).
            RosterPutOutcome::Conflict if attempts < 2 => continue,
            RosterPutOutcome::Conflict => {
                return Err(
                    "roster upload kept losing to a concurrent approval — please try again".into(),
                )
            }
        }
    }

    Ok(build_status_dto(&session).await)
}

#[cfg(test)]
#[path = "sync_device_list_tests.rs"]
mod device_list_tests;

#[cfg(test)]
#[path = "sync_pairing_tests.rs"]
mod pairing_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn anchor_account_name_is_lowercase_sha256_hex() {
        // sha256("https://relay.example.com\0alice@example.com"), lowercase hex, 64 chars.
        let expected =
            "account-anchor-v1:e7fa988bb460213ac1e338eaf4989e8f5629b6cfaedcee98cc83e0508954bea2";
        assert_eq!(
            super::anchor_account_name("https://relay.example.com", "alice@example.com"),
            expected
        );
        assert_eq!(
            super::anchor_account_name("HTTPS://Relay.Example.com/", "Alice@Example.com"),
            expected
        );
    }

    #[test]
    fn cred_blob_round_trips_and_ignores_odd_trailing_byte() {
        let blob = super::cred_encode_blob("héllo");
        assert_eq!(super::cred_decode_blob(&blob), "héllo");
        let mut odd = blob.clone();
        odd.push(0x41);
        assert_eq!(super::cred_decode_blob(&odd), "héllo");
    }

    use super::*;

    /// The signed-in session is one slot for the whole process, and so are the lanes. Tests
    /// that fill the slot or run the lanes hold this.
    pub(super) static SESSION_SLOT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[test]
    fn applied_event_emitted_only_when_peer_rows_merged() {
        // Item 2 (R6): the drain fires `sync://applied` iff `applied > 0`. A clean/idle cycle
        // and a pure quarantine/replay cycle (no currently-visible rows changed) do NOT.
        let idle = outbox::DrainReport::default();
        assert!(
            applied_event_for(&idle).is_none(),
            "idle cycle emits nothing"
        );

        let quarantine_only = outbox::DrainReport {
            applied: 0,
            quarantined: 3,
            replayed: 2,
            ..Default::default()
        };
        assert!(
            applied_event_for(&quarantine_only).is_none(),
            "a quarantine/replay-only cycle changes no visible rows → no refresh"
        );

        let merged = outbox::DrainReport {
            applied: 5,
            quarantined: 1,
            replayed: 2,
            ..Default::default()
        };
        assert_eq!(
            applied_event_for(&merged),
            Some(SyncAppliedEvent {
                applied: 5,
                quarantined: 1,
                replayed: 2,
            }),
            "a merge of peer rows carries the counts to the frontend"
        );
        assert_eq!(SYNC_APPLIED_EVENT, "sync://applied");
    }

    #[test]
    fn a_capability_hold_never_hides_the_other_directions_error() {
        use yapstack_sync::SyncError;
        let blocked = || SyncError::CapabilityBlocked {
            level: 1,
            blockers: vec![],
        };
        let update = || SyncError::UpdateRequired {
            level: 1,
            required: 2,
            requested: 2,
        };
        // Push held by the capability gate, pull failing for an unrelated reason: the pull
        // error is what lane status must show.
        let r = outbox::DrainReport {
            push_error: Some(blocked()),
            pull_error: Some(SyncError::Transport("HTTP 403 forbidden".into())),
            ..Default::default()
        };
        assert_eq!(
            reportable_error(&r).unwrap().to_string(),
            "transport error: HTTP 403 forbidden"
        );
        // Pull refused for an update, push hitting a quota: the push error still shows.
        let r = outbox::DrainReport {
            push_error: Some(SyncError::Transport("quota exceeded".into())),
            pull_error: Some(update()),
            ..Default::default()
        };
        assert_eq!(
            reportable_error(&r).unwrap().to_string(),
            "transport error: quota exceeded"
        );
        // Only capability errors: nothing generic to show; the notice covers both.
        let r = outbox::DrainReport {
            push_error: Some(blocked()),
            pull_error: Some(update()),
            ..Default::default()
        };
        assert!(reportable_error(&r).is_none());
    }

    #[test]
    fn advisory_refresh_is_throttled_across_a_burst_of_wakes() {
        let t0 = Instant::now();
        let mut throttle = AdvisoryThrottle::default();
        assert!(throttle.should_fetch(t0, true), "the first cycle fetches");
        // A burst of SSE wakes and local-write kicks: no further fetch.
        for i in 1..200u64 {
            assert!(
                !throttle.should_fetch(t0 + Duration::from_millis(i * 50), true),
                "wake {i} must not refetch"
            );
        }
        // Losing and regaining the relay is a transition: refetch once on each.
        assert!(throttle.should_fetch(t0 + Duration::from_secs(20), false));
        assert!(!throttle.should_fetch(t0 + Duration::from_secs(25), false));
        assert!(
            throttle.should_fetch(t0 + Duration::from_secs(30), true),
            "reconnect"
        );
        assert!(!throttle.should_fetch(t0 + Duration::from_secs(35), true));
        // Otherwise at most every ADVISORY_REFRESH_INTERVAL.
        assert!(!throttle.should_fetch(t0 + ADVISORY_REFRESH_INTERVAL, true));
        assert!(throttle.should_fetch(
            t0 + Duration::from_secs(30) + ADVISORY_REFRESH_INTERVAL,
            true
        ));
    }

    #[test]
    fn a_slow_relay_never_blocks_the_drain_cycle() {
        // A relay that accepts the connection and never answers. Starting the refresh must
        // return at once (the fetch runs on the drain runtime only while the drain is already
        // waiting), so the first-cycle latch and the stop check are never delayed by it.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hold = std::thread::spawn(move || {
            let conn = listener.accept();
            std::thread::sleep(Duration::from_millis(500));
            drop(conn);
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut refresher =
            AdvisoryRefresher::new(reqwest::Client::new(), format!("http://{addr}"));
        let t = Instant::now();
        assert!(
            refresher.tick(&rt, Instant::now(), true).is_none(),
            "nothing finished yet"
        );
        assert!(
            t.elapsed() < Duration::from_millis(100),
            "starting the refresh must not wait on the relay ({:?})",
            t.elapsed()
        );
        // Still in flight: the next cycle neither waits nor starts a second fetch.
        let t = Instant::now();
        assert!(refresher.tick(&rt, Instant::now(), true).is_none());
        assert!(t.elapsed() < Duration::from_millis(100));
        // Once the drain's idle wait drives the runtime, the fetch resolves (here as an error,
        // the relay hung up) and the next tick hands it over.
        rt.block_on(async { tokio::time::sleep(Duration::from_millis(800)).await });
        assert!(matches!(
            refresher.tick(&rt, Instant::now(), true),
            Some(Err(_))
        ));
        hold.join().unwrap();
    }

    #[test]
    fn a_cleared_advisory_minimum_stays_cleared_across_a_restart() {
        let dir = std::env::temp_dir().join(format!("ys-adv-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("meta.db");
        let ws = Uuid::from_u128(5);
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            let mut last = None;
            apply_min_client_version(&conn, ws, &mut last, Ok(Some("1.0.0-alpha.12".into())));
            assert_eq!(last.as_deref(), Some("1.0.0-alpha.12"));
            // The relay stops publishing a minimum: cleared in memory AND on disk.
            apply_min_client_version(&conn, ws, &mut last, Ok(None));
            assert_eq!(last, None);
            // A failed fetch changes nothing.
            apply_min_client_version(&conn, ws, &mut last, Err("down".into()));
            assert_eq!(last, None);
        }
        let conn = rusqlite::Connection::open(&path).unwrap();
        assert_eq!(
            yapstack_sync::state::relay_min_client_version(&conn, ws).unwrap(),
            None,
            "the clear survives a restart"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persisted_levels_seed_the_nudge_at_drain_start() {
        use yapstack_common::sync::SyncCapabilityLevels;
        let l = |requested| SyncCapabilityLevels {
            required_sync_capability: 0,
            requested_sync_capability: requested,
        };
        assert_eq!(seeded_capability_notice(None, 1), CapabilityNotice::None);
        assert_eq!(
            seeded_capability_notice(Some(l(1)), 1),
            CapabilityNotice::None
        );
        assert_eq!(
            seeded_capability_notice(Some(l(2)), 1),
            CapabilityNotice::AnotherDeviceNeedsUpdate
        );
    }

    #[test]
    fn advisory_refresh_keeps_the_last_seen_minimum_when_the_relay_is_unreachable() {
        let last = Some("1.0.0-alpha.12".to_string());
        assert_eq!(
            refreshed_min_client_version(Ok(Some("1.0.0".into())), last.clone()),
            Some("1.0.0".to_string())
        );
        assert_eq!(
            refreshed_min_client_version(Ok(None), last.clone()),
            None,
            "a relay that publishes no minimum clears it"
        );
        assert_eq!(
            refreshed_min_client_version(Err("connection refused".into()), last.clone()),
            last,
            "an unreachable relay keeps the last-seen value"
        );
        assert!(advisory_for("1.0.0-alpha.11", last.as_deref()).is_some());
        assert!(advisory_for("1.0.0-alpha.12", last.as_deref()).is_none());
        assert!(advisory_for("1.0.0-alpha.11", None).is_none());
    }

    #[test]
    fn capability_notice_ranks_refusal_then_held_push_then_nudge() {
        use yapstack_common::sync::{CapabilityBlocker, SyncCapabilityLevels};
        use yapstack_sync::SyncError;
        let levels = |required, requested| {
            Some(SyncCapabilityLevels {
                required_sync_capability: required,
                requested_sync_capability: requested,
            })
        };
        let blocker = CapabilityBlocker {
            client_id: Uuid::from_u128(9),
            label: "old laptop".into(),
            platform: "windows".into(),
            sync_capability: 0,
            capability_seen_at: "2026-10-30T00:00:00+00:00".into(),
        };

        // A refused pull wins over everything.
        let r = outbox::DrainReport {
            pull_error: Some(SyncError::UpdateRequired {
                level: 1,
                required: 2,
                requested: 2,
            }),
            push_error: Some(SyncError::CapabilityBlocked {
                level: 2,
                blockers: vec![blocker.clone()],
            }),
            ..Default::default()
        };
        assert_eq!(
            capability_notice(&r, CapabilityNotice::None, 1),
            CapabilityNotice::UpdateRequired
        );

        // A held push names its blockers; pull still ran.
        let r = outbox::DrainReport {
            push_error: Some(SyncError::CapabilityBlocked {
                level: 2,
                blockers: vec![blocker.clone()],
            }),
            relay_capability: levels(1, 2),
            ..Default::default()
        };
        assert_eq!(
            capability_notice(&r, CapabilityNotice::None, 1),
            CapabilityNotice::WaitingFor {
                level: 2,
                blockers: vec![blocker]
            }
        );

        // Below `requested`: the nudge. It survives a cycle whose pull returned nothing,
        // and clears once the relay reports nothing above this build.
        let r = outbox::DrainReport {
            relay_capability: levels(0, 2),
            ..Default::default()
        };
        let nudge = capability_notice(&r, CapabilityNotice::None, 1);
        assert_eq!(nudge, CapabilityNotice::AnotherDeviceNeedsUpdate);
        let silent = outbox::DrainReport::default();
        assert_eq!(capability_notice(&silent, nudge.clone(), 1), nudge);
        let r = outbox::DrainReport {
            relay_capability: levels(1, 1),
            ..Default::default()
        };
        assert_eq!(capability_notice(&r, nudge, 1), CapabilityNotice::None);
    }

    #[test]
    fn requested_capability_resets_are_applied_once() {
        use yapstack_sync::state::{self, RaiseRefusal, RefusedRaise};
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let now = 1_000_000;
        let blocked = RefusedRaise {
            level: 1,
            refusal: RaiseRefusal::Blocked(vec![]),
        };
        let held = |conn: &rusqlite::Connection| state::raise_backoff(conn, now + 1).unwrap();
        // A local instance, so no other test can touch these flags.
        let resets = CapabilityResets::new();

        state::record_refused_raise(&conn, &blocked, now).unwrap();
        resets.apply(&conn);
        assert!(
            held(&conn).is_some(),
            "nothing requested: the backoff stands"
        );
        resets.request_raise_backoff_reset();
        resets.apply(&conn);
        assert!(held(&conn).is_none());
        state::record_refused_raise(&conn, &blocked, now).unwrap();
        resets.apply(&conn);
        assert!(held(&conn).is_some(), "a reset is taken once");
    }

    #[test]
    fn an_sse_wake_alone_requests_no_capability_reset() {
        // O3 as amended: only the relay's levels, the roster and a local removal reset the
        // backoff. Removing a device does, and the command tests that remove one hold the
        // session slot, so with it held and the flag cleared any pending flag came from the wakes.
        let _slot = SESSION_SLOT.blocking_lock();
        CAPABILITY_RESETS
            .raise_backoff
            .store(false, Ordering::SeqCst);
        for seq in [i64::MAX, 0, 1] {
            on_sse_wake(seq);
        }
        assert!(!CAPABILITY_RESETS.pending());
    }

    #[test]
    fn the_roster_clears_a_hold_once_every_blocker_updated_or_left() {
        use yapstack_common::auth::DeviceInfo;
        let blocker = |n: u128| yapstack_common::sync::CapabilityBlocker {
            client_id: Uuid::from_u128(n),
            label: "old".into(),
            platform: "windows".into(),
            sync_capability: 0,
            capability_seen_at: "2026-10-30T00:00:00+00:00".into(),
        };
        let device = |n: u128, status: &str, level: i32| DeviceInfo {
            client_id: Uuid::from_u128(n),
            ed25519_pub: String::new(),
            label: String::new(),
            platform: String::new(),
            status: status.into(),
            added_at: String::new(),
            sync_capability: level,
            capability_seen_at: None,
            declined: false,
            request_id: None,
        };
        let notice = CapabilityNotice::WaitingFor {
            level: 1,
            blockers: vec![blocker(1), blocker(2), blocker(3)],
        };
        let still_blocked = [
            device(1, "active", 1),
            device(2, "revoked", 0),
            device(3, "active", 0),
        ];
        assert!(!roster_clears_capability_blockers(&notice, &still_blocked));
        let cleared = [device(1, "active", 1), device(2, "revoked", 0)];
        assert!(
            roster_clears_capability_blockers(&notice, &cleared),
            "updated, revoked or gone"
        );
        assert!(!roster_clears_capability_blockers(
            &CapabilityNotice::RelayNeedsUpdate,
            &cleared
        ));
    }

    #[test]
    fn a_relay_without_the_gate_holds_the_push_behind_the_server_update_notice() {
        use yapstack_common::sync::SyncCapabilityLevels;
        use yapstack_sync::SyncError;
        // O2: the relay predates the capability gate. The held push shows its own notice, not
        // "Connection problem", and the pull's error is still reported.
        let r = outbox::DrainReport {
            push_error: Some(SyncError::CapabilityGateMissing { level: 1 }),
            relay_capability: Some(SyncCapabilityLevels::default()),
            ..Default::default()
        };
        assert_eq!(
            capability_notice(&r, CapabilityNotice::None, 1),
            CapabilityNotice::RelayNeedsUpdate
        );
        assert!(reportable_error(&r).is_none());
        let with_pull_error = outbox::DrainReport {
            pull_error: Some(SyncError::Transport("HTTP 403 forbidden".into())),
            ..r
        };
        assert_eq!(
            reportable_error(&with_pull_error).unwrap().to_string(),
            "transport error: HTTP 403 forbidden"
        );
        // A refused pull still wins: only an app update helps then.
        let refused = outbox::DrainReport {
            push_error: Some(SyncError::CapabilityGateMissing { level: 1 }),
            pull_error: Some(SyncError::UpdateRequired {
                level: 1,
                required: 2,
                requested: 2,
            }),
            ..Default::default()
        };
        assert_eq!(
            capability_notice(&refused, CapabilityNotice::None, 1),
            CapabilityNotice::UpdateRequired
        );
        assert_eq!(
            serde_json::to_value(capability_notice_dto(
                CapabilityNotice::RelayNeedsUpdate,
                &Default::default()
            ))
            .unwrap(),
            serde_json::json!({ "kind": "relay-needs-update" })
        );
    }

    #[test]
    fn fail_surface_threshold_gates_a_single_blip_but_surfaces_a_run() {
        // F2 contract: one failed cycle stays QUIET (a transient blip self-heals); the
        // SECOND consecutive failure (== DRAIN_FAIL_SURFACE_THRESHOLD) surfaces; a later
        // clean cycle CLEARS the run so the next single blip is quiet again.
        assert_eq!(DRAIN_FAIL_SURFACE_THRESHOLD, 2, "test assumes threshold 2");
        let mut n: u32 = 0;

        // 1st failure — below threshold, quiet.
        assert_eq!(fail_surface_step(&mut n, true), FailSurface::Quiet);
        assert_eq!(n, 1);
        // 2nd consecutive failure — reaches threshold, surface the verbatim error.
        assert_eq!(fail_surface_step(&mut n, true), FailSurface::Surface);
        assert_eq!(n, 2);
        // 3rd consecutive failure — stays surfaced (still at/over threshold).
        assert_eq!(fail_surface_step(&mut n, true), FailSurface::Surface);
        assert_eq!(n, 3);
        // A clean cycle clears the run.
        assert_eq!(fail_surface_step(&mut n, false), FailSurface::Clear);
        assert_eq!(n, 0);
        // A single blip after recovery is quiet again (no flap).
        assert_eq!(fail_surface_step(&mut n, true), FailSurface::Quiet);
        assert_eq!(n, 1);
    }

    #[test]
    fn a_wait_far_longer_than_the_drain_interval_means_the_computer_slept() {
        let now = 1_000_000_000;
        assert!(!slept_through_wait(0, now), "not waiting");
        assert!(
            !slept_through_wait(now - 5_000, now),
            "an ordinary idle wait"
        );
        assert!(!slept_through_wait(now, now));
        assert!(
            slept_through_wait(now - 8 * 3_600_000, now),
            "a night asleep"
        );
        assert!(
            !slept_through_wait(now + 60_000, now),
            "the clock moved back"
        );
    }

    /// After a wake the status says "catching up" until a pull reaches the relay's tip; a
    /// device idling with everything never leaves "up to date".
    #[test]
    fn after_a_wake_only_a_pull_that_reaches_the_tip_counts_as_up_to_date() {
        use yapstack_sync::SyncError;
        static PUBLISHED: PubCell<DrainProgress> = PubCell::new();
        let offline = SyncError::Network("connection refused".into());
        let refused = SyncError::Transport("500".into());
        let caught_up = DrainProgress {
            last_success: Some("before".into()),
            ..Default::default()
        };
        let mut tip = TipCheck::default();

        // Normal idle: nothing published at the start, and clean cycles end up to date.
        PUBLISHED.set(caught_up.clone());
        assert!(!tip.start_cycle(&PUBLISHED));
        assert_eq!(PUBLISHED.get(), caught_up);
        tip.after_cycle(None);
        assert!(!tip.catching_up(0, 0));
        assert!(tip.catching_up(0, 3), "a known backlog still counts");

        // Woke: catching up shows before the first page, and the relay is asked once.
        tip.woke();
        assert!(tip.start_cycle(&PUBLISHED));
        assert!(PUBLISHED.get().catching_up, "{:?}", PUBLISHED.get());
        // The network isn't back yet, then a pull fails part-way: still not up to date, even
        // though no count is known.
        tip.after_cycle(Some(&offline));
        assert!(tip.catching_up(0, 0));
        assert!(
            !tip.catching_up(2, 0),
            "a push backlog shows as syncing instead"
        );
        PUBLISHED.set(caught_up.clone());
        assert!(!tip.start_cycle(&PUBLISHED), "asked once per wake");
        assert!(PUBLISHED.get().catching_up);
        tip.after_cycle(Some(&refused));
        assert!(tip.catching_up(0, 0));
        // A pull that reaches the tip settles it.
        tip.after_cycle(None);
        assert!(!tip.catching_up(0, 0));
        PUBLISHED.set(caught_up.clone());
        assert!(!tip.start_cycle(&PUBLISHED));
        assert_eq!(PUBLISHED.get(), caught_up);

        // Losing the relay counts like a wake; any other error on a confirmed device doesn't.
        tip.after_cycle(Some(&refused));
        assert!(!tip.catching_up(0, 0));
        tip.after_cycle(Some(&offline));
        assert!(tip.catching_up(0, 0));
        tip.after_cycle(None);
        assert!(!tip.catching_up(0, 0));
    }

    /// Only a wait the computer slept through starts a wake: catching up, and one ask.
    #[test]
    fn a_wait_the_computer_slept_through_starts_a_wake() {
        static PUBLISHED: PubCell<DrainProgress> = PubCell::new();
        let now = 1_000_000_000;

        let mut tip = TipCheck::default();
        tip.after_wait(now - 5_000, now);
        assert!(!tip.catching_up(0, 0), "an ordinary idle wait");
        assert!(!tip.start_cycle(&PUBLISHED));

        tip.after_wait(now - 8 * 3_600_000, now);
        assert!(tip.catching_up(0, 0), "a night asleep");
        assert!(tip.start_cycle(&PUBLISHED), "asks the relay for its tip");
        assert!(!tip.start_cycle(&PUBLISHED), "once");
    }

    /// Offline after a wake, the relay is asked for its tip once, not before every cycle:
    /// each ask can wait out the connect timeout and delay "Can't reach Relay".
    #[test]
    fn the_relay_is_asked_for_its_tip_once_per_wake_and_not_while_it_is_unreachable() {
        use yapstack_sync::SyncError;
        static PUBLISHED: PubCell<DrainProgress> = PubCell::new();
        let offline = SyncError::Network("connection refused".into());
        let asks = |tip: &mut TipCheck, pulls: &[Option<&SyncError>]| {
            pulls
                .iter()
                .filter(|pull| {
                    let asked = tip.start_cycle(&PUBLISHED);
                    tip.after_cycle(**pull);
                    asked
                })
                .count()
        };

        // Woke offline: one ask, then none for the cycles while the relay stays unreachable.
        let mut tip = TipCheck::default();
        tip.woke();
        assert_eq!(asks(&mut tip, &[Some(&offline); 5]), 1);

        // Asleep while offline: no ask until a cycle gets through.
        let mut tip = TipCheck::default();
        tip.after_cycle(Some(&offline));
        tip.woke();
        assert_eq!(asks(&mut tip, &[Some(&offline); 5]), 0);
        let partial = SyncError::Transport("500".into());
        assert_eq!(
            asks(&mut tip, &[Some(&partial)]),
            0,
            "this cycle followed an offline one"
        );
        assert_eq!(asks(&mut tip, &[None]), 1, "the next cycle asks");

        // A dropout on its own is no wake: no ask, the pull confirms the tip.
        let mut tip = TipCheck::default();
        assert_eq!(
            asks(&mut tip, &[Some(&offline), Some(&offline), None, None]),
            0
        );
    }

    /// A status read while the drain's idle wait has overrun (the computer slept and the first
    /// cycle since hasn't started) says catching up, never up to date.
    #[tokio::test]
    async fn the_status_says_catching_up_while_the_computer_has_slept_through_the_idle_wait() {
        // The drain cells are process-wide; tests that run the lanes hold this slot.
        let _slot = SESSION_SLOT.lock().await;
        use_test_store();
        let session = Session {
            // Nothing listens here, so the device list fails fast and leaves the phase alone.
            server_url: "http://127.0.0.1:9".into(),
            email: "asleep@example.com".into(),
            vault_key_b64: B64.encode([1u8; 32]),
            epoch: 0,
            tenant_id: Uuid::nil(),
            bearer: "access".into(),
            refresh_token: None,
            device_fingerprint: None,
            sync_enabled: true,
            client_id: Uuid::from_u128(11),
            device_sk_b64: B64.encode([7u8; 32]),
            salt_enc_b64: None,
            roster_counter: 0,
            roster_fingerprint: None,
        };
        DRAIN_HEALTH.set(DrainHealth::Ok);
        REMOVED.set(false);
        DRAIN_PROGRESS.set(DrainProgress {
            last_success: Some(chrono::Utc::now().to_rfc3339()),
            ..Default::default()
        });
        let mut phases = Vec::new();
        for idle_since in [0, wall_ms() - 4_000, wall_ms() - 8 * 3_600_000] {
            DRAIN_IDLE_SINCE_MS.store(idle_since, Ordering::Release);
            phases.push(build_status_dto(&session).await.phase);
        }
        DRAIN_IDLE_SINCE_MS.store(0, Ordering::Release);
        DRAIN_PROGRESS.reset();
        // In a cycle, an ordinary idle wait, then a night asleep.
        assert_eq!(phases, ["connected", "connected", "catching_up"]);
    }

    #[test]
    fn the_known_relay_tip_drops_only_after_a_clean_pull() {
        let report = |server_max, pull_failed: bool| outbox::DrainReport {
            server_max,
            pull_error: pull_failed.then(|| yapstack_sync::SyncError::Transport("test".into())),
            ..Default::default()
        };
        // A relay restored from a backup has a lower tip; keeping the old one would show
        // "catching up" for good.
        assert_eq!(
            relay_tip_after(Some(100), &report(Some(83), false)),
            Some(83)
        );
        assert_eq!(
            relay_tip_after(Some(100), &report(Some(83), true)),
            Some(100)
        );
        assert_eq!(relay_tip_after(Some(100), &report(None, true)), Some(100));
        assert_eq!(
            relay_tip_after(Some(100), &report(Some(101), true)),
            Some(101)
        );
    }

    #[test]
    fn invalidate_session_credentials_drops_tokens_keeps_identity() {
        // R3 (HIGH): a terminal refresh failure strips ONLY the spent tokens — the session
        // record (so the AuthExpired "sign in again" surface still renders) and the device
        // identity (T019) survive, and the next boot presents NO refresh token.
        let s = Session {
            server_url: "https://relay.test".into(),
            email: "a@b.com".into(),
            vault_key_b64: B64.encode([1u8; 32]),
            epoch: 4,
            tenant_id: Uuid::from_u128(9),
            bearer: "access-token".into(),
            refresh_token: Some("refresh-token".into()),
            device_fingerprint: Some("FFFFGGGGHHHHJJJJ".into()),
            sync_enabled: true,
            client_id: Uuid::from_u128(1234),
            device_sk_b64: B64.encode([7u8; 32]),
            salt_enc_b64: None,
            roster_counter: 2,
            roster_fingerprint: None,
        };
        let stripped = invalidate_session_credentials(s);
        assert!(stripped.bearer.is_empty(), "spent access token dropped");
        assert!(
            stripped.refresh_token.is_none(),
            "spent refresh token dropped"
        );
        // Everything else preserved so the session still surfaces AuthExpired, not signed-out.
        assert_eq!(stripped.email, "a@b.com");
        assert_eq!(stripped.client_id, Uuid::from_u128(1234));
        assert_eq!(stripped.device_sk_b64, B64.encode([7u8; 32]));
        assert!(stripped.sync_enabled);
        assert_eq!(stripped.vault_key_b64, B64.encode([1u8; 32]));

        // Signing in again keeps sync on only for the same account and an approved device.
        let (tenant, client) = (stripped.tenant_id, stripped.client_id);
        assert!(keeps_sync_on(Some(&stripped), tenant, client, true));
        assert!(!keeps_sync_on(Some(&stripped), tenant, client, false));
        assert!(!keeps_sync_on(
            Some(&stripped),
            Uuid::from_u128(10),
            client,
            true
        ));
        assert!(!keeps_sync_on(None, tenant, client, true));
        let mut off = stripped;
        off.sync_enabled = false;
        assert!(!keeps_sync_on(Some(&off), tenant, client, true));
    }

    /// A relay that accepts and never answers holds none of the requests that use
    /// `relay_client`: the token refresh (retry next cycle, never a sign-out), the device list
    /// that Turn off sync and the status poll wait on, and the SSE stream.
    #[test]
    fn a_silent_relay_holds_none_of_the_loops_requests() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let held: Vec<_> = listener.incoming().collect();
            drop(held);
        });
        TEST_RELAY_LIMITS.with(|l| {
            l.set(Some(yapstack_sync::transport::Timeouts {
                connect: Duration::from_millis(500),
                read: Duration::from_millis(400),
                upload_idle: Duration::from_millis(400),
            }));
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let limit = Duration::from_secs(20);
        let started = std::time::Instant::now();
        rt.block_on(async {
            let url = format!("{base}/auth/refresh");
            let refresh = tokio::time::timeout(
                limit,
                post_refresh(&url, "a-refresh-token".into(), Duration::from_secs(60)),
            )
            .await
            .expect("the refresh waited without a limit");
            assert!(matches!(refresh, Err(RefreshFailure::Network(_))));

            let session = Session {
                server_url: base.clone(),
                email: "a@b.com".into(),
                vault_key_b64: String::new(),
                epoch: 0,
                tenant_id: Uuid::nil(),
                bearer: "t".into(),
                refresh_token: None,
                device_fingerprint: None,
                sync_enabled: true,
                client_id: Uuid::nil(),
                device_sk_b64: String::new(),
                salt_enc_b64: None,
                roster_counter: 0,
                roster_fingerprint: None,
            };
            let devices = tokio::time::timeout(limit, http_get_devices(&session))
                .await
                .expect("the device list waited without a limit");
            assert!(devices.is_err());

            let stream = tokio::time::timeout(limit, subscribe_wakeups(&base, "t", |_| {}))
                .await
                .expect("the stream waited without a limit");
            assert!(stream.is_err());
        });
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn refresh_status_401_is_terminal_others_transient() {
        use reqwest::StatusCode;
        // A success status is not a failure — the caller decodes the rotated pair.
        assert!(classify_refresh_status(StatusCode::OK).is_none());
        // 401 is the relay REJECTING the refresh token (reuse detection revoked the family on
        // a spent token) — terminal, sign in again.
        assert!(matches!(
            classify_refresh_status(StatusCode::UNAUTHORIZED),
            Some(RefreshFailure::Rejected(_))
        ));
        // Any other non-2xx is a server-side transient — retry; the refresh token is still valid.
        assert!(matches!(
            classify_refresh_status(StatusCode::INTERNAL_SERVER_ERROR),
            Some(RefreshFailure::Transient(_))
        ));
        assert!(matches!(
            classify_refresh_status(StatusCode::BAD_GATEWAY),
            Some(RefreshFailure::Transient(_))
        ));
    }

    #[test]
    fn refresh_failure_maps_to_the_right_drain_health() {
        // R3 decision: rejected ⇒ terminal (None here → the expire/AuthExpired path); a network
        // failure ⇒ amber "unreachable"; any other transient ⇒ "failing". Network/transient
        // NEVER sign out.
        assert!(
            retryable_refresh_health(&RefreshFailure::Rejected("x".into())).is_none(),
            "a rejected refresh is terminal, not retried"
        );
        assert!(matches!(
            retryable_refresh_health(&RefreshFailure::Network("x".into())),
            Some(DrainHealth::Unreachable(_))
        ));
        assert!(matches!(
            retryable_refresh_health(&RefreshFailure::Transient("x".into())),
            Some(DrainHealth::Failing(_))
        ));
    }

    #[test]
    fn recovery_wrap_block_matches_kdf_recovery_key() {
        // Block 1 of the 64-byte HKDF expansion MUST equal kdf::recovery_key (the vault
        // wrap key), so the recovery code still unwraps a vault key wrapped under it.
        let rb = [7u8; 20];
        let (wrap, auth) = recovery_key_and_auth(&rb);
        assert_eq!(wrap.to_vec(), yapstack_crypto::kdf::recovery_key(&rb));
        // The auth key is domain-separated (block 2), never equal to the wrap key.
        assert_ne!(wrap, auth);
    }

    #[test]
    fn recovery_key_and_auth_matches_13_7_literal_vectors() {
        // Pin this stack's ceremony split to the SAME LOCKED §13.7 literals the crypto-crate
        // KAT asserts (input 000102..13), so the two stacks can never silently drift apart.
        let rb: [u8; 20] = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
            0x0e, 0x0f, 0x10, 0x11, 0x12, 0x13,
        ];
        let (wrap, auth) = recovery_key_and_auth(&rb);
        let to_hex = |b: &[u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            to_hex(&wrap),
            "39684df2364fab3f87645c80ad59c9eec298ea212c84f3fbb7c49f303f6557c5",
            "recovery_key drifted from the LOCKED §13.7 vector"
        );
        assert_eq!(
            to_hex(&auth),
            "1e5ad1dbc106f5791bb28d514097f462fece2837b3b5a02b6708364d6655db8b",
            "recovery_auth_key drifted from the LOCKED §13.7 vector"
        );
    }

    #[test]
    fn relay_plaintext_counter_must_match_the_signed_one() {
        // §5.4: the relay's advisory `counter` column is never trusted, but a value that
        // disagrees with the signature-bound counter is a tamper signal and stops the
        // ceremony before anything is signed.
        assert!(check_relay_counter_matches_signed(7, 7).is_ok());
        assert!(check_relay_counter_matches_signed(6, 7).is_err());
        assert!(check_relay_counter_matches_signed(8, 7).is_err());
        assert!(check_relay_counter_matches_signed(-1, 0).is_err());
    }

    #[test]
    fn a_saved_list_fingerprint_is_unchanged() {
        // The fingerprint a saved anchor holds for this list, as the app's own encoder made it
        // before the encoder moved to `yapstack_crypto::roster`. If it changed, every saved
        // anchor would stop matching the list it was saved from.
        let json = r#"{"counter":7,"devices":[{"added_at":"2026-12-01T09:30:00.123456+00:00","client_id":"6f1c2a4e-8b3d-4c5e-9f70-1a2b3c4d5e6f","ed25519_pub":"ERERERERERERERERERERERERERERERERERERERERERE=","label":"Studio Mac"},{"added_at":"2026-12-13T18:05:42+01:00","client_id":"a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d","ed25519_pub":"IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=","label":"Büro-PC ✓"},{"added_at":"","client_id":"00000000-0000-4000-8000-000000000001","ed25519_pub":"MzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzM=","label":""}],"tenant_id":"0b9d6c1e-2f3a-4b5c-8d7e-9f0a1b2c3d4e","vault_key_epoch":1,"version":1}"#;
        let roster: SignedRoster = serde_json::from_str(json).unwrap();
        assert_eq!(
            sha256_fingerprint(&roster::canonical_bytes(&roster).unwrap()),
            "OSSJKSW6QKWXXIX3"
        );
    }

    #[test]
    fn roster_roundtrip_signs_and_verifies() {
        // A roster authored under a vault key verifies against that vault's roster pubkey,
        // and a different vault key's pubkey rejects it (§7.5 step 2).
        let vault_key = [3u8; 32];
        let dev_pub = SigningKey::from_bytes(&[9u8; 32])
            .verifying_key()
            .to_bytes();
        let roster = SignedRoster {
            version: 1,
            tenant_id: Uuid::nil(),
            vault_key_epoch: 0,
            counter: 0,
            devices: vec![RosterDeviceEntry {
                client_id: Uuid::from_u128(1),
                ed25519_pub: B64.encode(dev_pub),
                label: "test".into(),
                added_at: "2026-01-01T00:00:00Z".into(),
            }],
        };
        let canonical = roster::canonical_bytes(&roster).unwrap();
        let sig = yapstack_crypto::sign::sign_roster(&vault_key, &canonical);
        let value = serde_json::to_value(&roster).unwrap();

        let (verified, _fp) =
            verify_roster_signed(Some(&value), Some(&B64.encode(sig)), &vault_key).unwrap();
        assert_eq!((verified.vault_key_epoch, verified.counter), (0, 0));
        assert!(verified
            .devices
            .iter()
            .any(|d| d.client_id == Uuid::from_u128(1)));

        // Wrong vault key → verification fails.
        assert!(verify_roster_signed(Some(&value), Some(&B64.encode(sig)), &[4u8; 32]).is_err());
    }

    #[test]
    fn build_roster_membership_carries_verified_prev_and_adds_target() {
        // Finding #2 regression gate: the NEW roster's membership is authored from the
        // VERIFIED previous roster carried forward (with ITS OWN key) + the single verified
        // target — the relay's advisory `GET /devices` status is never a membership source.
        let self_id = Uuid::from_u128(1);
        let target_id = Uuid::from_u128(2);
        let self_pub = B64.encode([0x11u8; 32]);
        let target_pub = B64.encode([0x22u8; 32]);

        let verified_prev = vec![RosterDeviceEntry {
            client_id: self_id,
            ed25519_pub: self_pub.clone(),
            label: "self".into(),
            added_at: "2026-01-01T00:00:00Z".into(),
        }];
        let target = DeviceInfo {
            client_id: target_id,
            ed25519_pub: target_pub.clone(),
            label: "target".into(),
            platform: String::new(),
            status: "pending".into(),
            added_at: "2026-02-01T00:00:00Z".into(),
            sync_capability: 0,
            capability_seen_at: None,
            declined: false,
            request_id: None,
        };

        let entries = build_roster_membership(&verified_prev, &[], &target).unwrap();
        let ids: Vec<Uuid> = entries.iter().map(|e| e.client_id).collect();
        assert_eq!(
            ids,
            vec![self_id, target_id],
            "only the carried-forward verified member + the verified target are signed"
        );

        // A target that is already a carried-forward member is not duplicated.
        let entries2 = build_roster_membership(
            &verified_prev,
            &[],
            &DeviceInfo {
                client_id: self_id,
                ed25519_pub: self_pub.clone(),
                label: "self".into(),
                platform: String::new(),
                status: "active".into(),
                added_at: "2026-01-01T00:00:00Z".into(),
                sync_capability: 0,
                capability_seen_at: None,
                declined: false,
                request_id: None,
            },
        )
        .unwrap();
        assert_eq!(entries2.len(), 1);
    }

    #[test]
    fn maintenance_only_runs_on_a_clean_drained_pull() {
        // A partial pull (mid-backlog transport failure) merged some rows but did NOT reach tip.
        // Maintenance must NOT run then — a proven-but-stale LWW winner could tombstone a genuine
        // row — but the merge must be remembered and maintained on the next CLEAN cycle.
        let mut pending = false;
        // Clean cycle with a merge → runs immediately.
        assert!(maintenance_ready(true, true, &mut pending));
        assert!(!pending);
        // Partial cycle (pull errored) that merged work → deferred, remembered.
        assert!(!maintenance_ready(true, false, &mut pending));
        assert!(pending);
        // A later clean cycle that merged NOTHING itself still maintains the deferred work.
        assert!(maintenance_ready(false, true, &mut pending));
        assert!(!pending);
        // Idle clean cycle with nothing pending → no-op.
        assert!(!maintenance_ready(false, true, &mut pending));
    }

    /// FP1 P1b: a note's newer `updated_at` is stuck in the stash (its replay fails) while its
    /// older one already landed. Dedup on that stale value would keep the wrong note and
    /// tombstone the real winner, so maintenance waits until the replay recovers.
    #[test]
    fn maintenance_holds_while_stashed_rows_fail_and_runs_after_recovery() {
        use yapstack_sync::change::read_local_changes_since;
        use yapstack_sync::quarantine::{merge_changeset, replay_pending};
        use yapstack_sync::CrsqlDb;
        const NOTES: &str = "CREATE TABLE notes(id TEXT NOT NULL PRIMARY KEY, \
            session_id TEXT NOT NULL DEFAULT '', content TEXT NOT NULL DEFAULT '', \
            updated_at TEXT NOT NULL DEFAULT '');";
        let crr = |db: &CrsqlDb| {
            db.conn().execute_batch(NOTES).unwrap();
            db.conn()
                .query_row("SELECT crsql_as_crr('notes')", [], |_| Ok(()))
                .unwrap();
        };
        let a = CrsqlDb::open_in_memory().unwrap();
        crr(&a);
        a.conn()
            .execute_batch(
                "INSERT INTO notes VALUES('na','s1','a','2026-01-02'); \
                 INSERT INTO notes VALUES('nb','s1','b','2026-01-01');",
            )
            .unwrap();
        let first = read_local_changes_since(a.conn(), 0).unwrap();
        let v: i64 = a
            .conn()
            .query_row("SELECT crsql_db_version()", [], |r| r.get(0))
            .unwrap();
        a.conn()
            .execute("UPDATE notes SET updated_at='2026-01-03' WHERE id='nb'", [])
            .unwrap();
        let newer = read_local_changes_since(a.conn(), v).unwrap();

        // Both arrive while B lacks `notes`, so both wait; then B gains the table, and a
        // trigger stands in for whatever makes the newer value fail to apply.
        let b = CrsqlDb::open_in_memory().unwrap();
        merge_changeset(b.conn(), &first).unwrap();
        merge_changeset(b.conn(), &newer).unwrap();
        crr(&b);
        b.conn()
            .execute_batch(
                "CREATE TRIGGER fail_newer BEFORE UPDATE ON notes \
                 WHEN NEW.updated_at = '2026-01-03' BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            )
            .unwrap();
        let cycle = |b: &CrsqlDb| {
            let r = replay_pending(b.conn()).unwrap();
            outbox::DrainReport {
                replayed: r.replayed,
                replay_failed: r.failed + r.blocked,
                ..Default::default()
            }
        };
        let mut schedule = MaintenanceSchedule::default();
        let report = cycle(&b);
        assert!(report.replayed > 0 && report.replay_failed > 0);
        assert!(
            !schedule.due(&report, || None),
            "held while a replay row fails"
        );
        assert!(
            !schedule.due(&cycle(&b), || None),
            "still held on the next idle cycle"
        );

        b.conn().execute_batch("DROP TRIGGER fail_newer;").unwrap();
        let report = cycle(&b);
        assert_eq!(report.replay_failed, 0);
        assert!(
            schedule.due(&report, || None),
            "runs once the replay recovers"
        );
        let stats = yapstack_sync::uniqueness::enforce_uniqueness(b.conn()).unwrap();
        assert_eq!(stats.notes_removed, 1);
        let kept: String = b
            .conn()
            .query_row("SELECT id FROM notes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, "nb", "the note with the newest updated_at wins");
    }

    /// FP1 P2a: maintenance that skipped passes for a missing table reruns when that table
    /// becomes a CRR, even on an idle cycle; it doesn't rerun while nothing changed.
    #[test]
    fn maintenance_reruns_when_a_skipped_table_appears_on_an_idle_cycle() {
        let idle = outbox::DrainReport::default();
        let merged = outbox::DrainReport {
            applied: 1,
            ..Default::default()
        };
        let mut schedule = MaintenanceSchedule::default();
        assert!(schedule.due(&merged, || panic!("not consulted before a skipping run")));
        schedule.ran(2, Some(vec!["sessions", "tags"]));
        assert!(!schedule.due(&idle, || Some(vec!["sessions", "tags"])));
        assert!(schedule.due(&idle, || Some(vec!["sessions", "tags", "session_tags"])));
        schedule.ran(0, Some(vec!["sessions", "tags", "session_tags"]));
        assert!(!schedule.due(&idle, || panic!("nothing skipped, nothing to watch")));
    }

    /// FP1 P2a: a skip recorded before a restart is lost with the in-memory schedule, so the
    /// drain arms one pass at startup. Skip, restart, an idle first cycle runs it (recording
    /// the skip again), then the table appearing on a later idle cycle reruns it.
    #[test]
    fn maintenance_runs_after_restart_then_again_when_the_table_appears() {
        let idle = outbox::DrainReport::default();
        let before = vec!["sessions", "tags"];
        let after = vec!["sessions", "tags", "session_tags"];
        let mut old = MaintenanceSchedule::at_startup();
        assert!(old.due(&idle, || None));
        old.ran(1, Some(before.clone()));
        drop(old); // restart

        let mut schedule = MaintenanceSchedule::at_startup();
        assert!(
            schedule.due(&idle, || Some(before.clone())),
            "armed at startup"
        );
        schedule.ran(1, Some(before.clone()));
        assert!(!schedule.due(&idle, || Some(before.clone())));
        assert!(
            schedule.due(&idle, || Some(after.clone())),
            "table appeared while idle"
        );

        let failing = outbox::DrainReport {
            replay_failed: 1,
            ..Default::default()
        };
        let mut held = MaintenanceSchedule::at_startup();
        assert!(
            !held.due(&failing, || None),
            "the startup pass still waits on failing rows"
        );
    }

    /// FP1 P2b: stashed rows that keep failing make the drain unhealthy on every clean cycle,
    /// with zero merges, while rows merely waiting for an app update don't.
    #[test]
    fn replay_failures_keep_health_failing_with_no_merges() {
        assert_eq!(replay_health(0), DrainHealth::Ok);
        for _ in 0..3 {
            let idle_failing = outbox::DrainReport {
                replay_failed: 2,
                replay_waiting: 5,
                ..Default::default()
            };
            assert!(idle_failing.first_transport_error().is_none());
            match replay_health(idle_failing.replay_failed) {
                DrainHealth::Failing(msg) => assert!(msg.starts_with("2 change(s)"), "{msg}"),
                other => panic!("expected Failing, got {other:?}"),
            }
        }
        let waiting_only = outbox::DrainReport {
            replay_waiting: 5,
            ..Default::default()
        };
        assert_eq!(replay_health(waiting_only.replay_failed), DrainHealth::Ok);
    }

    #[test]
    fn build_roster_membership_hard_fails_on_member_pubkey_substitution() {
        // Finding #2 (f): if the relay reports a DIFFERENT ed25519_pub for an existing
        // verified member, refuse to sign — never carry the substituted key forward.
        let self_id = Uuid::from_u128(1);
        let target_id = Uuid::from_u128(2);
        let verified_prev = vec![RosterDeviceEntry {
            client_id: self_id,
            ed25519_pub: B64.encode([0x11u8; 32]),
            label: "self".into(),
            added_at: "2026-01-01T00:00:00Z".into(),
        }];
        let target = DeviceInfo {
            client_id: target_id,
            ed25519_pub: B64.encode([0x22u8; 32]),
            label: "target".into(),
            platform: String::new(),
            status: "pending".into(),
            added_at: "2026-02-01T00:00:00Z".into(),
            sync_capability: 0,
            capability_seen_at: None,
            declined: false,
            request_id: None,
        };
        // Relay reports self with a SUBSTITUTED key.
        let get_devices = vec![DeviceInfo {
            client_id: self_id,
            ed25519_pub: B64.encode([0xEEu8; 32]),
            label: "self".into(),
            platform: String::new(),
            status: "active".into(),
            added_at: "2026-01-01T00:00:00Z".into(),
            sync_capability: 0,
            capability_seen_at: None,
            declined: false,
            request_id: None,
        }];
        let err = build_roster_membership(&verified_prev, &get_devices, &target).unwrap_err();
        assert!(err.contains("different ed25519_pub"), "got: {err}");
    }

    #[test]
    fn device_identity_seed_roundtrips_to_stable_key() {
        // The persisted identity blob must decode back to the exact seed, and that seed must
        // drive a deterministic Ed25519 identity — the invariant that makes a re-login on the
        // same install present the SAME device key (not a phantom one).
        let seed = [11u8; 32];
        let id = DeviceIdentity {
            client_id: Uuid::from_u128(42),
            device_sk_b64: B64.encode(seed),
        };
        assert_eq!(id.seed().unwrap(), seed);
        let pub1 = SigningKey::from_bytes(&id.seed().unwrap())
            .verifying_key()
            .to_bytes();
        let pub2 = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
        assert_eq!(pub1, pub2);
        // A corrupt blob is rejected rather than silently yielding a wrong key.
        let bad = DeviceIdentity {
            client_id: Uuid::nil(),
            device_sk_b64: "not-base64!!".into(),
        };
        assert!(bad.seed().is_err());
    }

    // ----- A3 enable-time CRR cutover -----

    /// Test shorthand for the CRR idempotency probe: in a tempdir fixture the probe must
    /// always be CONCLUSIVE, so an indeterminate answer is itself a test failure.
    fn crr_prepared(live_db: &Path) -> bool {
        live_is_crr_prepared(live_db).expect("CRR probe must be conclusive on a test fixture")
    }

    /// Build a populated NON-CRR live DB (real schema + FTS-backed segments) served by
    /// a `DbService`, returning the temp dir (kept alive), its path, and the service.
    fn cutover_fixture() -> (
        tempfile::TempDir,
        PathBuf,
        crate::db_service::DbServiceState,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        let svc = crate::db_service::DbService::open(&path).expect("open service");
        // Mirror the frontend db.ts startup out-of-band ALTERs so the fixture matches a
        // real production live schema (the columns crr_migrate's rebuild_body expects).
        // Skip any already present in the migrated schema (as db.ts does).
        for (table, col, coldef) in schema::OUT_OF_BAND_ALTERS {
            let present = svc
                .select(
                    &format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name='{col}'"),
                    &[],
                )
                .unwrap();
            if present.is_empty() {
                svc.execute(&format!("ALTER TABLE {table} ADD COLUMN {coldef}"), &[])
                    .unwrap();
            }
        }
        svc.execute(
            "INSERT INTO sessions (id, title, source) VALUES ('s1','First','Mic')",
            &[],
        )
        .unwrap();
        svc.execute(
            "INSERT INTO sessions (id, title, source) VALUES ('s2','Second','Mic')",
            &[],
        )
        .unwrap();
        // The segments AFTER INSERT trigger populates segments_fts.
        svc.execute(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds) \
             VALUES ('g1','s1','Mic','hello searchable world',0,1)",
            &[],
        )
        .unwrap();
        svc.execute(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds) \
             VALUES ('g2','s1','Mic','another segment here',1,1)",
            &[],
        )
        .unwrap();
        (dir, path, std::sync::Arc::new(svc))
    }

    /// Build a live DB through the REAL db_service migration runner (all migrations,
    /// fresh) and seed a couple of rows. `speaker_id: false` drops v31's column again,
    /// giving the 13-column `segments` of a DB from before v31 that never had the
    /// renderer's patch (the shape the R8 cutover bug hit).
    fn migration_chain_fixture(
        speaker_id: bool,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        crate::db_service::DbServiceState,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        let svc = crate::db_service::DbService::open(&path).expect("open service");
        if !speaker_id {
            svc.execute("ALTER TABLE segments DROP COLUMN speaker_id", &[])
                .unwrap();
        }
        svc.execute(
            "INSERT INTO sessions (id, title, source) VALUES ('s1','First','Mic')",
            &[],
        )
        .unwrap();
        svc.execute(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds) \
             VALUES ('g1','s1','Mic','hello searchable world',0,1)",
            &[],
        )
        .unwrap();
        (dir, path, std::sync::Arc::new(svc))
    }

    /// R8 regression: a pre-v31 live DB built by the migration chain alone has a
    /// 13-column `segments` (speaker_id was a renderer runtime patch then).
    /// The hardcoded rebuild expected 14 columns and crashed cutover with
    /// `segments__crr_rebuild has 14 columns but 13 values were supplied`. The derived
    /// rebuild must follow the live 13-column shape. This test — built through the REAL
    /// db_service runner, not a hand-written fixture — is the one that would have caught
    /// that bug.
    #[test]
    fn cutover_migration_chain_without_speaker_id_succeeds() {
        let (_dir, path, svc) = migration_chain_fixture(false);
        // Precondition: segments without speaker_id.
        let cols = svc
            .select("SELECT name FROM pragma_table_info('segments')", &[])
            .unwrap();
        assert!(
            !cols
                .iter()
                .any(|r| r["name"] == serde_json::json!("speaker_id")),
            "pre-v31 migration chain must NOT carry speaker_id"
        );

        assert!(!crr_prepared(&path));
        let pre = synced_table_row_counts(&path).unwrap();

        perform_cutover(&path, &svc).expect("fresh-chain cutover must succeed");

        assert!(crr_prepared(&path), "live DB is now CRR");
        assert!(backup_db_path(&path).exists(), "pre-sync backup kept");
        assert_eq!(
            synced_table_row_counts(&path).unwrap(),
            pre,
            "row counts preserved"
        );

        // A post-cutover write to the reopened CRR pool captures to crsql_changes.
        svc.execute(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds) \
             VALUES ('g2','s1','Mic','after cutover',1,1)",
            &[],
        )
        .unwrap();
        let db = CrsqlDb::open(&path).unwrap();
        let n: i64 = db
            .conn()
            .query_row(
                "SELECT count(*) FROM crsql_changes WHERE \"table\"='segments'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            n > 0,
            "post-cutover write must be captured by crsql_changes"
        );

        // F1: cutover now runs the out-of-band ALTER pass, so a fresh 13-col device
        // gains a CRR-tracked `speaker_id` instead of leaving it absent — the missing
        // column is exactly what quarantined every incoming speaker_id change forever in
        // the two-device UAT. It must exist AND still be part of a CRR table.
        assert!(
            schema::column_exists(db.conn(), "segments", "speaker_id").unwrap(),
            "cutover must add the out-of-band speaker_id column"
        );
        assert!(
            schema::is_crr(db.conn(), "segments").unwrap(),
            "segments must remain CRR after the wrapped out-of-band alter"
        );
    }

    /// Once the app can save again, nothing sync does may change the table list: a save that
    /// meets such a change while it loads a search table fails. So the list right after the
    /// app opens a synced library must be the one after a full sync, whatever tables a later
    /// change adds. A new table of sync's own belongs in `schema::ensure_local_tables`.
    #[test]
    fn syncing_changes_no_tables_once_the_app_can_save() {
        syncing_changes_no_tables(false);
    }

    /// The same for a library an older build set up for sync, before these tables existed.
    /// This build's own setup makes them, so the first test alone can't show one missing.
    #[test]
    fn syncing_an_older_library_changes_no_tables_once_the_app_can_save() {
        syncing_changes_no_tables(true);
    }

    fn syncing_changes_no_tables(set_up_by_an_older_build: bool) {
        let (_dir, path, svc) = migration_chain_fixture(false);
        perform_cutover(&path, &svc).unwrap();
        if set_up_by_an_older_build {
            svc.close_for_swap().unwrap();
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch(
                    "DROP TABLE _yapstack_outbox; DROP TABLE _yapstack_crypto_quarantine; \
                     DROP TABLE _yapstack_pending_changes; DROP TABLE _yapstack_audio_upload_queue; \
                     DROP TABLE IF EXISTS _yapstack_held_rows; DROP TABLE IF EXISTS _yapstack_relay_checkpoints; \
                     DROP TABLE IF EXISTS _yapstack_unreturned_acks; DROP TABLE IF EXISTS _yapstack_relay_seen;",
                )
                .unwrap();
            svc.reopen().unwrap();
        }
        let tables = || {
            svc.select(
                "SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
                &[],
            )
            .unwrap()
        };
        let opened = tables();

        let tenant = Uuid::from_u128(7);
        reconcile_account_binding(&path, tenant).unwrap();
        let db = CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        prepare_drain_connection(conn, &crate::db_service::SyncTableSetupFailures::new()).unwrap();
        svc.execute(
            "INSERT INTO sessions (id, title, source) VALUES ('after', 'saved after', 'Mic')",
            &[],
        )
        .unwrap();
        let cipher = ChangesetCipher::new(
            [7; 32],
            0,
            tenant,
            SYNC_SCHEMA_VERSION,
            CRSQLITE_ENGINE_VERSION,
        );
        let relay = yapstack_sync::transport::MockRelay::new();
        let client = state::client_id(conn).unwrap();
        let rt = current_thread_rt("test").unwrap();
        for _ in 0..2 {
            let cycle = rt.block_on(outbox::drain_once(
                conn,
                &cipher,
                &relay,
                client,
                SYNC_SCHEMA_VERSION as i32,
                CRSQLITE_ENGINE_VERSION as i32,
            ));
            let cycle = cycle.unwrap();
            assert!(
                cycle.push_error.is_none() && cycle.pull_error.is_none(),
                "{:?} {:?}",
                cycle.push_error,
                cycle.pull_error
            );
        }
        outbox::crypto_quarantine_pending(conn).unwrap();
        yapstack_sync::quarantine::pending_count(conn).unwrap();
        yapstack_sync::audio::ensure_queue_table(conn).unwrap();
        yapstack_sync::audio::reset_in_flight(conn).unwrap();
        yapstack_sync::audio::backfill_walk(conn, |_: &str, _: &str| false).unwrap();
        yapstack_sync::audio::lane_status(conn).unwrap();

        let name = |row: &crate::db_service::DbRow| {
            format!(
                "{} {}",
                row["type"].as_str().unwrap_or("?"),
                row["name"].as_str().unwrap_or("?")
            )
        };
        let after = tables();
        let changed: Vec<String> = after
            .iter()
            .filter(|row| !opened.contains(row))
            .chain(opened.iter().filter(|row| !after.contains(row)))
            .map(name)
            .collect();
        assert_eq!(
            changed,
            Vec::<String>::new(),
            "created or changed after the app opened"
        );
    }

    /// R8 Mac-shaped divergence: a DB with the 14th column (segments.speaker_id, from
    /// v31 or the pre-v31 renderer patch) must ALSO cut over cleanly. Dynamic
    /// derivation makes this automatic — the same code path adapts to 14 columns.
    #[test]
    fn cutover_db_with_speaker_id_succeeds() {
        let (_dir, path, svc) = migration_chain_fixture(true);
        let cols = svc
            .select("SELECT name FROM pragma_table_info('segments')", &[])
            .unwrap();
        assert!(
            cols.iter()
                .any(|r| r["name"] == serde_json::json!("speaker_id")),
            "segments has speaker_id"
        );

        let pre = synced_table_row_counts(&path).unwrap();
        perform_cutover(&path, &svc).expect("dev-DB (14-col) cutover must succeed");
        assert!(crr_prepared(&path));
        assert_eq!(
            synced_table_row_counts(&path).unwrap(),
            pre,
            "row counts preserved"
        );

        // speaker_id survives the rebuild and a write to it captures cleanly.
        svc.execute(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds, speaker_id) \
             VALUES ('g2','s1','Mic','after cutover',1,1,7)",
            &[],
        )
        .unwrap();
        let db = CrsqlDb::open(&path).unwrap();
        let n: i64 = db
            .conn()
            .query_row(
                "SELECT count(*) FROM crsql_changes WHERE \"table\"='segments'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            n > 0,
            "post-cutover write must be captured by crsql_changes"
        );
    }

    /// LIVE BUG (owner, Windows): `Failed to delete segment: expected 29 values got 27`.
    /// End-to-end at the seam that actually failed — the app's OWN db_service pool, not a
    /// synthetic connection. A device that cut over at the 13-column `segments` shape and
    /// then took a BARE `ALTER TABLE segments ADD COLUMN speaker_id` (what the frontend did
    /// before the db.ts CRR gate landed) has a frozen 13-column AFTER UPDATE trigger while
    /// `crsql_after_update` expects the 14-column arity: every segment edit / soft-delete /
    /// hide dies, while INSERT and sync keep working. `apply_out_of_band_alters` cannot fix
    /// it — the column already exists, so it is skipped. `heal_crr_trigger_arity` — the pass
    /// the drain runs at every boot — must repair it with zero manual steps.
    #[test]
    fn boot_heal_repairs_stale_trigger_arity_from_a_bare_alter() {
        let (_dir, path, svc) = migration_chain_fixture(true);
        perform_cutover(&path, &svc).expect("cutover");
        // Reconstruct the OLD-BUILD state: `segments` CRRified without `speaker_id`, with a
        // matching trigger (13 columns then, 15 with the two added since). We get there by
        // rolling `speaker_id` back THROUGH the dance (so the machinery stays
        // self-consistent, exactly as it was on that build) rather than hand-writing a
        // trigger.
        {
            let db = CrsqlDb::open(&path).unwrap();
            schema::crsql_alter(
                db.conn(),
                "segments",
                "ALTER TABLE segments DROP COLUMN speaker_id",
            )
            .expect("roll the column back through the dance");
            assert!(!schema::crr_triggers_are_stale(db.conn(), "segments").unwrap());
            let cols: i64 = db
                .conn()
                .query_row(
                    "SELECT count(*) FROM pragma_table_info('segments')",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(cols, 15, "segments without speaker_id");
        }
        // Let the pool's WRITER connection observe the rolled-back shape before we bare-ALTER
        // through it. SQLite caches the schema per connection and only reloads on a
        // SQLITE_SCHEMA re-prepare; a `duplicate column name` parse error is raised against
        // the STALE cache and does not trigger that reload, so without this the ALTER below
        // would spuriously fail in the test. (Not a production concern: this window only
        // exists because the test mutates the schema behind the live pool's back.)
        svc.execute("UPDATE segments SET text = text WHERE id = 'g1'", &[])
            .expect("the rolled-back shape is self-consistent");

        // The pre-gate frontend ALTER: lands the column OUTSIDE the crsql alter dance.
        svc.execute("ALTER TABLE segments ADD COLUMN speaker_id INTEGER", &[])
            .unwrap();

        // The owner's symptom, through the app's own connection. Two values per column and
        // one more: 29 and 27 on the build that hit it.
        let err = svc
            .execute("UPDATE segments SET text = 'edited' WHERE id = 'g1'", &[])
            .expect_err("segment edit must fail on the stale-arity trigger");
        assert!(
            err.to_string().contains("expected 33 values, got 31"),
            "expected the owner's arity error, got: {err}"
        );
        // ...while inserts still work (their trigger passes PK values only).
        svc.execute(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds) \
             VALUES ('g5','s1','Mic','still inserting',2,1)",
            &[],
        )
        .expect("INSERT is unaffected");

        // The boot self-heal, exactly as the drain runs it on its own CRR connection.
        {
            let db = CrsqlDb::open(&path).unwrap();
            let conn = db.conn();
            schema::apply_out_of_band_alters(conn).expect("column self-heal (skips speaker_id)");
            assert!(
                schema::crr_triggers_are_stale(conn, "segments").unwrap(),
                "the column pass alone cannot repair the trigger"
            );
            heal_crr_trigger_arity(conn);
            assert!(!schema::crr_triggers_are_stale(conn, "segments").unwrap());
        }

        // All three right-click actions work again through the app's pool, and the writes
        // are captured as local changes for the drain to push.
        svc.execute("UPDATE segments SET text = 'edited' WHERE id = 'g1'", &[])
            .expect("edit");
        svc.execute(
            "UPDATE segments SET deleted_at = datetime('now') WHERE id = 'g1'",
            &[],
        )
        .expect("soft-delete");
        svc.execute("UPDATE segments SET hidden = 1 WHERE id = 'g5'", &[])
            .expect("hide");
        let rows = svc
            .select("SELECT text FROM segments WHERE id = 'g1'", &[])
            .unwrap();
        assert_eq!(rows[0]["text"], serde_json::json!("edited"));

        let db = CrsqlDb::open(&path).unwrap();
        let n: i64 = db
            .conn()
            .query_row(
                "SELECT count(*) FROM crsql_changes WHERE \"table\"='segments' AND cid='hidden'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(n > 0, "post-heal UPDATEs must be captured by crsql_changes");
    }

    /// A `CreateSyncTable` of `shares` (the stand-in for a table added after cutover) with
    /// the given SQL.
    fn shares_migration(sql: &'static str) -> yapstack_schema::Migration {
        yapstack_schema::Migration {
            version: 990,
            description: "test: create sync table",
            sql,
            kind: yapstack_schema::MigrationKind::CreateSyncTable { table: "shares" },
            schema_effects: &[],
        }
    }

    const SHARES_TABLE: &str =
        "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, folder_id TEXT NOT NULL, note TEXT)";

    /// A cut-over live DB whose `shares` is a plain table with one row, as a `CreateSyncTable`
    /// migration that never converted it leaves it (`shares` dropped with its CRR machinery,
    /// then re-created from `create`).
    fn live_db_with_unconverted_shares(
        create: &str,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        crate::db_service::DbServiceState,
    ) {
        let (dir, path, svc) = cutover_fixture();
        perform_cutover(&path, &svc).expect("cutover → CRR live DB");
        for t in ["shares", "shares__crsql_clock", "shares__crsql_pks"] {
            svc.execute(&format!("DROP TABLE IF EXISTS {t}"), &[])
                .unwrap();
        }
        svc.execute(create, &[]).unwrap();
        svc.execute(
            "INSERT INTO shares (id, folder_id) VALUES ('sh1', 'f1')",
            &[],
        )
        .unwrap();
        (dir, path, svc)
    }

    /// ADR 0006 §3: a synced table its migration created but didn't convert (the run stopped
    /// between the CREATE and the conversion) is converted by the drain's boot heal while the app's
    /// writer stays open, its rows written before then become changes, and lane status stops
    /// reporting it once everything the migration declares is in place.
    #[test]
    fn drain_heal_converts_a_recorded_but_non_crr_sync_table() {
        let (_dir, path, svc) = live_db_with_unconverted_shares(SHARES_TABLE);
        let failures = crate::db_service::SyncTableSetupFailures::new();
        failures.add(shares_migration(SHARES_TABLE));

        let db = CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        assert!(!schema::is_crr(conn, "shares").unwrap());
        heal_unconverted_sync_tables(conn, &failures);
        assert!(schema::is_crr(conn, "shares").unwrap());
        assert!(!schema::crr_triggers_are_stale(conn, "shares").unwrap());
        assert!(failures.tables().is_empty(), "no longer a setup failure");
        let changes = |conn: &Connection| -> i64 {
            conn.query_row(
                "SELECT count(*) FROM crsql_changes WHERE \"table\" = 'shares'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert!(
            changes(conn) > 0,
            "the row written before the heal is a change"
        );

        // The app's writer, open the whole time, writes through the new CRR, and a second
        // heal finds nothing to do.
        let before = changes(conn);
        svc.execute(
            "INSERT INTO shares (id, folder_id) VALUES ('sh2', 'f1')",
            &[],
        )
        .unwrap();
        assert!(changes(conn) > before);
        heal_unconverted_sync_tables(conn, &failures);
        assert!(failures.tables().is_empty());
    }

    /// The setup notice stays until the migration's whole setup is in place, not just the
    /// conversion: a heal that converts the table while its index is missing keeps it, and
    /// so does a table already converted (a run that failed after the conversion, at its
    /// indexes). Once the index is there too, the next heal clears it.
    #[test]
    fn drain_heal_clears_the_setup_notice_only_once_the_migration_s_setup_is_complete() {
        const WITH_INDEX: &str = "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, \
             folder_id TEXT NOT NULL, note TEXT); \
             CREATE INDEX IF NOT EXISTS idx_shares_folder ON shares(folder_id)";
        let (_dir, path, svc) = live_db_with_unconverted_shares(SHARES_TABLE);
        let failures = crate::db_service::SyncTableSetupFailures::new();
        failures.add(shares_migration(WITH_INDEX));
        let db = CrsqlDb::open(&path).unwrap();
        let conn = db.conn();

        heal_unconverted_sync_tables(conn, &failures);
        assert!(schema::is_crr(conn, "shares").unwrap());
        assert_eq!(
            failures.tables(),
            vec!["shares"],
            "converted, index missing"
        );
        heal_unconverted_sync_tables(conn, &failures);
        assert_eq!(
            failures.tables(),
            vec!["shares"],
            "a CRR, index still missing"
        );

        svc.execute(
            "CREATE INDEX IF NOT EXISTS idx_shares_folder ON shares(folder_id)",
            &[],
        )
        .unwrap();
        heal_unconverted_sync_tables(conn, &failures);
        assert!(
            failures.tables().is_empty(),
            "everything it declares is in place"
        );
    }

    /// The same pass on a HEALTHY device (Mac-shaped: cut over at the full 14-column
    /// shape) heals nothing and leaves sync state — site id, db_version, watermarks —
    /// untouched, so it can run unconditionally at every boot.
    #[test]
    fn boot_heal_is_inert_on_a_healthy_device() {
        let (_dir, path, svc) = migration_chain_fixture(true);
        perform_cutover(&path, &svc).expect("cutover at the 14-column shape");

        let db = CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        let site: Vec<u8> = conn
            .query_row("SELECT crsql_site_id()", [], |r| r.get(0))
            .unwrap();
        let version: i64 = conn
            .query_row("SELECT crsql_db_version()", [], |r| r.get(0))
            .unwrap();

        assert!(
            schema::heal_stale_crr_triggers(conn).unwrap().is_empty(),
            "a healthy device must have nothing to heal"
        );
        heal_crr_trigger_arity(conn);

        assert_eq!(
            conn.query_row("SELECT crsql_site_id()", [], |r| r.get::<_, Vec<u8>>(0))
                .unwrap(),
            site
        );
        assert_eq!(
            conn.query_row("SELECT crsql_db_version()", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            version
        );
        assert_eq!(state::push_watermark(conn).unwrap(), 0);
        drop(db);
        svc.execute("UPDATE segments SET text = 'fine' WHERE id = 'g1'", &[])
            .expect("edits keep working on a healthy device");
    }

    #[test]
    fn cutover_full_sequence_preserves_data_fts_and_prepares_crr() {
        let (_dir, path, svc) = cutover_fixture();
        assert!(!crr_prepared(&path), "starts non-CRR");
        let pre = synced_table_row_counts(&path).unwrap();

        perform_cutover(&path, &svc).expect("cutover");

        // Live DB is now CRR-prepared; the backup escape hatch exists.
        assert!(crr_prepared(&path), "live DB is now CRR");
        assert!(backup_db_path(&path).exists(), "pre-sync backup kept");

        // Row counts intact.
        assert_eq!(synced_table_row_counts(&path).unwrap(), pre);
        let rows = svc
            .select("SELECT count(*) AS c FROM sessions", &[])
            .unwrap();
        assert_eq!(rows[0]["c"], serde_json::json!(2));

        // FTS survives and MATCH works through the reopened pool.
        let hits = svc
            .select(
                "SELECT segment_id FROM segments_fts WHERE segments_fts MATCH 'searchable'",
                &[],
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["segment_id"], serde_json::json!("g1"));

        // Watermarks reset to zero on the new CRR live DB.
        let db = CrsqlDb::open(&path).unwrap();
        assert_eq!(state::push_watermark(db.conn()).unwrap(), 0);
        assert_eq!(state::pull_watermark(db.conn()).unwrap(), 0);
        drop(db);

        // Second run is a no-op (idempotency gate) — no error, still CRR.
        perform_cutover(&path, &svc).expect("second cutover is a no-op");
        assert!(crr_prepared(&path));
    }

    /// Gate G2 (ADR 0009): an agent reader issues calls the whole time the CRR cutover
    /// runs. The cutover completes, or aborts cleanly and succeeds on retry; no row is
    /// lost; and the reader only ever gets the library or "updating".
    #[test]
    fn cutover_completes_while_an_agent_reads() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use yapstack_library::{Error, Library, SessionQuery, View};

        let (_dir, path, svc) = cutover_fixture();
        let pre = all_user_table_row_counts(&path).unwrap();
        let library = Library::new(&path);
        let stop = Arc::new(AtomicBool::new(false));
        let (first_call, first_call_done) = std::sync::mpsc::channel();
        let reader = std::thread::spawn({
            let library = library.clone();
            let stop = stop.clone();
            move || {
                let (mut read, mut updating) = (0, 0);
                while !stop.load(Ordering::Acquire) {
                    match library.list_sessions(&View::default(), &SessionQuery::default()) {
                        Ok(page) => {
                            assert_eq!(page.items.len(), 2, "the reader sees the whole library");
                            read += 1;
                        }
                        Err(Error::Updating) => updating += 1,
                        Err(e) => panic!("the reader got {e}"),
                    }
                    if read + updating == 1 {
                        first_call.send(()).unwrap();
                    }
                }
                (read, updating)
            }
        });
        first_call_done.recv().unwrap();

        let mut aborted = 0;
        while let Err(e) = perform_cutover(&path, &svc) {
            assert!(
                e.starts_with("cutover could not quiesce") || e == LIBRARY_IN_USE,
                "only the checkpoint or a reader that stays open may abort: {e}"
            );
            aborted += 1;
            assert!(aborted < 20, "the cutover never got past the reader: {e}");
        }
        stop.store(true, Ordering::Release);
        reader.join().unwrap();

        assert!(crr_prepared(&path));
        assert_eq!(all_user_table_row_counts(&path).unwrap(), pre);
        let after = library
            .list_sessions(&View::default(), &SessionQuery::default())
            .expect("the reader works on the CRR database");
        assert_eq!(after.items.len(), 2);
    }

    /// A reader that opened the library before the cutover journal was written keeps the
    /// swap waiting until it closes, idle between statements or not, and a reader that opens
    /// while the hold lasts gets no rows.
    #[test]
    fn the_swap_waits_for_a_reader_that_is_already_open() {
        let (_dir, path, svc) = cutover_fixture();
        svc.close_for_swap().unwrap();
        let reader = yapstack_schema::open_read_only(&path).unwrap();
        let err = keep_readers_out(&path, Duration::from_millis(100))
            .expect_err("an open reader keeps the swap out");
        assert_eq!(
            err.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy)
        );

        let closes = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(reader);
        });
        let held = keep_readers_out(&path, Duration::from_secs(5))
            .expect("the swap goes ahead once the reader closes");
        closes.join().unwrap();

        let late = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        late.busy_timeout(Duration::from_millis(100)).unwrap();
        assert!(late
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get::<_, i64>(0))
            .is_err());
        drop(late);
        drop(held);
        svc.reopen().unwrap();
        assert_eq!(
            svc.select("SELECT count(*) AS c FROM sessions", &[])
                .unwrap()[0]["c"],
            serde_json::json!(2)
        );
    }

    /// A reader that stays open past the wait stops the cutover with the plain line, and the
    /// library is left as it was.
    #[test]
    fn a_reader_that_stays_open_stops_the_cutover_with_a_plain_line() {
        let (_dir, path, svc) = cutover_fixture();
        let reader = std::cell::RefCell::new(None);
        let err = cutover_with_steps(&path, &svc, &|step| {
            if step == CutoverStep::CaughtUp {
                *reader.borrow_mut() = Some(hold_open(&path));
            }
            Ok(())
        })
        .expect_err("the reader never closes");
        assert_eq!(err, LIBRARY_IN_USE);
        drop(reader.take());
        assert!(!crr_prepared(&path), "the live file is untouched");
        assert!(!cutover_journal_path(&path).exists());
        assert!(!cutover_staging_path(&path).exists());
        assert_eq!(library_value(&svc, "SELECT count(*) FROM sessions"), 2);
        perform_cutover(&path, &svc).expect("works once the reader is gone");
        assert!(crr_prepared(&path));
    }

    #[test]
    fn cutover_discards_legacy_copy_and_zeroes_watermarks() {
        let (_dir, path, svc) = cutover_fixture();
        // Simulate a device enabled under the OLD copy architecture: a stale
        // yapstack.sync.db with non-zero watermarks beside the live DB.
        let legacy = sync_db_path(&path);
        {
            let db = CrsqlDb::open(&legacy).unwrap();
            state::ensure_meta_table(db.conn()).unwrap();
            state::set_push_watermark(db.conn(), 137).unwrap();
            state::set_pull_watermark(db.conn(), 99).unwrap();
        }
        assert!(legacy.exists());

        perform_cutover(&path, &svc).expect("cutover");

        // Legacy copy discarded; new live CRR watermarks are zero.
        assert!(!legacy.exists(), "legacy copy removed");
        let db = CrsqlDb::open(&path).unwrap();
        assert_eq!(state::push_watermark(db.conn()).unwrap(), 0);
        assert_eq!(state::pull_watermark(db.conn()).unwrap(), 0);
    }

    /// Item 1 (fix): `reconcile_account_binding` — the tenant-keyed reset the SPEC places in
    /// `sync_enable` / boot OUTSIDE the CRR idempotency gate. This exercises the real seam the
    /// provided red test cannot (it drives `perform_cutover`, which has no session/tenant):
    /// a SWITCH to a different tenant resets the watermarks + records the new binding, while a
    /// re-enable on the SAME tenant PRESERVES the watermark (no wasteful full re-sync).
    #[test]
    fn reconcile_account_binding_resets_on_switch_and_preserves_same_account() {
        let (_dir, path, svc) = cutover_fixture();
        perform_cutover(&path, &svc).expect("cutover → CRR live DB");
        let tenant_a = Uuid::new_v4();
        let tenant_b = Uuid::new_v4();

        // First bind to A, then advance the watermarks as A syncs.
        reconcile_account_binding(&path, tenant_a).expect("first bind to A");
        {
            let db = CrsqlDb::open(&path).unwrap();
            assert!(
                state::get_meta(db.conn(), "relay_recovery_floor")
                    .unwrap()
                    .is_none(),
                "a first sign-in isn't a switch"
            );
            state::set_pull_watermark(db.conn(), 5000).unwrap();
            state::set_push_watermark(db.conn(), 4200).unwrap();
            state::set_meta(db.conn(), "pull_anchor", &format!("{tenant_a},1")).unwrap();
        }

        // Re-enable / re-boot on the SAME account A: the binding matches → NO reset.
        reconcile_account_binding(&path, tenant_a).expect("same-account reconcile");
        {
            let db = CrsqlDb::open(&path).unwrap();
            assert_eq!(
                state::pull_watermark(db.conn()).unwrap(),
                5000,
                "same-account re-enable must PRESERVE the pull watermark"
            );
            assert_eq!(
                state::push_watermark(db.conn()).unwrap(),
                4200,
                "same-account re-enable must PRESERVE the push watermark"
            );
        }

        // Switch to a DIFFERENT account B: tenant mismatch → reset to a clean slate + rebind.
        reconcile_account_binding(&path, tenant_b).expect("account switch A→B");
        {
            let db = CrsqlDb::open(&path).unwrap();
            assert_eq!(
                state::pull_watermark(db.conn()).unwrap(),
                0,
                "account switch must RESET the pull watermark"
            );
            assert_eq!(
                state::push_watermark(db.conn()).unwrap(),
                0,
                "account switch must RESET the push watermark"
            );
            assert!(
                state::get_meta(db.conn(), "pull_anchor").unwrap().is_none(),
                "the old account's relay history says nothing about the new one's"
            );
        }
    }

    #[test]
    fn what_is_too_big_to_sync_is_named() {
        let (_dir, path, svc) = cutover_fixture();
        perform_cutover(&path, &svc).expect("cutover → CRR live DB");
        let db = CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        conn.execute_batch(
            "INSERT INTO notes (id, session_id, content) VALUES ('n2', 's2', ''); \
             INSERT INTO note_versions (id, note_id, content) VALUES ('v2', 'n2', ''); \
             INSERT INTO sessions (id, title, source) VALUES ('s3', '', 'Mic'); \
             UPDATE notes SET content = hex(zeroblob(3000000)) WHERE id = 'n2'; \
             UPDATE note_versions SET content = hex(zeroblob(3000000)) WHERE id = 'v2'; \
             INSERT INTO notes (id, session_id, content) \
             VALUES ('n3', 's3', hex(zeroblob(3000000)));",
        )
        .unwrap();
        let cipher = ChangesetCipher::new(
            [7u8; 32],
            1,
            Uuid::nil(),
            SYNC_SCHEMA_VERSION,
            CRSQLITE_ENGINE_VERSION,
        );
        outbox::enqueue_local(conn, &cipher, Uuid::nil(), 1, 1).unwrap();
        assert_eq!(
            too_big_to_sync(conn),
            ["An earlier version of “Second”", "“Second”", "A note"]
        );
    }

    #[test]
    fn a_second_account_on_one_server_is_explained() {
        let refused = || {
            "relay error 409: {\"code\":\"conflict\",\"message\":\"client_id is already enrolled \
             under a different account\"}"
                .to_string()
        };
        let broken = || "relay error 500: {\"code\":\"internal\"}".to_string();
        for creating in [true, false] {
            let told = explain_second_account(refused(), creating, true);
            assert!(
                told.starts_with("This device already has another account"),
                "{told}"
            );
        }
        let told = explain_second_account(broken(), true, true);
        assert!(
            told.contains("If this device already has one there"),
            "{told}"
        );
        // Anything else is the server's own problem, and stays as it was.
        assert_eq!(explain_second_account(broken(), true, false), broken());
        assert_eq!(explain_second_account(broken(), false, true), broken());
        let taken = "relay error 409: {\"message\":\"email already registered\"}".to_string();
        assert_eq!(explain_second_account(taken.clone(), true, true), taken);
    }

    /// One library moves from account A to account B on another relay.
    #[tokio::test]
    async fn switching_account_sends_the_whole_library_and_none_of_the_old_upload_state() {
        use yapstack_sync::audio::{self, AudioSealContext, DrainStep};
        use yapstack_sync::transport::{MockRelay, SyncTransport};
        async fn sync(path: &Path, relay: &MockRelay, tenant: Uuid, device: u128) {
            let db = CrsqlDb::open(path).unwrap();
            let cipher = ChangesetCipher::new(
                [7u8; 32],
                1,
                tenant,
                SYNC_SCHEMA_VERSION,
                CRSQLITE_ENGINE_VERSION,
            );
            for _ in 0..3 {
                let r = outbox::drain_once(
                    db.conn(),
                    &cipher,
                    relay,
                    Uuid::from_u128(device),
                    SYNC_SCHEMA_VERSION as i32,
                    CRSQLITE_ENGINE_VERSION as i32,
                )
                .await
                .unwrap();
                assert!(r.first_transport_error().is_none(), "{r:?}");
            }
        }
        fn titles(path: &Path) -> Vec<String> {
            Connection::open(path)
                .unwrap()
                .prepare("SELECT title FROM sessions WHERE title <> '' ORDER BY title")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        }
        fn unreadable_change(seq: i64) -> yapstack_common::sync::PushRequest {
            yapstack_common::sync::PushRequest {
                changes: vec![yapstack_common::sync::PushChange {
                    client_id: Uuid::from_u128(99),
                    client_seq: seq,
                    ciphertext: "AAAA".into(),
                    schema_version: 1,
                    engine_version: 1,
                }],
            }
        }
        async fn upload_all(path: &Path, relay: &MockRelay, tenant: Uuid) -> Vec<String> {
            let db = CrsqlDb::open(path).unwrap();
            let conn = db.conn();
            audio::ensure_queue_table(conn).unwrap();
            audio::backfill_walk(conn, |p: &str, _: &str| Path::new(p).exists()).unwrap();
            let ctx = AudioSealContext {
                vault_key: [7u8; 32],
                tenant_id: *tenant.as_bytes(),
                epoch: 1,
            };
            let temp = path.with_file_name("audio-upload-tmp");
            let mut sent = Vec::new();
            loop {
                let open = |p: &str, _: &str| std::fs::File::open(p);
                match audio::drain_one(conn, relay, &ctx, &temp, &open)
                    .await
                    .unwrap()
                {
                    DrainStep::Uploaded { part_id, .. } => sent.push(part_id),
                    DrainStep::Idle => break,
                    other => panic!("{other:?}"),
                }
            }
            sent.sort();
            sent
        }

        let (tenant_a, tenant_b) = (Uuid::from_u128(0xA), Uuid::from_u128(0xB));
        let (relay_a, relay_b) = (MockRelay::new(), MockRelay::new());
        let (dir, path, svc) = cutover_fixture();
        perform_cutover(&path, &svc).unwrap();
        let (_peer_dir, peer, peer_svc) = cutover_fixture();
        perform_cutover(&peer, &peer_svc).unwrap();
        // One recording made here, one made and one only listed by the other device.
        let [mine, theirs, elsewhere] = [1u128, 2, 3].map(|n| Uuid::from_u128(n).to_string());
        let wav = dir.path().join("mine.wav");
        std::fs::write(&wav, b"mine").unwrap();
        let record = |db: &Path, part: &str, title: &str, file: &str| {
            let db = CrsqlDb::open(db).unwrap();
            db.conn()
                .execute(
                    "INSERT INTO sessions (id, title, source) VALUES (?1, ?2, 'Mic')",
                    [part, title],
                )
                .unwrap();
            db.conn()
                .execute(
                    "INSERT INTO session_audio_parts (id, session_id, part_index, file_path, \
                     format, duration_seconds, sample_rate) VALUES (?1, ?1, 0, ?2, 'wav', 1, 16000)",
                    [part, file],
                )
                .unwrap();
        };
        record(&path, &mine, "Mine", wav.to_str().unwrap());
        record(&peer, &theirs, "Theirs", "/other-device/theirs.wav");
        record(
            &peer,
            &elsewhere,
            "Elsewhere",
            "/other-device/elsewhere.wav",
        );

        assert_eq!(account_switch(&path, tenant_a), Ok(None), "a first account");
        reconcile_account_binding(&path, tenant_a).unwrap();
        sync(&peer, &relay_a, tenant_a, 2).await;
        relay_a.push(unreadable_change(1)).await.unwrap();
        sync(&path, &relay_a, tenant_a, 1).await;
        assert_eq!(
            upload_all(&path, &relay_a, tenant_a).await,
            std::slice::from_ref(&mine)
        );
        let cache = fetch_cache_dir(&path);
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join(format!("{theirs}.wav")), b"theirs").unwrap();

        // Asked first, the app names the one recording that can't come along.
        let left = |recordings_left| Ok(Some(AccountSwitchDto { recordings_left }));
        assert_eq!(account_switch(&path, tenant_a), Ok(None), "no switch");
        assert_eq!(account_switch(&path, tenant_b), left(Some(1)));
        let copy = cache.join(format!("{elsewhere}.wav"));
        std::fs::write(&copy, b"elsewhere").unwrap();
        assert_eq!(account_switch(&path, tenant_b), left(Some(0)));
        std::fs::rename(&copy, dir.path().join("elsewhere.wav")).unwrap();
        // A downloads folder that can't be read: no guess.
        let aside = dir.path().join("cache-aside");
        std::fs::rename(&cache, &aside).unwrap();
        std::fs::write(&cache, b"").unwrap();
        assert_eq!(account_switch(&path, tenant_b), left(None));
        std::fs::rename(&cache, dir.path().join("not-a-folder")).unwrap();
        std::fs::rename(&aside, &cache).unwrap();

        relay_b.push(unreadable_change(1)).await.unwrap();
        reconcile_account_binding(&path, tenant_b).unwrap();
        {
            let db = CrsqlDb::open(&path).unwrap();
            assert_eq!(outbox::crypto_quarantine_pending(db.conn()).unwrap(), 0);
            assert!(
                !audio::backfill_walk_completed(db.conn()).unwrap(),
                "not all here until this device's recordings are looked up again"
            );
        }
        let download = cache.join(format!("{theirs}.wav"));
        clear_downloads(&path).unwrap();
        assert!(
            download.exists(),
            "the only copy on its way to the new account"
        );
        sync(&path, &relay_b, tenant_b, 1).await;
        assert_eq!(
            upload_all(&path, &relay_b, tenant_b).await,
            [mine, theirs],
            "every recording on this device"
        );
        clear_downloads(&path).unwrap();
        assert!(!download.exists(), "sent, so it can go");
        {
            let db = CrsqlDb::open(&path).unwrap();
            assert_eq!(outbox::crypto_quarantine_pending(db.conn()).unwrap(), 1);
        }

        let (_new_dir, new_device, new_svc) = cutover_fixture();
        perform_cutover(&new_device, &new_svc).unwrap();
        sync(&new_device, &relay_b, tenant_b, 3).await;
        assert!(titles(&path).contains(&"Theirs".to_string()));
        assert_eq!(titles(&new_device), titles(&path));
    }

    /// Progress shows syncing while a push is in flight, not only once it has landed: the
    /// status poll reads the published progress mid-cycle. The "last synced" time from before
    /// is kept, and once the push is done the cycle's pull no longer reads as syncing.
    #[tokio::test]
    async fn progress_shows_syncing_while_a_push_is_in_flight() {
        use yapstack_sync::transport::MockRelay;
        static PUBLISHED: PubCell<DrainProgress> = PubCell::new();

        let (_dir, path, svc) = cutover_fixture();
        perform_cutover(&path, &svc).unwrap();
        let db = CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        let relay = MockRelay::new();
        let cipher = ChangesetCipher::new(
            [7u8; 32],
            1,
            Uuid::nil(),
            SYNC_SCHEMA_VERSION,
            CRSQLITE_ENGINE_VERSION,
        );
        PUBLISHED.set(DrainProgress {
            last_success: Some("before".into()),
            ..Default::default()
        });
        let mut in_flight = Vec::new();
        let mut after_push = Vec::new();
        let mut recovery_tip = None;
        let mut publish = cycle_progress(conn, &PUBLISHED, Some(0), &mut recovery_tip, |_| ());
        let report = outbox::drain_once_with_progress(
            conn,
            &cipher,
            &relay,
            Uuid::from_u128(1),
            SYNC_SCHEMA_VERSION as i32,
            CRSQLITE_ENGINE_VERSION as i32,
            &mut |p| {
                publish(p);
                match p {
                    outbox::Progress::Pushing { .. } => in_flight.push(PUBLISHED.get()),
                    outbox::Progress::Pulling { .. } => after_push.push(PUBLISHED.get()),
                    outbox::Progress::Applied(_) => {}
                }
            },
        )
        .await
        .unwrap();
        drop(publish);
        assert!(report.first_transport_error().is_none(), "{report:?}");
        assert!(report.pushed > 0, "this device's own changes go up");

        assert!(
            !in_flight.is_empty(),
            "the push was reported before it went up"
        );
        for shown in &in_flight {
            assert!(shown.syncing && shown.pending_entries > 0, "{shown:?}");
            assert_eq!(shown.last_success.as_deref(), Some("before"));
        }
        for shown in &after_push {
            assert!(!shown.syncing && shown.pending_entries == 0, "{shown:?}");
        }
    }

    /// A cycle that sends this device back to the start reports the distance from there at
    /// once, and less after each page, for both ways a recovery begins. An ordinary catch-up
    /// from a stale tip (after a night asleep) still reads as catching up on every page.
    #[tokio::test]
    async fn pulling_everything_again_shows_how_far_there_is_to_go() {
        use yapstack_common::sync::{PushChange, PushRequest};
        use yapstack_sync::transport::{MockRelay, SyncTransport};
        static PUBLISHED: PubCell<DrainProgress> = PubCell::new();

        let (_dir, path, svc) = cutover_fixture();
        perform_cutover(&path, &svc).unwrap();
        let db = CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        let relay = MockRelay::new();
        // What the changes hold doesn't matter here, only how many pages they fill.
        relay
            .push(PushRequest {
                changes: (1..=1_200)
                    .map(|client_seq| PushChange {
                        client_id: Uuid::from_u128(9),
                        client_seq,
                        ciphertext: "AAAA".into(),
                        schema_version: 1,
                        engine_version: 1,
                    })
                    .collect(),
            })
            .await
            .unwrap();
        let cipher = ChangesetCipher::new(
            [7u8; 32],
            1,
            Uuid::nil(),
            SYNC_SCHEMA_VERSION,
            CRSQLITE_ENGINE_VERSION,
        );
        // Runs one cycle from "up to date" and returns what was published during it.
        let cycle = |last_tip: i64| {
            let (relay, cipher) = (&relay, &cipher);
            async move {
                PUBLISHED.set(DrainProgress {
                    last_success: Some("before".into()),
                    ..Default::default()
                });
                let mut shown = Vec::new();
                let mut recovery_tip = None;
                let mut publish =
                    cycle_progress(conn, &PUBLISHED, Some(last_tip), &mut recovery_tip, |_| ());
                let report = outbox::drain_once_with_progress(
                    conn,
                    cipher,
                    relay,
                    Uuid::from_u128(1),
                    SYNC_SCHEMA_VERSION as i32,
                    CRSQLITE_ENGINE_VERSION as i32,
                    &mut |p| {
                        publish(p);
                        if matches!(p, outbox::Progress::Pulling { .. }) {
                            let now = PUBLISHED.get();
                            assert!(now.catching_up && !now.syncing, "{now:?}");
                            shown.push(now.pull_behind as i64);
                        }
                    },
                )
                .await
                .unwrap();
                drop(publish);
                assert!(report.first_transport_error().is_none(), "{report:?}");
                (shown, recovery_tip)
            }
        };
        // The tip this device knew before it slept says it had everything; each page still
        // reads as catching up (checked in `cycle`), just without a count.
        let first = cycle(0).await;
        assert!(first.1.is_none(), "an ordinary pull isn't a recovery");
        assert_eq!(first.0, [0, 0], "two more pages after the first");
        let tip = state::pull_watermark(conn).unwrap();
        assert!(tip > 1_200, "this device's own changes follow");

        // A library an older build synced has no record of the relay's history.
        conn.execute(
            "DELETE FROM _yapstack_sync_meta WHERE key='pull_anchor'",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM _yapstack_relay_checkpoints", [])
            .unwrap();
        conn.execute("DELETE FROM temp._yapstack_relay_checked", [])
            .unwrap();
        // The last known tip can be one the relay no longer has.
        let (shown, seen) = cycle(tip + 500).await;
        assert_eq!(shown, [tip, tip - 500, tip - 1_000]);
        assert_eq!(seen, Some(tip));

        // A change the relay confirmed and then lost is noticed at the end of a pull.
        conn.execute(
            "INSERT INTO _yapstack_unreturned_acks (client_seq, changeset_seq) VALUES (999, ?1)",
            [tip + 1],
        )
        .unwrap();
        conn.execute("DELETE FROM _yapstack_relay_checkpoints", [])
            .unwrap();
        assert_eq!(cycle(tip).await.0, [tip, tip - 500, tip - 1_000]);
    }

    /// ADR 0006 §5.4: an account switch resets the push watermark, so the whole history is
    /// captured again for the new workspace. Rows of a post-cutover table are captured at
    /// their table's level (held until the new workspace's floor reaches it), and the floor
    /// the old workspace reached doesn't carry over: the new one starts from nothing.
    #[test]
    fn account_switch_recaptures_gated_rows_at_their_level_and_starts_the_floor_from_nothing() {
        let (_dir, path, svc) = cutover_fixture();
        perform_cutover(&path, &svc).expect("cutover → CRR live DB");
        let (tenant_a, tenant_b) = (Uuid::new_v4(), Uuid::new_v4());
        let levels = yapstack_common::sync::SyncCapabilityLevels {
            required_sync_capability: 1,
            requested_sync_capability: 1,
        };
        let db = CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        conn.execute_batch(
            "CREATE TABLE t_new (id TEXT PRIMARY KEY, v TEXT); \
             INSERT INTO t_new VALUES ('n1', 'gated');",
        )
        .unwrap();
        schema::ensure_crr(conn, "t_new").unwrap();
        reconcile_account_binding(&path, tenant_a).unwrap();
        state::record_relay_capability(conn, tenant_a, levels).unwrap();

        reconcile_account_binding(&path, tenant_b).expect("account switch A→B");
        let cipher = ChangesetCipher::new(
            [7u8; 32],
            1,
            tenant_b,
            SYNC_SCHEMA_VERSION,
            CRSQLITE_ENGINE_VERSION,
        );
        outbox::ensure_outbox_table(conn).unwrap();
        let captured = outbox::enqueue_local(
            conn,
            &cipher,
            Uuid::new_v4(),
            SYNC_SCHEMA_VERSION as i32,
            CRSQLITE_ENGINE_VERSION as i32,
        )
        .unwrap();
        assert!(!captured.is_empty(), "the history is captured again");
        let entry_levels: Vec<i32> = conn
            .prepare("SELECT required_sync_capability FROM _yapstack_outbox ORDER BY client_seq")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        assert!(entry_levels.contains(&0), "the cutover history ships at 0");
        assert_eq!(
            entry_levels.iter().max(),
            Some(&schema::table_sync_capability("t_new")),
            "the t_new row is held at its table's level: {entry_levels:?}"
        );
        assert_eq!(state::relay_capability(conn, tenant_b).unwrap(), None);
        assert_eq!(
            state::relay_capability(conn, tenant_a).unwrap(),
            Some(levels),
            "kept for workspace A, never read for B"
        );
    }

    /// Where those tests keep the signed-in session, instead of the owner's.
    fn use_test_store() {
        assert_eq!(DEV_STORE_DIR.get_or_init(fallback_dir), &fallback_dir());
    }

    /// One request: its head in lower case, and its body.
    fn read_request(sock: &mut std::io::BufReader<std::net::TcpStream>) -> (String, String) {
        use std::io::{BufRead, Read};
        let (mut head, mut length) = (String::new(), 0);
        loop {
            let mut line = String::new();
            if sock.read_line(&mut line).unwrap() <= 2 {
                break;
            }
            let line = line.to_lowercase();
            if let Some(n) = line.strip_prefix("content-length:") {
                length = n.trim().parse().unwrap();
            }
            head.push_str(&line);
        }
        let mut body = vec![0; length];
        sock.read_exact(&mut body).unwrap();
        (head, String::from_utf8(body).unwrap())
    }

    fn write_reply(sock: &mut std::net::TcpStream, status: &str, body: &str) {
        use std::io::Write;
        let _ = write!(
            sock,
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
             date: {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            chrono::Utc::now().to_rfc2822(),
            body.len()
        );
    }

    mod waiting_for_approval {
        use super::*;
        use std::io::BufReader;
        use std::net::TcpListener;

        #[derive(Default)]
        struct Relay {
            /// How many times the sign-in was renewed; tokens are numbered by it.
            renewals: u32,
            ended: bool,
            approved: bool,
            /// Runs while a renewal is being answered.
            meanwhile: Option<Box<dyn Fn() + Send>>,
            /// Runs while the device list is being answered.
            while_listing: Option<Box<dyn Fn() + Send>>,
            listed: u32,
            /// Takes renewals and never answers them.
            silent: bool,
            /// Refuses the renewed tokens too.
            refuses: bool,
        }

        fn serve(me: Uuid) -> (String, Arc<Mutex<Relay>>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let relay = Arc::new(Mutex::new(Relay::default()));
            let shared = relay.clone();
            std::thread::spawn(move || {
                let mut unanswered = Vec::new();
                for sock in listener.incoming() {
                    let mut sock = BufReader::new(sock.unwrap());
                    let (head, body) = read_request(&mut sock);
                    let mut relay = shared.lock().unwrap();
                    let renewing = head.starts_with("post /auth/refresh");
                    if renewing && relay.silent {
                        unanswered.push(sock);
                        continue;
                    }
                    let reply = if renewing {
                        if !body.contains(&format!("\"refresh-{}", relay.renewals)) {
                            relay.ended = true;
                        }
                        if let Some(f) = &relay.meanwhile {
                            f();
                        }
                        (!relay.ended).then(|| {
                            relay.renewals += 1;
                            serde_json::json!({
                                "access_token": format!("access-{}", relay.renewals),
                                "refresh_token": format!("refresh-{}", relay.renewals),
                                "tenant_id": Uuid::nil(),
                            })
                        })
                    } else {
                        relay.listed += 1;
                        if let Some(f) = &relay.while_listing {
                            f();
                        }
                        let valid = head.contains("bearer access-")
                            && !head.contains("bearer access-0\r")
                            && !relay.refuses;
                        valid.then(|| {
                            serde_json::json!({ "devices": [{
                                "client_id": me,
                                "ed25519_pub": "",
                                "label": "This Mac",
                                "status": if relay.approved { "active" } else { "pending" },
                                "added_at": "",
                            }]})
                        })
                    };
                    drop(relay);
                    let (status, body) = match reply {
                        Some(json) => ("200 OK", json.to_string()),
                        None => ("401 Unauthorized", "{}".to_string()),
                    };
                    write_reply(sock.get_mut(), status, &body);
                }
            });
            (url, relay)
        }

        fn sign_in(url: String) -> Session {
            let session = Session {
                server_url: url,
                email: "waiting@example.com".into(),
                vault_key_b64: B64.encode([1u8; 32]),
                epoch: 0,
                tenant_id: Uuid::nil(),
                bearer: "access-0".into(),
                refresh_token: Some("refresh-0".into()),
                device_fingerprint: None,
                sync_enabled: false,
                client_id: Uuid::from_u128(7),
                device_sk_b64: B64.encode([7u8; 32]),
                salt_enc_b64: None,
                roster_counter: 0,
                roster_fingerprint: None,
            };
            store_session(&session).unwrap();
            session
        }

        /// One test, because the signed-in session is shared by the whole process.
        #[tokio::test]
        async fn the_sign_in_is_renewed_so_approval_is_noticed_and_sync_can_start() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            let me = Uuid::from_u128(7);

            let (url, relay) = serve(me);
            let expired = sign_in(url);
            // The wizard polls every 3 s and the Sync page has its own poll.
            let (a, b) = tokio::join!(build_status_dto(&expired), build_status_dto(&expired));
            for status in [a, b] {
                assert_eq!(status.last_error, None);
                assert_eq!(status.roster.len(), 1);
                assert!(status.roster[0].is_self && status.roster[0].pending);
            }
            assert!(!relay.lock().unwrap().ended);

            // Approved, with sync still off: neither the Sync page nor turning it on fails.
            relay.lock().unwrap().approved = true;
            let status = build_status_dto(&expired).await;
            assert_eq!(status.last_error, None);
            assert!(status.roster[0].is_self && !status.roster[0].pending);
            require_approved(&expired).await.unwrap();
            assert!(!relay.lock().unwrap().ended);

            // A relay that won't renew it is a state of its own, until the next sign-in.
            let (url, relay) = serve(me);
            let expired = sign_in(url);
            relay.lock().unwrap().ended = true;
            let status = build_status_dto(&expired).await;
            assert_eq!(status.phase, "auth_expired");
            assert_eq!(status.last_error.as_deref(), Some(SIGN_IN_EXPIRED));
            assert_eq!(
                require_approved(&expired).await,
                Err(SIGN_IN_EXPIRED.to_string())
            );
            let status = build_status_dto(&sign_in(serve(me).0)).await;
            assert_eq!(status.phase, "connecting");

            // Signing out while a renewal is on its way stays signed out.
            let (url, relay) = serve(me);
            let expired = sign_in(url);
            relay.lock().unwrap().meanwhile = Some(Box::new(|| clear_session().unwrap()));
            assert!(build_status_dto(&expired).await.last_error.is_some());
            assert!(load_session().unwrap().is_none());

            // Signing in on another server meanwhile doesn't mix the two up, whether that comes
            // before the renewal, which then isn't needed, or during it.
            let (new_url, new_relay) = serve(me);
            let newer = Session {
                server_url: new_url,
                tenant_id: Uuid::from_u128(1),
                bearer: "newer".into(),
                refresh_token: Some("refresh-0-newer".into()),
                ..sign_in(String::new())
            };
            let sign_in_there = || -> Option<Box<dyn Fn() + Send>> {
                let newer = newer.clone();
                Some(Box::new(move || store_session(&newer).unwrap()))
            };
            let (url, relay) = serve(me);
            let expired = sign_in(url);
            relay.lock().unwrap().while_listing = sign_in_there();
            assert!(build_status_dto(&expired).await.last_error.is_some());
            assert_eq!(new_relay.lock().unwrap().renewals, 0);
            assert_eq!(
                relay.lock().unwrap().listed,
                1,
                "the new token never reaches the old server"
            );

            let (url, relay) = serve(me);
            let expired = sign_in(url);
            relay.lock().unwrap().meanwhile = sign_in_there();
            assert!(build_status_dto(&expired).await.last_error.is_some());
            assert_eq!(relay.lock().unwrap().renewals, 1);
            let kept = load_session().unwrap().unwrap();
            assert_eq!(
                (kept.bearer, kept.refresh_token),
                (newer.bearer, newer.refresh_token)
            );

            // A server that takes the renewal and never answers doesn't hold everyone up.
            let (url, relay) = serve(me);
            let expired = sign_in(url);
            relay.lock().unwrap().silent = true;
            let both =
                async { tokio::join!(build_status_dto(&expired), require_approved(&expired)) };
            let (status, enable) = tokio::time::timeout(Duration::from_secs(30), both)
                .await
                .expect("both give up");
            assert!(status.last_error.is_some() && enable.is_err());
            assert!(load_session().unwrap().unwrap().refresh_token.is_some());
            clear_session().unwrap();
        }

        /// With sync on, a token running out is no news, and everything else still is.
        #[tokio::test]
        async fn with_sync_on_only_a_real_failure_shows() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            DRAIN_HEALTH.reset();
            let me = Uuid::from_u128(7);
            let syncing = |url: String| {
                let session = Session {
                    sync_enabled: true,
                    ..sign_in(url)
                };
                store_session(&session).unwrap();
                session
            };

            let (url, relay) = serve(me);
            relay.lock().unwrap().approved = true;
            let status = build_status_dto(&syncing(url)).await;
            assert_eq!(
                (status.phase.as_str(), status.last_error),
                ("connected", None)
            );
            assert_eq!(status.roster.len(), 1);
            assert_eq!(relay.lock().unwrap().renewals, 1);

            // The renewal is refused.
            let (url, relay) = serve(me);
            relay.lock().unwrap().ended = true;
            let status = build_status_dto(&syncing(url)).await;
            assert_eq!(status.phase, "auth_expired");

            // The renewed token is refused as well. It doesn't keep trying.
            let (url, relay) = serve(me);
            relay.lock().unwrap().refuses = true;
            let status = build_status_dto(&syncing(url)).await;
            assert!(status.last_error.unwrap().starts_with("relay error 401"));
            assert_eq!(relay.lock().unwrap().renewals, 1);

            // The relay is down.
            let gone = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", gone.local_addr().unwrap());
            drop(gone);
            let status = build_status_dto(&syncing(url)).await;
            assert_eq!(status.phase, "connected");
            assert!(status.last_error.is_some());
            clear_session().unwrap();
        }
    }

    mod removed_device {
        use super::*;
        use std::io::{BufReader, Read, Write};
        use std::net::TcpListener;

        /// What the relay does with this device.
        struct Relay {
            status: &'static str,
            refuses_reads: bool,
            refuses_writes: bool,
            signed_out: bool,
            changes: Vec<serde_json::Value>,
            asked: Vec<String>,
            open_streams: usize,
            /// The access token it takes. A stream opened with another one ends.
            token: &'static str,
            /// Set for renewed tokens that say when they run out, instead of `token`.
            renewals: Option<Renewals>,
        }

        /// The first `refused` renewed tokens are refused once a push or pull has used them
        /// `after` times. The clock moves `secs` ahead just before.
        #[derive(Default)]
        struct Renewals {
            refused: usize,
            after: usize,
            secs: u64,
            /// The device is removed meanwhile, so only the first renewal works.
            then_removed: bool,
            token: String,
            made: usize,
            used: usize,
        }

        impl Renewals {
            fn renew(&mut self) -> (&'static str, serde_json::Value) {
                use serde_json::json;
                if self.then_removed && self.made > 0 {
                    return ("401 Unauthorized", json!({ "code": "device_removed" }));
                }
                (self.made, self.used) = (self.made + 1, 0);
                let exp = chrono::Utc::now().timestamp() + 15 * 60;
                let claims = json!({ "exp": exp, "n": self.made }).to_string();
                let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
                self.token = format!("h.{}.s", b64.encode(claims));
                let tokens = json!({
                    "access_token": self.token,
                    "refresh_token": "refresh",
                    "tenant_id": Uuid::nil(),
                });
                ("200 OK", tokens)
            }

            fn takes(&mut self, path: &str, head: &str) -> bool {
                let token = self.token.to_lowercase();
                if token.is_empty() || !head.contains(&format!("bearer {token}\r\n")) {
                    return false;
                }
                if !matches!(path, "/sync/push" | "/sync/pull") || self.made > self.refused {
                    return true;
                }
                self.used += 1;
                if self.used == self.after + 1 {
                    TEST_CLOCK_AHEAD.fetch_add(self.secs, Ordering::SeqCst);
                }
                self.used <= self.after
            }
        }

        type Shared = Arc<Mutex<Relay>>;

        impl Relay {
            fn reply(
                &mut self,
                path: &str,
                since: usize,
                body: &str,
            ) -> (&'static str, serde_json::Value) {
                use serde_json::json;
                let refused = match path {
                    "/sync/pull" | "/sync/completeness" | "/sync/stream" => self.refuses_reads,
                    "/sync/push" | "/audio/presign" => self.refuses_writes,
                    _ => false,
                };
                if self.signed_out {
                    return ("401 Unauthorized", json!({}));
                }
                if refused {
                    return ("403 Forbidden", json!({ "code": "forbidden" }));
                }
                let max = self.changes.len();
                let body = match path {
                    "/auth/refresh" => json!({
                        "access_token": self.token,
                        "refresh_token": "refresh",
                        "tenant_id": Uuid::nil(),
                    }),
                    "/devices" => json!({ "devices": [{
                        "client_id": Uuid::from_u128(7),
                        "ed25519_pub": "",
                        "label": "This Mac",
                        "status": self.status,
                        "added_at": "",
                    }]}),
                    "/sync/push" => {
                        let sent: serde_json::Value = serde_json::from_str(body).unwrap();
                        let mut acks = Vec::new();
                        for change in sent["changes"].as_array().unwrap() {
                            let mut ack = change.clone();
                            ack["changeset_seq"] = json!(self.changes.len() + 1);
                            ack["deduplicated"] = json!(false);
                            ack["committed_at"] = json!("");
                            self.changes.push(ack.clone());
                            acks.push(ack);
                        }
                        json!({ "acks": acks, "max_changeset_seq": self.changes.len() })
                    }
                    "/sync/pull" => json!({
                        "changes": self.changes[since.min(max)..],
                        "next_seq": max,
                        "has_more": false,
                    }),
                    "/sync/completeness" => json!({
                        "max_changeset_seq": max,
                        "count": max,
                        "contiguous": true,
                        "per_client": [],
                    }),
                    _ => return ("404 Not Found", json!({})),
                };
                ("200 OK", body)
            }
        }

        fn serve(relay: Relay) -> (String, Shared) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let relay = Arc::new(Mutex::new(relay));
            let shared = relay.clone();
            std::thread::spawn(move || {
                for sock in listener.incoming() {
                    let mut sock = BufReader::new(sock.unwrap());
                    let (head, body) = read_request(&mut sock);
                    let path = head.split([' ', '?']).nth(1).unwrap().to_string();
                    let since = head.split("since=").nth(1).map_or(0, |rest| {
                        let digits = rest.split(|c: char| !c.is_ascii_digit()).next();
                        digits.unwrap().parse().unwrap()
                    });
                    let mut relay = shared.lock().unwrap();
                    relay.asked.push(path.clone());
                    let token = relay.token;
                    if let (Some(renewals), "/auth/refresh") = (&mut relay.renewals, &*path) {
                        let (status, body) = renewals.renew();
                        drop(relay);
                        write_reply(sock.get_mut(), status, &body.to_string());
                        continue;
                    }
                    let taken = match &mut relay.renewals {
                        Some(renewals) => renewals.takes(&path, &head),
                        None => head.contains(&format!("authorization: bearer {token}\r\n")),
                    };
                    let expired = path != "/auth/refresh" && !taken;
                    if expired {
                        drop(relay);
                        write_reply(sock.get_mut(), "401 Unauthorized", "{}");
                        continue;
                    }
                    if path == "/sync/stream" && !relay.refuses_reads && !relay.signed_out {
                        // Stays open until the app hangs up or the token changes.
                        relay.open_streams += 1;
                        let shared = shared.clone();
                        std::thread::spawn(move || {
                            let _ = sock.get_mut().write_all(
                                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n",
                            );
                            let wait = Some(Duration::from_millis(50));
                            sock.get_mut().set_read_timeout(wait).unwrap();
                            while shared.lock().unwrap().token == token
                                && sock.read(&mut [0; 1]).is_err_and(|e| {
                                    use std::io::ErrorKind::{TimedOut, WouldBlock};
                                    matches!(e.kind(), TimedOut | WouldBlock)
                                })
                            {}
                            shared.lock().unwrap().open_streams -= 1;
                        });
                        continue;
                    }
                    let (status, body) = relay.reply(&path, since, &body);
                    drop(relay);
                    write_reply(sock.get_mut(), status, &body.to_string());
                }
            });
            (url, relay)
        }

        /// This device with sync on, and a recording it hasn't sent yet.
        struct Device {
            session: Session,
            drain: DrainHandle,
            _dir: tempfile::TempDir,
        }

        /// Also when a test fails, so its drain can't upset the next one.
        impl Drop for Device {
            fn drop(&mut self) {
                self.drain.stop();
                let _ = clear_session();
                reset_published_lane_state(None);
            }
        }

        fn start(url: String) -> Device {
            start_with(url, 0)
        }

        /// With `long` transcripts that don't compress, so a push takes few of them at a time.
        fn start_with(url: String, long: usize) -> Device {
            let (dir, path, svc) = cutover_fixture();
            for i in 0..long {
                let text: String = (0..12_000)
                    .map(|_| Uuid::new_v4().simple().to_string())
                    .collect();
                svc.execute(
                    "INSERT INTO segments \
                     (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds) \
                     VALUES (?1, 's1', 'Mic', ?2, 0, 1)",
                    &[
                        serde_json::json!(format!("long{i}")),
                        serde_json::json!(text),
                    ],
                )
                .unwrap();
            }
            // In a folder it records into, named after its session, so it is this device's own.
            let folder = dir.path().canonicalize().unwrap();
            let wav = folder.join("22222222222222222222222222222222.0.wav");
            std::fs::write(&wav, [0; 64]).unwrap();
            svc.execute(
                "CREATE TABLE IF NOT EXISTS audio_save_locations (dir TEXT PRIMARY KEY, registered_at TEXT)",
                &[],
            )
            .unwrap();
            svc.execute(
                "INSERT INTO audio_save_locations (dir) VALUES (?1)",
                &[serde_json::json!(folder)],
            )
            .unwrap();
            svc.execute(
                "INSERT INTO sessions (id, title, source) \
                 VALUES ('22222222222222222222222222222222', 'Recorded', 'Mic')",
                &[],
            )
            .unwrap();
            svc.execute(
                "INSERT INTO session_audio_parts (id, session_id, part_index, file_path, format, \
                 duration_seconds, sample_rate, created_at) \
                 VALUES ('11111111111111111111111111111111', \
                 '22222222222222222222222222222222', 0, ?1, 'wav', 1, 16000, '')",
                &[serde_json::json!(wav)],
            )
            .unwrap();
            perform_cutover(&path, &svc).unwrap();
            let session = Session {
                server_url: url,
                email: "removed@example.com".into(),
                vault_key_b64: B64.encode([1u8; 32]),
                epoch: 0,
                tenant_id: Uuid::nil(),
                bearer: "access".into(),
                refresh_token: Some("refresh".into()),
                device_fingerprint: None,
                sync_enabled: true,
                client_id: Uuid::from_u128(7),
                device_sk_b64: B64.encode([7u8; 32]),
                salt_enc_b64: None,
                roster_counter: 0,
                roster_fingerprint: None,
            };
            store_session(&session).unwrap();
            let drain = spawn_drain(
                |_| {},
                None,
                path,
                session.server_url.clone(),
                session.bearer.clone(),
                [1; 32],
                0,
                session.tenant_id,
                session.client_id,
            )
            .unwrap();
            Device {
                session,
                drain,
                _dir: dir,
            }
        }

        /// Run cycles back to back until `done`.
        async fn cycle_until(relay: &Shared, what: &str, done: impl Fn(&Relay) -> bool) {
            let started = Instant::now();
            while !done(&relay.lock().unwrap()) {
                assert!(started.elapsed() < Duration::from_secs(30), "never {what}");
                drain_wake().notify_one();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        /// Everything asked for, besides the device list, while cycles are wanted.
        async fn asked_in_three_seconds(relay: &Shared) -> Vec<String> {
            tokio::time::sleep(Duration::from_millis(300)).await;
            relay.lock().unwrap().asked.clear();
            for _ in 0..150 {
                drain_wake().notify_one();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let mut asked = relay.lock().unwrap().asked.clone();
            asked.retain(|path| path.starts_with("/sync/") || path.starts_with("/audio/"));
            asked
        }

        const NOTHING: [String; 0] = [];

        fn relay() -> Relay {
            Relay {
                status: "active",
                refuses_reads: false,
                refuses_writes: false,
                signed_out: false,
                changes: Vec::new(),
                asked: Vec::new(),
                open_streams: 0,
                token: "access",
                renewals: None,
            }
        }

        /// The relay ends a stream with the access token that opened it (SYNC_SPEC §9.1).
        #[tokio::test(flavor = "multi_thread")]
        async fn a_stream_that_ends_with_its_token_comes_back_quietly() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            let (url, relay) = serve(relay());
            let mut this = start(url);
            cycle_until(&relay, "listening", |r| r.open_streams == 1).await;

            {
                let mut relay = relay.lock().unwrap();
                relay.token = "renewed";
                relay.asked.clear();
            }
            // Nothing hurries the drain here: it finds out at its own pace.
            let started = Instant::now();
            tokio::time::sleep(Duration::from_millis(200)).await;
            while relay.lock().unwrap().open_streams == 0 {
                assert!(started.elapsed() < Duration::from_secs(20), "never back");
                let session = load_session().unwrap().unwrap();
                let status = build_status_dto(&session).await;
                assert_eq!(
                    (status.phase.as_str(), status.last_error),
                    ("connected", None)
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            // Long enough to see a loop.
            tokio::time::sleep(Duration::from_secs(3)).await;
            let asked = relay.lock().unwrap().asked.clone();
            let times = |path: &str| asked.iter().filter(|p| *p == path).count();
            assert_eq!(times("/auth/refresh"), 1);
            assert!(times("/sync/stream") <= 4, "{asked:?}");
            assert!(
                times("/sync/pull") >= 2,
                "it pulls after renewing: {asked:?}"
            );
            assert_eq!(relay.lock().unwrap().open_streams, 1);

            this.drain.stop();
            clear_session().unwrap();
        }

        fn renewals(relay: &Shared) -> usize {
            let relay = relay.lock().unwrap();
            relay.asked.iter().filter(|p| *p == "/auth/refresh").count()
        }

        /// The status poll and the drain hold the same token when it runs out. Whoever comes
        /// second uses what the first one got.
        #[tokio::test(flavor = "multi_thread")]
        async fn one_expiry_is_one_renewal() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            let (url, relay) = serve(relay());
            let mut this = start(url);
            cycle_until(&relay, "listening", |r| r.open_streams == 1).await;

            for (round, token) in ["second", "third", "fourth", "fifth"]
                .into_iter()
                .enumerate()
            {
                let session = load_session().unwrap().unwrap();
                {
                    let mut relay = relay.lock().unwrap();
                    relay.token = token;
                    relay.asked.clear();
                }
                // The poll first, then both at once.
                if round % 2 == 1 {
                    drain_wake().notify_one();
                }
                let status = build_status_dto(&session).await;
                assert_eq!(status.last_error, None);
                cycle_until(&relay, "pulled again", |r| {
                    r.open_streams == 1 && r.asked.iter().filter(|p| *p == "/sync/pull").count() > 3
                })
                .await;
                assert_eq!(renewals(&relay), 1, "round {round}");
            }
            this.drain.stop();
            clear_session().unwrap();
        }

        /// After a long sleep the saved token can have run out as well as the one in use.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_saved_token_that_ran_out_too_is_renewed_and_nobody_is_signed_out() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            let (url, relay) = serve(relay());
            let mut this = start(url);
            cycle_until(&relay, "listening", |r| r.open_streams == 1).await;
            let both_ran_out = |token| {
                update_session(|s| s.bearer = "ran-out-too".into()).unwrap();
                let mut relay = relay.lock().unwrap();
                relay.token = token;
                relay.asked.clear();
            };

            both_ran_out("second");
            cycle_until(&relay, "pulled again", |r| {
                r.open_streams == 1 && r.asked.iter().any(|p| p == "/auth/refresh")
            })
            .await;
            assert_eq!(renewals(&relay), 1);

            // The poll alone.
            this.drain.stop();
            both_ran_out("third");
            let status = build_status_dto(&this.session).await;
            assert_eq!(
                (status.phase.as_str(), status.last_error),
                ("connected", None)
            );
            assert_eq!(renewals(&relay), 1);
            let kept = load_session().unwrap().unwrap();
            assert_eq!(
                (kept.bearer.as_str(), kept.refresh_token.is_some()),
                ("third", true)
            );
            clear_session().unwrap();
        }

        /// A refused renewal, and a renewed token that is refused, still end the sign-in.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_sign_in_that_really_ended_still_says_so() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            // `serve` compares in lower case, so it takes no token at all when asked for "Any".
            for (signed_out, token) in [(true, "access"), (false, "Any")] {
                let (url, relay) = serve(relay());
                let mut this = start(url);
                cycle_until(&relay, "listening", |r| r.open_streams == 1).await;
                {
                    let mut relay = relay.lock().unwrap();
                    (relay.signed_out, relay.token) = (signed_out, token);
                    relay.asked.clear();
                }
                cycle_until(&relay, "ended", |_| {
                    load_session().unwrap().unwrap().refresh_token.is_none()
                })
                .await;
                assert_eq!(renewals(&relay), 1);
                let status = build_status_dto(&load_session().unwrap().unwrap()).await;
                assert_eq!(status.phase, "auth_expired");
                this.drain.stop();
                clear_session().unwrap();
            }
        }

        /// Whether the drain still pushes or pulls. The stream has a lane of its own.
        async fn drain_asks(relay: &Shared) -> bool {
            let asked = asked_in_three_seconds(relay).await;
            asked.iter().any(|p| p == "/sync/push" || p == "/sync/pull")
        }

        /// What a failed test leaves to the next one.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_test_device_stops_when_it_goes() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            let (url, relay) = serve(relay());
            {
                let _this = start(url);
                cycle_until(&relay, "listening", |r| r.open_streams == 1).await;
            }
            assert!(load_session().unwrap().is_none());
            assert_eq!(asked_in_three_seconds(&relay).await, NOTHING);
        }

        async fn until_signed_out(relay: &Shared) -> SyncStatusDto {
            cycle_until(relay, "signed out", |_| {
                load_session().unwrap().unwrap().refresh_token.is_none()
            })
            .await;
            build_status_dto(&load_session().unwrap().unwrap()).await
        }

        async fn assert_still_syncing(relay: &Shared) {
            relay.lock().unwrap().asked.clear();
            cycle_until(relay, "synced again", |r| {
                r.asked.iter().filter(|p| *p == "/sync/pull").count() > 3
            })
            .await;
            let session = load_session().unwrap().unwrap();
            assert!(session.refresh_token.is_some());
            let status = build_status_dto(&session).await;
            assert_eq!(
                (status.phase.as_str(), status.last_error),
                ("connected", None)
            );
        }

        const TWENTY_MINUTES: u64 = 20 * 60;

        /// A first sync on a slow link: the renewed token takes the push and has run out by the
        /// pull. The next one works.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_renewed_token_that_runs_out_during_the_cycle_is_renewed_again() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            let (url, relay) = serve(Relay {
                renewals: Some(Renewals {
                    refused: 1,
                    after: 1,
                    secs: TWENTY_MINUTES,
                    ..Default::default()
                }),
                ..relay()
            });
            let _this = start(url);
            cycle_until(&relay, "renewed twice", |r| made(r) == 2).await;
            assert_still_syncing(&relay).await;
            assert_eq!(made(&relay.lock().unwrap()), 2);
        }

        /// A first upload of hours: every token takes a few batches and runs out before the rest.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_long_first_upload_outlasts_its_tokens() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            let (url, relay) = serve(Relay {
                renewals: Some(Renewals {
                    refused: 8,
                    after: 2,
                    secs: TWENTY_MINUTES,
                    ..Default::default()
                }),
                ..relay()
            });
            let _this = start_with(url, 40);
            cycle_until(&relay, "past the eighth token", |r| made(r) == 9).await;
            assert!(
                relay.lock().unwrap().changes.len() < 40,
                "the ninth had work left"
            );
            cycle_until(&relay, "uploaded", |r| r.changes.len() >= 40).await;
            assert_still_syncing(&relay).await;
            assert_eq!(DRAIN_PROGRESS.get().pending_entries, 0);
            assert_eq!(made(&relay.lock().unwrap()), 9);
        }

        /// Two cycles in a row that end on a token that ran out are no error to show.
        #[tokio::test(flavor = "multi_thread")]
        async fn nothing_shows_while_it_renews_again() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            let (url, relay) = serve(Relay {
                renewals: Some(Renewals {
                    refused: 2,
                    secs: TWENTY_MINUTES,
                    ..Default::default()
                }),
                ..relay()
            });
            let _this = start(url);
            // At its own pace, so what a cycle leaves shows for the 5 s until the next one. The
            // status only looks once the drain has renewed, so it doesn't renew itself.
            let started = Instant::now();
            while made(&relay.lock().unwrap()) == 0 {
                assert!(started.elapsed() < Duration::from_secs(30), "never started");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            while made(&relay.lock().unwrap()) < 3 {
                assert!(started.elapsed() < Duration::from_secs(30), "never renewed");
                let session = load_session().unwrap().unwrap();
                let status = build_status_dto(&session).await;
                assert_eq!(status.last_error, None);
                assert!(matches!(status.phase.as_str(), "connected" | "syncing"));
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert_still_syncing(&relay).await;
        }

        fn made(relay: &Relay) -> usize {
            relay.renewals.as_ref().unwrap().made
        }

        /// The computer sleeps between renewing and the next request, twice in a row.
        #[tokio::test(flavor = "multi_thread")]
        async fn sleeping_in_mid_cycle_signs_nobody_out() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            let (url, relay) = serve(relay());
            let _this = start(url);
            cycle_until(&relay, "listening", |r| r.open_streams == 1).await;
            relay.lock().unwrap().renewals = Some(Renewals {
                refused: 2,
                secs: 8 * 60 * 60,
                ..Default::default()
            });
            cycle_until(&relay, "renewed", |r| made(r) == 3).await;
            assert_still_syncing(&relay).await;
            assert_eq!(made(&relay.lock().unwrap()), 3);
        }

        /// A relay that refuses every token ends the sign-in: at once while they are in date,
        /// and after three when they always run out first.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_relay_that_refuses_every_token_ends_the_sign_in() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            for (secs, renewed) in [(0, 1), (TWENTY_MINUTES, 3)] {
                let (url, relay) = serve(Relay {
                    renewals: Some(Renewals {
                        refused: usize::MAX,
                        secs,
                        ..Default::default()
                    }),
                    ..relay()
                });
                let _this = start(url);
                let status = until_signed_out(&relay).await;
                assert_eq!(status.phase, "auth_expired");
                assert!(!drain_asks(&relay).await);
                assert_eq!(made(&relay.lock().unwrap()), renewed, "{secs}");
            }
        }

        /// Removed while its renewed token ran out: the next renewal is refused and says so.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_device_removed_while_its_token_ran_out_is_signed_out_and_told() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            let (url, relay) = serve(Relay {
                renewals: Some(Renewals {
                    refused: 1,
                    secs: TWENTY_MINUTES,
                    then_removed: true,
                    ..Default::default()
                }),
                ..relay()
            });
            let _this = start(url);
            assert!(until_signed_out(&relay).await.removed);
            assert_eq!(renewals(&relay), 2);
            assert!(!drain_asks(&relay).await);
        }

        /// A first sync of many hours outlasts any number of tokens, as long as each one moves
        /// it on.
        #[test]
        fn only_tokens_that_did_nothing_count_against_the_sign_in() {
            let mut row = RanOutInARow::default();
            assert!((0..50).all(|_| row.renew_again(true)));
            assert!(row.renew_again(false));
            assert!(!row.renew_again(false));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_removed_device_stops_asking_until_the_list_says_otherwise() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();

            // A relay that refuses reads too. The drain finds out by itself.
            let (url, relay) = serve(Relay {
                status: "revoked",
                refuses_reads: true,
                refuses_writes: true,
                ..relay()
            });
            let mut this = start(url);
            cycle_until(&relay, "refused", |r| {
                r.asked.iter().filter(|p| *p == "/sync/pull").count() > 0
            })
            .await;
            assert_eq!(asked_in_three_seconds(&relay).await, NOTHING);
            let status = build_status_dto(&this.session).await;
            assert!(status.removed);
            assert_eq!(
                (status.phase.as_str(), status.last_error),
                ("connected", None)
            );
            assert!(load_session().unwrap().unwrap().sync_enabled);

            // The list was wrong: everything resumes, with nobody looking at the status.
            {
                let mut relay = relay.lock().unwrap();
                (relay.status, relay.refuses_reads, relay.refuses_writes) =
                    ("active", false, false);
                relay.asked.clear();
            }
            cycle_until(&relay, "resumed", |r| {
                !r.changes.is_empty()
                    && r.open_streams == 1
                    && r.asked.iter().any(|p| p == "/audio/presign")
            })
            .await;
            assert!(!build_status_dto(&this.session).await.removed);

            // Today's relay lets a removed device read for a while, so only the list tells.
            relay.lock().unwrap().status = "revoked";
            relay.lock().unwrap().refuses_writes = true;
            assert!(build_status_dto(&this.session).await.removed);
            cycle_until(&relay, "hung up", |r| r.open_streams == 0).await;
            assert_eq!(asked_in_three_seconds(&relay).await, NOTHING);

            // Its sign-in running out isn't a second problem.
            relay.lock().unwrap().signed_out = true;
            cycle_until(&relay, "signed out", |_| {
                load_session().unwrap().unwrap().refresh_token.is_none()
            })
            .await;
            assert_eq!(asked_in_three_seconds(&relay).await, NOTHING);
            let status = build_status_dto(&load_session().unwrap().unwrap()).await;
            assert!(status.removed);
            assert_eq!(
                (status.phase.as_str(), status.last_error),
                ("connected", None)
            );

            this.drain.stop();
            clear_session().unwrap();
            assert!(!REMOVED.get(), "the next sign-in starts afresh");
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_refusal_for_another_reason_is_an_error_and_is_retried() {
            let _slot = SESSION_SLOT.lock().await;
            use_test_store();
            let (url, relay) = serve(Relay {
                refuses_reads: true,
                refuses_writes: true,
                ..relay()
            });
            let mut this = start(url);
            cycle_until(&relay, "retried", |r| {
                r.asked.iter().filter(|p| *p == "/sync/pull").count() > 3
            })
            .await;
            let status = build_status_dto(&this.session).await;
            assert!(!status.removed);
            assert!(status.last_error.unwrap().contains("403"));
            this.drain.stop();
            clear_session().unwrap();
        }
    }

    /// Sign-out and turning sync off clear the published relay levels, so the feature gate
    /// never runs on a stopped drain's (or another workspace's) floor.
    #[test]
    fn resetting_lane_state_clears_the_relay_capability() {
        let _slot = SESSION_SLOT.blocking_lock();
        RELAY_CAPABILITY.set(Some(yapstack_common::sync::SyncCapabilityLevels {
            required_sync_capability: 1,
            requested_sync_capability: 2,
        }));
        reset_published_lane_state(None);
        assert_eq!(RELAY_CAPABILITY.get(), None);
    }

    /// A drain spawn seeds the levels from what its own workspace persisted, read in the same
    /// step as the reset, so a respawn on the same account never shows "no floor"; another
    /// workspace, or a DB that can't be read, starts from nothing.
    #[test]
    fn a_drain_starts_from_the_floor_its_workspace_persisted() {
        let (_dir, path, svc) = cutover_fixture();
        perform_cutover(&path, &svc).expect("cutover → CRR live DB");
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let levels = yapstack_common::sync::SyncCapabilityLevels {
            required_sync_capability: 1,
            requested_sync_capability: 1,
        };
        state::record_relay_capability(CrsqlDb::open(&path).unwrap().conn(), a, levels).unwrap();
        assert_eq!(persisted_relay_capability(&path, a), Some(levels));
        assert_eq!(persisted_relay_capability(&path, b), None);
        assert_eq!(
            persisted_relay_capability(&path.with_file_name("missing/none.db"), a),
            None
        );
    }

    /// Each cycle's levels reach lane status and are persisted for the next drain start; a
    /// cycle that learned none (the relay was unreachable) keeps what was there.
    #[test]
    fn a_cycle_publishes_and_persists_the_relay_levels_it_learned() {
        let (_dir, path, svc) = cutover_fixture();
        perform_cutover(&path, &svc).expect("cutover → CRR live DB");
        let db = CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        let workspace = Uuid::new_v4();
        let cell = PubCell::new();
        let levels = yapstack_common::sync::SyncCapabilityLevels {
            required_sync_capability: 1,
            requested_sync_capability: 2,
        };
        publish_relay_capability(&cell, conn, workspace, None);
        assert_eq!(cell.get(), None);
        assert_eq!(state::relay_capability(conn, workspace).unwrap(), None);
        publish_relay_capability(&cell, conn, workspace, Some(levels));
        assert_eq!(cell.get(), Some(levels));
        assert_eq!(
            state::relay_capability(conn, workspace).unwrap(),
            Some(levels)
        );
        publish_relay_capability(&cell, conn, workspace, None);
        assert_eq!(
            cell.get(),
            Some(levels),
            "an unreachable cycle keeps the floor"
        );
    }

    /// The drain's connection prep runs the boot heal: a synced table left unconverted is a
    /// CRR, and its setup failure cleared, before the first cycle.
    #[test]
    fn drain_connection_prep_converts_unconverted_sync_tables() {
        let (_dir, path, _svc) = live_db_with_unconverted_shares(SHARES_TABLE);
        let failures = crate::db_service::SyncTableSetupFailures::new();
        failures.add(shares_migration(SHARES_TABLE));
        let db = CrsqlDb::open(&path).unwrap();
        prepare_drain_connection(db.conn(), &failures).unwrap();
        assert!(schema::is_crr(db.conn(), "shares").unwrap());
        assert!(failures.tables().is_empty());
    }

    #[test]
    fn relay_capability_dto_names_both_levels() {
        let dto = RelayCapabilityDto::from(yapstack_common::sync::SyncCapabilityLevels {
            required_sync_capability: 1,
            requested_sync_capability: 2,
        });
        assert_eq!(
            serde_json::to_value(dto).unwrap(),
            serde_json::json!({ "required": 1, "requested": 2 })
        );
    }

    /// Run the cutover with a failure injected at `step`.
    fn cutover_with_fault(
        live_db: &Path,
        db_service: &crate::db_service::DbServiceState,
        step: CutoverStep,
    ) -> Result<(), String> {
        cutover_with_steps(live_db, db_service, &|at| {
            if at == step {
                return Err(format!("injected cutover fault: {at:?}"));
            }
            Ok(())
        })
    }

    /// One value from the library, read through the app's own connection.
    fn library_value(svc: &crate::db_service::DbServiceState, sql: &str) -> serde_json::Value {
        let rows = svc.select(sql, &[]).unwrap();
        let row = rows.first().unwrap_or_else(|| panic!("no row: {sql}"));
        row.values().next().unwrap().clone()
    }

    /// Run the cutover as each of its two callers does: at launch
    /// ([`start_drain_if_enabled`]), then from Settings ([`sync_enable`]). `during` runs at
    /// every step, `after` once sync's side is done.
    fn cut_over_both_ways(
        during: impl Fn(CutoverStep, &Path, &crate::db_service::DbServiceState),
        after: impl Fn(&Path, &crate::db_service::DbServiceState),
    ) {
        for at_launch in [true, false] {
            let (_dir, path, svc) = cutover_fixture();
            if at_launch {
                assert_eq!(live_is_crr_prepared(&path), Ok(false));
            }
            cutover_with_steps(&path, &svc, &|step| {
                during(step, &path, &svc);
                Ok(())
            })
            .expect("cutover");
            reconcile_account_binding(&path, Uuid::from_u128(1)).unwrap();
            after(&path, &svc);
        }
    }

    #[test]
    fn a_row_added_while_the_cutover_copies_is_kept() {
        cut_over_both_ways(
            |step, _, svc| {
                if step == CutoverStep::AfterVacuum {
                    svc.execute(
                        "INSERT INTO segments (id, session_id, source, text, \
                         audio_offset_seconds, chunk_duration_seconds) \
                         VALUES ('late','s2','Mic','spoken meanwhile',2,1)",
                        &[],
                    )
                    .expect("accepted");
                }
            },
            |path, svc| {
                let text = library_value(svc, "SELECT text FROM segments WHERE id = 'late'");
                assert_eq!(text, "spoken meanwhile");
                let hit = library_value(
                    svc,
                    "SELECT segment_id FROM segments_fts WHERE segments_fts MATCH 'meanwhile'",
                );
                assert_eq!(hit, "late", "and it can be searched");
                // Sync sends it to the other devices.
                let sent: i64 = CrsqlDb::open(path)
                    .unwrap()
                    .conn()
                    .query_row(
                        "SELECT count(*) FROM crsql_changes WHERE \"table\" = 'segments' \
                         AND cid = 'text' AND val = 'spoken meanwhile'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(sent, 1);
            },
        );
    }

    #[test]
    fn an_edit_made_while_the_cutover_copies_is_kept() {
        cut_over_both_ways(
            |step, _, svc| {
                if step == CutoverStep::AfterVacuum {
                    svc.execute("UPDATE sessions SET title = 'Renamed' WHERE id = 's1'", &[])
                        .expect("accepted");
                    svc.execute(
                        "UPDATE segments SET text = 'corrected' WHERE id = 'g1'",
                        &[],
                    )
                    .expect("accepted");
                }
            },
            |_, svc| {
                let title = library_value(svc, "SELECT title FROM sessions WHERE id = 's1'");
                assert_eq!(title, "Renamed");
                let hit = library_value(
                    svc,
                    "SELECT segment_id FROM segments_fts WHERE segments_fts MATCH 'corrected'",
                );
                assert_eq!(hit, "g1");
                let stale = library_value(
                    svc,
                    "SELECT count(*) FROM segments_fts WHERE segments_fts MATCH 'searchable'",
                );
                assert_eq!(stale, 0);
            },
        );
    }

    /// What isn't a plain insert or edit of a synced table: a delete and its cascade, a tag
    /// whose name changes only in case, a row with a two-column key, a local-only table, and
    /// the two writers that open the file themselves during a recording. Each reaches the
    /// library before the first catch-up, or between it and the last.
    #[test]
    fn every_kind_of_write_made_while_the_cutover_copies_is_kept() {
        for during in [CutoverStep::AfterVacuum, CutoverStep::BeforeHold] {
            let (_dir, path, svc) = cutover_fixture();
            crate::db::register_audio_save_location(&path, Path::new("/")); // creates its table
            svc.execute("INSERT INTO tags (id, name) VALUES ('t1', 'work')", &[])
                .unwrap();
            let recordings = path.parent().unwrap().to_path_buf();
            cutover_with_steps(&path, &svc, &|step| {
                if step == during {
                    for sql in [
                        "DELETE FROM sessions WHERE id = 's1'",
                        "UPDATE tags SET name = 'Work' WHERE id = 't1'",
                        "INSERT INTO session_tags (session_id, tag_id) VALUES ('s2', 't1')",
                        "INSERT INTO chat_context_settings (context_key, updated_at) \
                         VALUES ('session:s2', 'now')",
                    ] {
                        svc.execute(sql, &[]).expect("accepted");
                    }
                    crate::db::register_audio_save_location(&path, &recordings);
                    crate::db::insert_audio_part_row(&path, &audio_part("s2", 0))
                        .expect("accepted");
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{during:?}: {e}"));

            let value = |sql| library_value(&svc, sql);
            assert_eq!(value("SELECT group_concat(id) FROM sessions"), "s2");
            assert_eq!(value("SELECT count(*) FROM segments"), 0);
            assert_eq!(value("SELECT count(*) FROM segments_fts"), 0);
            assert_eq!(value("SELECT name FROM tags"), "Work");
            assert_eq!(value("SELECT count(*) FROM session_tags"), 1);
            assert_eq!(value("SELECT count(*) FROM chat_context_settings"), 1);
            assert_eq!(value("SELECT count(*) FROM audio_save_locations"), 2);
            assert_eq!(value("SELECT count(*) FROM session_audio_parts"), 1);
        }
    }

    /// An edit undone while the cutover runs: a line hidden just before the copy is made and
    /// shown again just after. The copy holds the line hidden, so it has to be carried over
    /// even though the library ends up as it was when the cutover started.
    #[test]
    fn an_edit_undone_while_the_cutover_copies_is_kept() {
        let (_dir, path, svc) = cutover_fixture();
        let hide = |hidden: i64| {
            svc.execute(
                "UPDATE segments SET hidden = ? WHERE id = 'g1'",
                &[hidden.into()],
            )
            .expect("accepted");
        };
        cutover_with_steps(&path, &svc, &|step| {
            match step {
                CutoverStep::BeforeVacuum => hide(1),
                CutoverStep::AfterVacuum => hide(0),
                _ => {}
            }
            Ok(())
        })
        .expect("cutover");
        let hidden = library_value(&svc, "SELECT hidden FROM segments WHERE id = 'g1'");
        assert_eq!(hidden, 0);
    }

    #[test]
    fn a_second_cutover_waits_for_the_first_and_finds_it_done() {
        let (_dir, path, svc) = cutover_fixture();
        let (started, second_started) = std::sync::mpsc::channel();
        let second = std::cell::RefCell::new(None);
        cutover_with_steps(&path, &svc, &|step| {
            if step == CutoverStep::AfterVacuum {
                let (path, svc, started) = (path.clone(), svc.clone(), started.clone());
                *second.borrow_mut() = Some(std::thread::spawn(move || {
                    cutover_with_steps(&path, &svc, &|step| {
                        let _ = started.send(step);
                        Ok(())
                    })
                }));
                // Time to overlap, if it's going to.
                let overlap = second_started.recv_timeout(Duration::from_millis(200));
                assert!(overlap.is_err(), "the second run reached {overlap:?}");
            }
            Ok(())
        })
        .expect("the first");
        let second = second.take().unwrap().join().unwrap();
        second.expect("the second");
        let redone = second_started.try_recv();
        assert!(redone.is_err(), "the second run reached {redone:?}");
        assert!(crr_prepared(&path));
        let sessions = library_value(&svc, "SELECT count(*) FROM sessions");
        assert_eq!(sessions, 2);
    }

    /// Start the app's writer and the recording's own on threads of their own, and give them
    /// time to fail if they are going to. The returned handle waits for both.
    fn write_on_other_threads(
        path: &Path,
        svc: &crate::db_service::DbServiceState,
    ) -> std::thread::JoinHandle<()> {
        let (path, svc) = (path.to_path_buf(), svc.clone());
        let (done, finished) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let app = std::thread::spawn({
                let done = done.clone();
                move || {
                    let res =
                        svc.execute("UPDATE sessions SET title = 'late' WHERE id = 's1'", &[]);
                    let _ = done.send(());
                    res.expect("the app's write is accepted");
                }
            });
            let res = crate::db::insert_audio_part_row(&path, &audio_part("s1", 0));
            let _ = done.send(());
            res.expect("the recording's write is accepted");
            app.join().unwrap();
        });
        // Nothing arrives while both wait for the cutover. Only a regression depends on this
        // being long enough, and then only for how surely it's caught.
        let _ = finished.recv_timeout(Duration::from_millis(200));
        handle
    }

    fn assert_late_writes_landed(svc: &crate::db_service::DbServiceState) {
        let title = library_value(svc, "SELECT title FROM sessions WHERE id = 's1'");
        assert_eq!(title, "late");
        let parts = library_value(svc, "SELECT count(*) FROM session_audio_parts");
        assert_eq!(parts, 1);
    }

    /// Writes that arrive during the swap itself wait for it, then land in the new file.
    #[test]
    fn writes_made_during_the_swap_wait_and_land_in_the_new_library() {
        for during in [CutoverStep::BetweenRenames, CutoverStep::AfterRename] {
            let (_dir, path, svc) = cutover_fixture();
            let writers = std::cell::RefCell::new(None);
            cutover_with_steps(&path, &svc, &|step| {
                if step == during {
                    *writers.borrow_mut() = Some(write_on_other_threads(&path, &svc));
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{during:?}: {e}"));
            writers.take().unwrap().join().unwrap();
            assert!(crr_prepared(&path));
            assert_late_writes_landed(&svc);
        }
    }

    /// The same writes when the swap fails halfway: they land in the original file, which is
    /// the library again. `BetweenRenames` makes the second rename itself fail.
    #[test]
    fn writes_made_during_a_swap_that_fails_land_in_the_original_library() {
        for during in [CutoverStep::BetweenRenames, CutoverStep::AfterRename] {
            let (_dir, path, svc) = cutover_fixture();
            let writers = std::cell::RefCell::new(None);
            cutover_with_steps(&path, &svc, &|step| {
                if step == during {
                    *writers.borrow_mut() = Some(write_on_other_threads(&path, &svc));
                    if during == CutoverStep::AfterRename {
                        return Err("injected".to_string());
                    }
                    std::fs::remove_file(cutover_staging_path(&path)).unwrap();
                }
                Ok(())
            })
            .expect_err("the swap fails");
            writers.take().unwrap().join().unwrap();
            assert!(!crr_prepared(&path));
            assert!(!cutover_journal_path(&path).exists());
            assert_late_writes_landed(&svc);

            perform_cutover(&path, &svc).expect("trying again works");
            assert_late_writes_landed(&svc);
        }
    }

    /// A swap that can't be finished or undone, because both copies are held for a moment (an
    /// antivirus scan on Windows). Nothing may open an empty library in their place, and the
    /// next launch brings the real one back.
    #[test]
    fn a_swap_that_can_neither_finish_nor_go_back_is_recovered_at_the_next_launch() {
        for during in [CutoverStep::BetweenRenames, CutoverStep::AfterRename] {
            let (_dir, path, svc) = cutover_fixture();
            let backup = backup_db_path(&path);
            let held = |p: &Path| PathBuf::from(format!("{}.held", p.display()));
            let other = match during {
                CutoverStep::BetweenRenames => cutover_staging_path(&path),
                _ => path.clone(),
            };
            let err = cutover_with_steps(&path, &svc, &|step| {
                if step != during {
                    return Ok(());
                }
                std::fs::rename(&backup, held(&backup)).unwrap();
                if during == CutoverStep::BetweenRenames {
                    std::fs::rename(&other, held(&other)).unwrap();
                    return Ok(());
                }
                svc.discard_pool();
                std::fs::rename(&other, held(&other)).unwrap();
                Err("injected".to_string())
            })
            .expect_err("the swap fails");
            assert_eq!(err, RESTART_TO_RECOVER);

            svc.execute("UPDATE sessions SET title = 'late'", &[])
                .expect_err("a write is refused, not saved to an empty library");
            assert!(ad_hoc_conn(&path).is_err());
            assert!(!path.exists(), "{during:?}: no empty library");

            std::fs::rename(held(&backup), &backup).unwrap();
            if during == CutoverStep::BetweenRenames {
                std::fs::rename(held(&other), &other).unwrap();
            }
            recover_interrupted_cutover(&path).unwrap();
            let svc = crate::db_service::DbService::open(&path)
                .map(Arc::new)
                .unwrap();
            let sessions = library_value(&svc, "SELECT count(*) FROM sessions");
            assert_eq!(sessions, 2, "{during:?}");
            assert!(!cutover_journal_path(&path).exists());
        }
    }

    /// Open a database as an AI app's reader does. On Windows its file can't be renamed until
    /// the connection is dropped.
    fn hold_open(db: &Path) -> Connection {
        let conn =
            Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        conn.query_row("SELECT count(*) FROM sessions", [], |_| Ok(()))
            .unwrap();
        conn
    }

    /// Another program has the library, or the copy about to replace it, open at the swap.
    /// The swap waits for the library to be closed on every platform. Windows also refuses to
    /// rename the copy; that rename is tried again, and works once the program lets go.
    #[test]
    fn the_swap_waits_for_another_program_to_let_go() {
        for during in [CutoverStep::CaughtUp, CutoverStep::BetweenRenames] {
            let (_dir, path, svc) = cutover_fixture();
            let holder = std::cell::RefCell::new(None);
            let lets_go = std::cell::RefCell::new(None);
            let refused = std::cell::Cell::new(false);
            cutover_with_steps(&path, &svc, &|step| {
                if step == during {
                    match during {
                        CutoverStep::CaughtUp => {
                            let reader = hold_open(&path);
                            *lets_go.borrow_mut() = Some(std::thread::spawn(move || {
                                std::thread::sleep(Duration::from_millis(300));
                                drop(reader);
                            }));
                        }
                        _ => *holder.borrow_mut() = Some(hold_open(&cutover_staging_path(&path))),
                    }
                }
                if step == CutoverStep::RenameHeld {
                    refused.set(true);
                    drop(holder.take());
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{during:?}: {e}"));
            if let Some(reader) = lets_go.take() {
                reader.join().unwrap();
            }
            assert_eq!(
                refused.get(),
                cfg!(windows) && during == CutoverStep::BetweenRenames,
                "{during:?}"
            );
            assert!(crr_prepared(&path));
            let sessions = library_value(&svc, "SELECT count(*) FROM sessions");
            assert_eq!(sessions, 2);
        }
    }

    /// Windows: the cutover's own hold on the library refuses the live→backup rename, which is
    /// why it ends before that rename there. A reader that opens the library after the hold
    /// ends makes the rename wait, and the rename goes through once the reader lets go.
    #[cfg(windows)]
    #[test]
    fn windows_swap_waits_for_a_reader_that_opens_after_the_hold() {
        let (dir, path, svc) = cutover_fixture();
        svc.close_for_swap().unwrap();
        let backup = dir.path().join("live-backup.db");

        let held = keep_readers_out(&path, Duration::from_secs(1)).unwrap();
        let err = std::fs::rename(&path, &backup).expect_err("the hold keeps the file open");
        assert!(held_by_another_program(&err), "{err}");
        assert_eq!(swap_error(&err, String::new()), LIBRARY_IN_USE);
        drop(held);

        let reader = std::cell::RefCell::new(Some(hold_open(&path)));
        let refused = std::cell::Cell::new(0);
        rename_when_free(&path, &backup, &|| {
            refused.set(refused.get() + 1);
            drop(reader.borrow_mut().take());
        })
        .expect("the rename goes through once the reader lets go");
        assert_eq!(refused.get(), 1, "refused once, while the reader was open");
        assert!(!path.exists());
        assert!(backup.exists());
    }

    /// The same while the swap is being undone: the original still comes back.
    #[test]
    fn undoing_the_swap_waits_for_another_program_to_let_go() {
        let (_dir, path, svc) = cutover_fixture();
        let holder = std::cell::RefCell::new(None);
        cutover_with_steps(&path, &svc, &|step| {
            if step == CutoverStep::AfterRename {
                let conn = hold_open(&path);
                *holder.borrow_mut() = Some(std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(300));
                    drop(conn);
                }));
                return Err("injected".to_string());
            }
            Ok(())
        })
        .expect_err("the swap is undone");
        holder.take().unwrap().join().unwrap();
        assert!(!crr_prepared(&path), "the original is back");
        assert!(!backup_db_path(&path).exists());
        let sessions = library_value(&svc, "SELECT count(*) FROM sessions");
        assert_eq!(sessions, 2);
    }

    #[test]
    #[cfg_attr(
        not(windows),
        ignore = "only Windows refuses to rename a file that is open"
    )]
    fn a_library_another_program_never_lets_go_of_is_left_as_it_was() {
        let (_dir, path, svc) = cutover_fixture();
        let holder = std::cell::RefCell::new(None);
        let err = cutover_with_steps(&path, &svc, &|step| {
            if step == CutoverStep::CaughtUp {
                *holder.borrow_mut() = Some(hold_open(&path));
            }
            Ok(())
        })
        .expect_err("the library can't be renamed");
        assert_eq!(
            err,
            "Another program is using your library. Close it, then turn on sync again."
        );
        svc.execute("UPDATE sessions SET title = 'after' WHERE id = 's1'", &[])
            .expect("the app can still save");
        assert!(!cutover_journal_path(&path).exists());
        assert!(!cutover_staging_path(&path).exists());

        drop(holder.take());
        perform_cutover(&path, &svc).expect("trying again works");
        let title = library_value(&svc, "SELECT title FROM sessions WHERE id = 's1'");
        assert_eq!(title, "after");
    }

    /// The same at the next launch: the copy can't be put back yet (a full disk, or here a
    /// folder in the way). The app must not go on to create an empty library, however often
    /// it's opened, and gets the real one back once it can.
    #[test]
    fn a_restore_that_fails_at_launch_is_tried_again_at_the_next() {
        for journal in [true, false] {
            let (_dir, path, svc) = cutover_fixture();
            let counts = all_user_table_row_counts(&path).unwrap();
            svc.close_for_swap().unwrap();
            std::fs::rename(&path, backup_db_path(&path)).unwrap();
            if journal {
                test_journal(&path, CutoverPhase::BackupMoved, counts.clone());
            }
            let in_the_way = PathBuf::from(format!("{}.recover-tmp", path.display()));
            std::fs::create_dir(&in_the_way).unwrap();

            for _launch in 0..2 {
                let told = recover_interrupted_cutover(&path).expect_err("nothing to open");
                assert!(told.contains("Nothing is lost"), "{told}");
                assert!(!path.exists());
                assert_eq!(cutover_journal_path(&path).exists(), journal);
            }

            std::fs::remove_dir(&in_the_way).unwrap();
            recover_interrupted_cutover(&path).unwrap();
            assert_eq!(all_user_table_row_counts(&path).unwrap(), counts);
            assert!(!cutover_journal_path(&path).exists());
        }
    }

    /// Another program has the finished copy open while the launch after a crash puts it in
    /// place.
    #[test]
    fn a_restore_at_launch_waits_for_another_program_to_let_go() {
        let (_dir, path, svc) = cutover_fixture();
        cutover_with_fault(&path, &svc, CutoverStep::BetweenRenames).unwrap_err();
        let conn = hold_open(&cutover_staging_path(&path));
        let holder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(conn);
        });
        recover_interrupted_cutover(&path).unwrap();
        holder.join().unwrap();
        assert!(crr_prepared(&path));
    }

    /// The library from before can't be put back, so the converted one stays in use. The
    /// message must not claim otherwise.
    #[test]
    fn a_rollback_that_fails_does_not_say_rolled_back() {
        let (_dir, path, svc) = cutover_fixture();
        let backup = backup_db_path(&path);
        let held = path.with_extension("held");
        let err = cutover_with_steps(&path, &svc, &|step| {
            if step == CutoverStep::AfterRename {
                std::fs::rename(&backup, &held).unwrap();
                return Err("injected".to_string());
            }
            Ok(())
        })
        .expect_err("the swap fails");
        assert!(crr_prepared(&path), "the converted library is still in use");
        assert!(!err.contains("rolled back"), "{err}");
        assert!(err.contains(&backup.display().to_string()), "{err}");
    }

    /// An earlier backup that can't be moved aside must not be replaced by a new one.
    #[test]
    fn a_backup_that_cannot_be_moved_aside_is_never_replaced() {
        let (_dir, path, svc) = cutover_fixture();
        let backup = backup_db_path(&path);
        std::fs::write(&backup, b"an earlier library").unwrap();
        // A folder in the way of every name the backup could be moved to.
        let now = timestamp_suffix();
        for second in now..now + 300 {
            std::fs::create_dir(PathBuf::from(format!("{}.{second}", backup.display()))).unwrap();
        }

        perform_cutover(&path, &svc).expect_err("the cutover stops");

        assert_eq!(std::fs::read(&backup).unwrap(), b"an earlier library");
        assert!(!crr_prepared(&path));
        assert!(!cutover_staging_path(&path).exists());
        svc.execute("UPDATE sessions SET title = 'after'", &[])
            .expect("the app can still save");
    }

    /// The check after the swap looks at what the rows hold, not just how many there are. A
    /// writer that ignored the write turn would reach the old file after the catch-up; the
    /// cutover then goes back to that file, so the edit isn't lost.
    #[test]
    fn the_cutover_rolls_back_when_the_old_file_changed_after_the_catch_up() {
        let (_dir, path, svc) = cutover_fixture();
        let err = cutover_with_steps(&path, &svc, &|step| {
            if step == CutoverStep::CaughtUp {
                let stray = Connection::open(&path).unwrap();
                stray
                    .execute("UPDATE sessions SET title = 'stray' WHERE id = 's1'", [])
                    .unwrap();
            }
            Ok(())
        })
        .expect_err("the edit is missing from the new file");
        assert!(err.contains("missed a change"), "{err}");
        assert!(!crr_prepared(&path));
        let title = library_value(&svc, "SELECT title FROM sessions WHERE id = 's1'");
        assert_eq!(title, "stray");
    }

    fn audio_part(session: &str, part_index: u32) -> crate::db::AudioPartRow {
        crate::db::AudioPartRow {
            session_id: session.into(),
            part_index,
            file_path: format!("/recordings/{session}.{part_index}.wav"),
            format: "wav",
            duration_seconds: 1.0,
            sample_rate: 16000,
        }
    }

    /// Stands in for a full disk: part of the library can't be read, so the copy stops
    /// partway.
    #[test]
    fn a_copy_that_stops_partway_is_removed() {
        let (_dir, path, svc) = cutover_fixture();
        for i in 0..40 {
            svc.execute(
                "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
                 chunk_duration_seconds) VALUES (?, 's1', 'Mic', ?, 0, 1)",
                &[format!("d{i}").into(), "words ".repeat(1_000).into()],
            )
            .unwrap();
        }
        svc.close_for_swap().unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let half = bytes.len() / 2;
        bytes[half..].fill(0xff);
        std::fs::write(&path, bytes).unwrap();

        let err = perform_cutover(&path, &svc).expect_err("the copy fails");
        assert!(err.contains("VACUUM INTO staging"), "{err}");
        assert!(!cutover_staging_path(&path).exists());
    }

    /// An upgraded library's search index is renumbered on a background thread from
    /// launch (ADR 0015), and the cutover counts that index's rows too. Both ways in: at
    /// launch the cutover follows right behind, as in `start_drain_if_enabled`; from
    /// Settings it can come at any point.
    #[test]
    fn cutover_succeeds_while_the_search_index_is_renumbered() {
        for at_launch in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("yapstack.db");
            {
                let conn = Connection::open(&path).unwrap();
                yapstack_schema::apply_pragmas(&conn).unwrap();
                let old: Vec<_> = yapstack_schema::migrations()
                    .into_iter()
                    .filter(|m| m.version < 33)
                    .collect();
                crate::db_service::run_migrations_list(&conn, &old).unwrap();
                conn.execute_batch(
                    "CREATE TEMP TABLE n AS WITH RECURSIVE n(i) AS
                         (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 19999) SELECT i FROM n;
                     INSERT INTO sessions (id, title, source)
                         SELECT 's' || i, 'One', 'Mic' FROM n WHERE i < 5000;
                     INSERT INTO segments (id, session_id, source, text, audio_offset_seconds,
                         chunk_duration_seconds)
                     SELECT 'g' || i, 's' || (i / 4), 'Mic', 'item ' || i || ' of the budget', i, 5 FROM n;",
                )
                .unwrap();
            }
            let svc = Arc::new(crate::db_service::DbService::open(&path).unwrap());
            let indexed = |range: &str| -> i64 {
                let sql = format!(
                    "SELECT count(*) AS n FROM segments_fts \
                     WHERE segments_fts MATCH 'budget' AND rowid {range} 16777216"
                );
                svc.select(&sql, &[]).unwrap()[0]["n"].as_i64().unwrap()
            };
            svc.renumber_search_in_background();
            while !at_launch && indexed(">=") == 0 {
                std::thread::yield_now();
            }

            assert_eq!(live_is_crr_prepared(&path), Ok(false));
            perform_cutover(&path, &svc).expect("cutover");
            assert!(crr_prepared(&path));
            let rows = svc
                .select("SELECT count(*) AS n FROM segments", &[])
                .unwrap();
            assert_eq!(rows[0]["n"], serde_json::json!(20000));

            // Renumbering carries on in the database that was swapped in.
            let started = std::time::Instant::now();
            while indexed("<") > 0 {
                assert!(started.elapsed().as_secs() < 120, "renumbering stopped");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            assert_eq!(indexed(">="), 20000);
        }
    }

    #[test]
    fn already_enabled_non_crr_live_triggers_cutover() {
        // The drain-start decision: an enabled device whose live DB is not CRR must run
        // the cutover once. This asserts that exact guard + its effect.
        let (_dir, path, svc) = cutover_fixture();
        assert!(!crr_prepared(&path), "enabled-but-non-CRR: needs cutover");
        perform_cutover(&path, &svc).expect("auto-cutover");
        assert!(
            crr_prepared(&path),
            "after auto-cutover the guard is satisfied (no re-run)"
        );
        assert!(backup_db_path(&path).exists());
    }

    #[test]
    fn cutover_rollback_before_close_leaves_live_untouched() {
        // A failure BEFORE any live handle is dropped: live DB byte-identical, no backup.
        let (_dir, path, svc) = cutover_fixture();
        // Quiesce+reopen once so the file is checkpointed and stable for byte comparison.
        svc.close_for_swap().unwrap();
        svc.reopen().unwrap();
        let before = std::fs::read(&path).unwrap();

        let err = cutover_with_fault(&path, &svc, CutoverStep::AfterVacuum)
            .expect_err("injected fault must fail");
        assert!(err.contains("AfterVacuum"));
        assert!(
            !backup_db_path(&path).exists(),
            "no backup on pre-close failure"
        );
        assert!(!crr_prepared(&path), "live DB still non-CRR");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "live DB byte-identical"
        );
        // Service still works.
        assert_eq!(
            svc.select("SELECT count(*) AS c FROM sessions", &[])
                .unwrap()[0]["c"],
            serde_json::json!(2)
        );
    }

    #[test]
    fn cutover_rollback_after_rename_restores_byte_identical_live() {
        // A failure AFTER the swap exercises the backup→live rollback (step 8).
        let (_dir, path, svc) = cutover_fixture();
        svc.close_for_swap().unwrap();
        svc.reopen().unwrap();
        let before = std::fs::read(&path).unwrap();

        let err = cutover_with_fault(&path, &svc, CutoverStep::AfterRename)
            .expect_err("injected fault must fail");
        assert!(err.contains("AfterRename"));
        // The backup was renamed back to live; live is the original, non-CRR.
        assert!(!backup_db_path(&path).exists(), "backup restored into live");
        assert!(!crr_prepared(&path), "rolled back to non-CRR original");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "rollback restores byte-identical live DB"
        );
        // Service reopened and functional on the restored DB.
        assert_eq!(
            svc.select("SELECT count(*) AS c FROM sessions", &[])
                .unwrap()[0]["c"],
            serde_json::json!(2)
        );
    }

    fn wal_path(db: &Path) -> PathBuf {
        let mut s = db.as_os_str().to_owned();
        s.push("-wal");
        PathBuf::from(s)
    }

    /// PLAUSIBLE finding — "Cutover file swap is unguarded against open_managed writers".
    ///
    /// Makes the reviewer's race DETERMINISTIC (no sleep/thread timing): replays the exact
    /// cutover file-op sequence and injects the real background-recording finalize call
    /// (`crate::db::insert_audio_part_row`, db.rs:274 → open_managed → journal_mode=WAL) at
    /// each unguarded point the finding names, then drives the cutover's own step-7
    /// `reopen()` + step-8 oracle (`all_user_table_row_counts` + `PRAGMA integrity_check`)
    /// and OBSERVES the end state. Pure observation — no hard assert on the corruption half,
    /// which is exactly what "PLAUSIBLE" means; the eprintln lines carry the verdict.
    ///
    /// The cutover itself now holds the write turn here, so this call would wait; replayed
    /// without it, the test shows what a writer that ignored the turn would do to the files.
    ///
    /// Deterministic fact this pins: `open_managed` DOES bypass the `swapping` gate (it
    /// never consults `DbServiceState::swapping`) and DOES open the live path with CREATE
    /// enabled. The open question the reviewer could not settle is whether the resulting
    /// `-wal` survives to corrupt the swapped-in file — which this test measures directly.
    #[test]
    fn cutover_window_open_managed_writer_observed() {
        let (_dir, live, svc) = cutover_fixture();
        // A real recording DB carries session_audio_parts (created by a frontend
        // tauri-plugin-sql migration, not the Rust chain) — reproduce that precondition so
        // the injected finalize can COMMIT real frames (finding case (b)).
        svc.execute(
            "CREATE TABLE IF NOT EXISTS session_audio_parts (\
                id TEXT PRIMARY KEY, session_id TEXT NOT NULL, part_index INTEGER NOT NULL, \
                file_path TEXT NOT NULL, format TEXT NOT NULL, duration_seconds REAL NOT NULL, \
                sample_rate INTEGER NOT NULL, created_at TEXT NOT NULL, \
                UNIQUE (session_id, part_index))",
            &[],
        )
        .unwrap();
        svc.close_for_swap().unwrap();
        svc.reopen().unwrap();
        let pre = all_user_table_row_counts(&live).unwrap();

        let staging = cutover_staging_path(&live);
        let backup = backup_db_path(&live);
        remove_db_files(&staging);

        // Cutover step 2: VACUUM INTO builds the compacted staging copy (different page
        // layout, so any replayed foreign frame would land on a WRONG logical page).
        {
            let conn = Connection::open(&live).unwrap();
            conn.execute("VACUUM INTO ?1", [staging.to_str().unwrap()])
                .unwrap();
        }

        // Cutover step 4b/5: quiesce the pool + drop handles, then force-remove sidecars.
        svc.close_for_swap().unwrap();
        remove_sidecars(&live);
        remove_sidecars(&staging);

        let part = |idx: u32| crate::db::AudioPartRow {
            session_id: "s1".into(),
            part_index: idx,
            file_path: "/tmp/p.wav".into(),
            format: "wav",
            duration_seconds: 1.0,
            sample_rate: 16000,
        };

        // ---- WINDOW (b): finalize lands AFTER remove_sidecars(live), BEFORE the renames.
        // The live path EXISTS, so open_managed opens the OLD file, journal_mode=WAL, and
        // commits a row.
        let ins_b = crate::db::insert_audio_part_row(&live, &part(0));
        let wal = wal_path(&live);
        eprintln!("CUTOVER-RACE (b): insert result = {ins_b:?}");
        eprintln!(
            "CUTOVER-RACE (b): -wal present immediately after finalize = {}",
            wal.exists()
        );
        // Where did the row go? Read the OLD live file directly (open_managed just closed it).
        let row_in_live: rusqlite::Result<i64> = {
            let c = Connection::open(&live).unwrap();
            c.query_row("SELECT count(*) FROM session_audio_parts", [], |r| r.get(0))
        };
        eprintln!("CUTOVER-RACE (b): session_audio_parts rows in OLD live file = {row_in_live:?}");

        // Cutover step 6a/6b: the two renames. Neither touches a -wal.
        std::fs::rename(&live, &backup).unwrap();
        // ---- WINDOW (a): finalize lands BETWEEN the two renames — the live path does NOT
        // exist. `open_managed` refuses to CREATE a database (the no-CREATE guard), so the
        // INSERT fails with SQLITE_CANTOPEN and no stray empty yapstack.db (+ -wal) appears;
        // before the guard this window created one, which was the finding's vector.
        let ins_a = crate::db::insert_audio_part_row(&live, &part(1));
        eprintln!("CUTOVER-RACE (a): live existed before finalize = false (renamed to backup)");
        eprintln!("CUTOVER-RACE (a): insert result = {ins_a:?}");
        eprintln!(
            "CUTOVER-RACE (a): a yapstack.db exists after finalize (no-CREATE guard ⇒ false) = {}",
            live.exists()
        );
        eprintln!(
            "CUTOVER-RACE (a): stray -wal present after finalize (before staging rename) = {}",
            wal.exists()
        );
        // The staging→live rename replaces whatever open_managed just created.
        std::fs::rename(&staging, &live).unwrap();
        eprintln!(
            "CUTOVER-RACE (a): stray -wal present AFTER staging→live rename = {}",
            wal.exists()
        );

        // Cutover step 7: reopen() opens yapstack.db; SQLite runs WAL recovery of any -wal.
        let reopened = crate::db_service::DbService::open(&live).expect("reopen swapped-in DB");

        // Cutover step 8 oracle: row-count compare + integrity check on the swapped-in DB.
        let post = all_user_table_row_counts(&live);
        let integrity: rusqlite::Result<String> = {
            let c = Connection::open(&live).unwrap();
            c.query_row("PRAGMA integrity_check", [], |r| r.get(0))
        };
        let sessions = reopened.select("SELECT count(*) AS c FROM sessions", &[]);
        eprintln!("CUTOVER-RACE OBSERVE: pre_counts  = {pre:?}");
        eprintln!("CUTOVER-RACE OBSERVE: post_counts = {post:?}");
        eprintln!("CUTOVER-RACE OBSERVE: integrity   = {integrity:?}");
        eprintln!("CUTOVER-RACE OBSERVE: reopened sessions count = {sessions:?}");

        // Verdict pin: the swapped-in DB must remain integral and count-preserved. If a
        // foreign -wal HAD corrupted it, integrity_check != "ok" or the counts diverge.
        // This asserts the OBSERVED reality (self-healing via last-connection checkpoint);
        // it flips to a failure the moment a real corruption path is introduced.
        assert_eq!(
            integrity.as_deref(),
            Ok("ok"),
            "swapped-in DB integrity after the open_managed windows"
        );
        assert_eq!(
            post.ok(),
            Some(pre),
            "swapped-in DB row counts preserved after the open_managed windows"
        );
    }

    // ----- F1 crash-safety: durable journal + boot recovery -----

    /// Build a journal for a test scenario at `phase` with the given content marker.
    fn test_journal(live: &Path, phase: CutoverPhase, pre_counts: Vec<(String, i64)>) {
        write_journal(
            live,
            &CutoverJournal {
                version: CUTOVER_JOURNAL_VERSION,
                phase,
                live_file: file_name_string(live),
                backup_file: file_name_string(&backup_db_path(live)),
                staging_file: file_name_string(&cutover_staging_path(live)),
                pre_counts,
                live_size: 0,
            },
        )
        .unwrap();
    }

    /// Crash-window simulation: an injected fault BETWEEN the two renames leaves a
    /// mid-swap state on disk; boot recovery COMPLETES the swap from the durable journal
    /// with zero data loss, a cleaned journal, and the backup kept.
    #[test]
    fn cutover_crash_between_renames_recovers_via_journal() {
        let (_dir, path, svc) = cutover_fixture();
        svc.close_for_swap().unwrap();
        svc.reopen().unwrap();
        let pre = all_user_table_row_counts(&path).unwrap();

        let err = cutover_with_fault(&path, &svc, CutoverStep::BetweenRenames)
            .expect_err("injected mid-swap fault");
        assert!(err.contains("BetweenRenames"), "{err}");

        // Mid-swap on disk: live gone, backup + staging + journal present.
        assert!(!path.exists(), "live renamed to backup");
        assert!(backup_db_path(&path).exists(), "backup present");
        assert!(cutover_staging_path(&path).exists(), "staging present");
        assert!(cutover_journal_path(&path).exists(), "journal present");

        recover_interrupted_cutover(&path).unwrap();

        assert!(path.exists(), "live restored");
        assert!(!cutover_journal_path(&path).exists(), "journal cleaned");
        assert!(backup_db_path(&path).exists(), "backup kept");
        assert_eq!(
            all_user_table_row_counts(&path).unwrap(),
            pre,
            "no data loss across the recovered swap"
        );
        assert!(
            crr_prepared(&path),
            "recovery completed the swap: live is the CRR DB"
        );

        // A fresh service opens the recovered live and sees the real data.
        let svc2 = std::sync::Arc::new(crate::db_service::DbService::open(&path).unwrap());
        assert_eq!(
            svc2.select("SELECT count(*) AS c FROM sessions", &[])
                .unwrap()[0]["c"],
            serde_json::json!(2)
        );
    }

    /// `fsync_file` MUST open the file for WRITE before `sync_all`. On unix a read-only
    /// open would also pass here, so this test's real job is to PIN the write-access open
    /// (a read-only `File::open` returns ERROR_ACCESS_DENIED / os error 5 on Windows).
    #[test]
    fn fsync_file_succeeds_on_freshly_written_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("durable.bin");
        std::fs::write(&path, b"payload").unwrap();
        // The exact call `write_journal`/`copy_into_live` make: must not error.
        fsync_file(&path).expect("fsync_file must succeed on a write-opened handle");
        // Opening for write must not have truncated the existing content.
        assert_eq!(std::fs::read(&path).unwrap(), b"payload");
    }

    /// Boot-recovery matrix — (journal + BackupMoved, valid staging) → complete the swap.
    #[test]
    fn recovery_matrix_journal_backup_moved_valid_staging_completes() {
        let (_dir, path, svc) = cutover_fixture();
        svc.close_for_swap().unwrap(); // drop handles + checkpoint
        let counts = all_user_table_row_counts(&path).unwrap();
        let backup = backup_db_path(&path);
        let staging = cutover_staging_path(&path);
        std::fs::copy(&path, &staging).unwrap(); // a valid staging candidate
        std::fs::rename(&path, &backup).unwrap(); // live→backup done
        test_journal(&path, CutoverPhase::BackupMoved, counts.clone());

        recover_interrupted_cutover(&path).unwrap();

        assert!(path.exists(), "staging→live completed");
        assert!(!staging.exists(), "valid staging consumed");
        assert!(backup.exists(), "backup kept");
        assert!(!cutover_journal_path(&path).exists(), "journal removed");
        assert_eq!(all_user_table_row_counts(&path).unwrap(), counts);
    }

    /// Boot-recovery matrix — (no journal, live missing, backup present) → restore backup.
    #[test]
    fn recovery_matrix_no_journal_live_missing_backup_restores() {
        let (_dir, path, svc) = cutover_fixture();
        svc.close_for_swap().unwrap();
        let counts = all_user_table_row_counts(&path).unwrap();
        let backup = backup_db_path(&path);
        std::fs::rename(&path, &backup).unwrap();
        assert!(!path.exists());

        recover_interrupted_cutover(&path).unwrap();

        assert!(path.exists(), "restored from backup");
        assert!(backup.exists(), "backup kept (copied, not consumed)");
        assert_eq!(all_user_table_row_counts(&path).unwrap(), counts);
        assert!(!cutover_journal_path(&path).exists());
    }

    /// Boot-recovery matrix — (no journal, live missing, staging only) → restore staging.
    #[test]
    fn recovery_matrix_no_journal_live_missing_staging_only_restores() {
        let (_dir, path, svc) = cutover_fixture();
        svc.close_for_swap().unwrap();
        let counts = all_user_table_row_counts(&path).unwrap();
        let staging = cutover_staging_path(&path);
        std::fs::rename(&path, &staging).unwrap(); // staging is the only copy
        assert!(!path.exists());

        recover_interrupted_cutover(&path).unwrap();

        assert!(path.exists(), "restored from staging");
        assert!(!staging.exists(), "staging consumed (it was the only copy)");
        assert_eq!(all_user_table_row_counts(&path).unwrap(), counts);
    }

    /// Boot-recovery matrix — (journal present but staging corrupt) → roll back to backup,
    /// deleting nothing except the completed journal.
    #[test]
    fn recovery_matrix_journal_present_staging_corrupt_rolls_back_to_backup() {
        let (_dir, path, svc) = cutover_fixture();
        svc.close_for_swap().unwrap();
        let counts = all_user_table_row_counts(&path).unwrap();
        let backup = backup_db_path(&path);
        let staging = cutover_staging_path(&path);
        std::fs::rename(&path, &backup).unwrap();
        std::fs::write(&staging, b"not a sqlite database").unwrap(); // corrupt staging
        test_journal(&path, CutoverPhase::BackupMoved, counts.clone());

        recover_interrupted_cutover(&path).unwrap();

        assert!(path.exists(), "restored from backup (staging was corrupt)");
        assert!(backup.exists(), "backup kept");
        assert!(staging.exists(), "corrupt staging NOT deleted");
        assert!(
            !cutover_journal_path(&path).exists(),
            "only the journal was removed"
        );
        assert_eq!(
            all_user_table_row_counts(&path).unwrap(),
            counts,
            "the real data is live"
        );
    }

    // ----- Windows-hostile file semantics: never delete the only copy -----

    /// Rollback with an UNRESTORABLE backup (the documented Windows sharing-violation
    /// mode, reproduced portably here by an absent backup so the `rename` fails). The
    /// scratch copy holding the CURRENT live DB must be preserved — it is put back at the
    /// live path. The pre-fix code deleted it unconditionally and let `reopen()` recreate
    /// an EMPTY database over the user's library.
    #[test]
    fn rollback_with_an_unrestorable_backup_preserves_the_live_db() {
        let (_dir, path, svc) = cutover_fixture();
        svc.close_for_swap().unwrap();
        svc.reopen().unwrap();
        let before = std::fs::read(&path).unwrap();
        let backup = backup_db_path(&path);
        assert!(!backup.exists(), "no backup: the restore rename MUST fail");
        let failed = path.with_file_name("yapstack.db.crr-cutover-failed");

        rollback_to_backup(&path, &backup, &svc, "injected".to_string());

        assert!(path.exists(), "the only copy of the data still exists");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "the moved-aside live DB was put back verbatim, not deleted"
        );
        assert!(
            !failed.exists(),
            "the scratch is consumed only by a SUCCESSFUL rename-back"
        );
        assert_eq!(
            svc.select("SELECT count(*) AS c FROM sessions", &[])
                .unwrap()[0]["c"],
            serde_json::json!(2),
            "the reopened pool sees the real library, not a fresh empty DB"
        );
    }

    /// Same failure, harsher: the scratch path is BLOCKED (a directory in the way) so the
    /// live DB cannot even be moved aside, and the backup restore fails too. Nothing may
    /// be deleted — the live path keeps the user's data.
    #[test]
    fn rollback_never_deletes_the_live_db_when_the_scratch_move_also_fails() {
        let (_dir, path, svc) = cutover_fixture();
        svc.close_for_swap().unwrap();
        svc.reopen().unwrap();
        let before = std::fs::read(&path).unwrap();
        let backup = backup_db_path(&path); // absent → the restore rename fails
        let failed = path.with_file_name("yapstack.db.crr-cutover-failed");
        std::fs::create_dir(&failed).unwrap(); // rename(file → dir) fails everywhere

        rollback_to_backup(&path, &backup, &svc, "injected".to_string());

        assert!(path.exists(), "live DB left in place");
        assert_eq!(std::fs::read(&path).unwrap(), before, "and left verbatim");
        assert!(failed.is_dir(), "the blocker was not consumed");
    }

    /// A live path whose existence cannot be DETERMINED (here a self-referencing symlink:
    /// `stat` fails with ELOOP, so `Path::exists()` reports "missing" while `try_exists`
    /// errors) must make recovery do NOTHING. The pre-fix code read it as missing and
    /// copied a stale backup over it, then dropped the journal.
    #[cfg(unix)]
    #[test]
    fn recovery_does_nothing_when_the_live_probe_is_indeterminate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        std::os::unix::fs::symlink(&path, &path).unwrap();
        assert!(path.try_exists().is_err(), "fixture is indeterminate");
        assert!(!path.exists(), "…which `exists()` would call MISSING");

        let backup = backup_db_path(&path);
        std::fs::write(&backup, b"STALE-BACKUP").unwrap();
        test_journal(&path, CutoverPhase::BackupMoved, Vec::new());

        recover_interrupted_cutover(&path).unwrap();

        assert!(
            std::fs::symlink_metadata(&path).unwrap().is_symlink(),
            "the indeterminate live entry was NOT replaced by the stale backup"
        );
        assert!(
            cutover_journal_path(&path).exists(),
            "the journal is kept so the next boot can retry"
        );
        assert_eq!(std::fs::read(&backup).unwrap(), b"STALE-BACKUP");
    }

    /// `std::fs::copy` reproduces the source's read-only attribute, and the restore then
    /// fsyncs through a WRITE handle — ACCESS_DENIED on Windows, EACCES on unix — so a
    /// read-only backup would fail to restore on every boot. The copy must clear it.
    #[cfg(unix)]
    #[test]
    fn copy_into_live_clears_a_read_only_source_attribute() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("yapstack.db.pre-sync-backup");
        let live = dir.path().join("yapstack.db");
        std::fs::write(&src, b"backup-bytes").unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o444)).unwrap();

        copy_into_live(&src, &live).expect("a read-only backup must still restore");

        assert_eq!(std::fs::read(&live).unwrap(), b"backup-bytes");
        let mode = std::fs::metadata(&live).unwrap().permissions().mode();
        assert_eq!(mode & 0o200, 0o200, "the restored live DB must be writable");
        assert_eq!(mode & 0o022, 0, "…for the OWNER only, not the world");
    }

    /// F1.4 empty-live guard: refuse to cut over a freshly-created empty live DB while
    /// recovery artifacts are present (rather than enshrining the empty DB).
    #[test]
    fn cutover_refuses_empty_live_with_recovery_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        let svc = std::sync::Arc::new(crate::db_service::DbService::open(&path).unwrap());
        // A leftover recovery artifact beside a fresh, empty live DB.
        std::fs::write(backup_db_path(&path), b"pretend-prior-backup").unwrap();
        assert!(!crr_prepared(&path));

        let err = perform_cutover(&path, &svc).expect_err("must refuse an empty live");
        assert!(err.contains("cutover refused"), "{err}");
        // The empty live was NOT turned into a CRR DB.
        assert!(!crr_prepared(&path));
    }

    /// F1.3 stale-backup preservation: a pre-existing backup is MOVED aside (timestamped),
    /// never deleted; both files exist afterward and the old bytes survive verbatim.
    #[test]
    fn cutover_moves_existing_backup_aside_never_deletes_it() {
        let (dir, path, svc) = cutover_fixture();
        let backup = backup_db_path(&path);
        std::fs::write(&backup, b"PRIOR-BACKUP-KEEP-ME").unwrap();

        perform_cutover(&path, &svc).expect("cutover");

        assert!(backup.exists(), "new pre-sync backup present");
        let mut aside = None;
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            if name.starts_with("yapstack.db.pre-sync-backup.") {
                aside = Some(dir.path().join(name));
            }
        }
        let aside = aside.expect("moved-aside timestamped backup must exist");
        assert_eq!(
            std::fs::read(&aside).unwrap(),
            b"PRIOR-BACKUP-KEEP-ME",
            "the old backup was preserved verbatim, not deleted"
        );
        assert!(crr_prepared(&path), "cutover still completed");
    }

    /// A drain whose only lane runs until it is told to stop, then sets `ended`.
    fn fake_drain(ended: &Arc<AtomicBool>) -> DrainHandle {
        let shutdown = Arc::new(AtomicBool::new(false));
        let (stop, ended) = (shutdown.clone(), ended.clone());
        DrainHandle {
            shutdown,
            join: Some(std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                ended.store(true, Ordering::SeqCst);
            })),
            audio_shutdown: Arc::default(),
            audio_join: None,
            sse_shutdown: None,
            sse_join: None,
            kick_shutdown: None,
            kick_join: None,
        }
    }

    #[test]
    fn stopping_sync_while_it_is_being_turned_on_wins() {
        let runtime = SyncRuntimeState::default();
        let stops_seen = runtime.lock().unwrap().stops;
        stop_sync(&runtime, || Ok(())).unwrap();
        let told =
            start_unless_stopped::<()>(&runtime, stops_seen, || panic!("sync must not start"))
                .unwrap_err();
        assert_eq!(told, STOPPED_MEANWHILE);
        assert!(runtime.lock().unwrap().drain.is_none());

        // Turning it on afterwards works.
        let ended = Arc::default();
        let stops_seen = runtime.lock().unwrap().stops;
        start_unless_stopped(&runtime, stops_seen, || Ok((fake_drain(&ended), ()))).unwrap();
        stop_sync(&runtime, || Ok(())).unwrap();
        assert!(ended.load(Ordering::SeqCst));
    }

    #[test]
    fn stopping_sync_as_it_starts_waits_then_stops_it_before_recording() {
        let runtime = SyncRuntimeState::default();
        let ended = Arc::<AtomicBool>::default();
        let (starting, started) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|s| {
            let (runtime, ended) = (&runtime, &ended);
            s.spawn(move || {
                start_unless_stopped(runtime, 0, || {
                    starting.send(()).unwrap();
                    wait.recv().unwrap();
                    Ok((fake_drain(ended), ()))
                })
                .unwrap();
            });
            started.recv().unwrap();
            let stopping = s.spawn(|| stop_sync(runtime, || Ok(ended.load(Ordering::SeqCst))));
            go.send(()).unwrap();
            assert!(
                stopping.join().unwrap().unwrap(),
                "the session is written once nothing can write it again"
            );
        });
        assert!(runtime.lock().unwrap().drain.is_none());
    }

    #[test]
    fn turning_sync_on_again_ends_the_old_drain_first() {
        let runtime = SyncRuntimeState::default();
        let ended = Arc::<AtomicBool>::default();
        start_unless_stopped(&runtime, 0, || Ok((fake_drain(&ended), ()))).unwrap();
        let second = Arc::default();
        start_unless_stopped(&runtime, 0, || {
            assert!(ended.load(Ordering::SeqCst));
            Ok((fake_drain(&second), ()))
        })
        .unwrap();
        stop_sync(&runtime, || Ok(())).unwrap();
    }

    /// End-to-end identity lifecycle against the REAL backing store (OS keychain in release,
    /// the dev file store in debug): migration out of a session-only install, survival across
    /// sign-out, and a stable id on re-login. Gated `#[ignore]` because store access is
    /// unavailable/headless in CI; run explicitly with `cargo test --features sync -- --ignored`.
    /// Non-destructive: it backs up and restores whatever entries the machine already holds. The
    /// cache is reset at each checkpoint so the assertions exercise the persistent store, not
    /// just the in-memory cache.
    #[test]
    #[ignore = "touches the real credential store (backs up + restores); run with --ignored"]
    fn identity_survives_session_clear() {
        let orig_session = load_session_from_store().ok().flatten();
        let orig_identity = load_identity_from_store().ok().flatten();
        let _ = store_delete(KEYCHAIN_ACCOUNT, "test_reset");
        let _ = store_delete(KEYCHAIN_ACCOUNT_IDENTITY, "test_reset");
        reset_cache_for_test();

        // A pre-upgrade install: identity lives ONLY in the session entry.
        let seed = [7u8; 32];
        let client_id = Uuid::from_u128(1234);
        let session = Session {
            server_url: "https://relay.test".into(),
            email: "id-test@example.com".into(),
            vault_key_b64: B64.encode([1u8; 32]),
            epoch: 0,
            tenant_id: Uuid::nil(),
            bearer: "t".into(),
            refresh_token: None,
            device_fingerprint: None,
            sync_enabled: false,
            client_id,
            device_sk_b64: B64.encode(seed),
            salt_enc_b64: None,
            roster_counter: 0,
            roster_fingerprint: None,
        };
        store_session(&session).unwrap();

        // First resolve migrates the session identity into the identity entry.
        let (got_seed, got_id) = load_or_create_device_identity().unwrap();
        assert_eq!(got_id, client_id);
        assert_eq!(got_seed, seed);
        // Re-read from the persistent store (not just the cache) to prove it was written.
        reset_cache_for_test();
        assert_eq!(load_identity().unwrap().unwrap().client_id, client_id);

        // Sign out clears the session but MUST preserve the identity.
        clear_session().unwrap();
        reset_cache_for_test();
        assert!(load_session().unwrap().is_none());
        assert_eq!(load_identity().unwrap().unwrap().client_id, client_id);

        // Sign back in on the SAME install → SAME client_id (no phantom pending device).
        let (_, relogin_id) = load_or_create_device_identity().unwrap();
        assert_eq!(relogin_id, client_id);

        // Restore the machine's original credential-store state.
        let _ = store_delete(KEYCHAIN_ACCOUNT_IDENTITY, "test_reset");
        let _ = store_delete(KEYCHAIN_ACCOUNT, "test_reset");
        reset_cache_for_test();
        if let Some(s) = orig_session {
            let _ = store_session(&s);
        }
        if let Some(i) = orig_identity {
            let _ = store_identity(&i);
        }
    }

    #[test]
    fn a_saved_list_only_moves_forward() {
        use saved_list::{ListRefused, SavedList};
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

    // ----- Key-wrapped session store (T029) -----
    //
    // Exercises the RELEASE session store's crypto/file/migration/degrade logic against an
    // in-memory `SessionKeyStore` fake + a temp file (the "mockable keychain seam"), so the
    // production path is verified in `cargo test` (a debug build) without a real keychain and
    // without perturbing the dev-file store.
    mod session_store {
        use super::super::*;
        use std::cell::RefCell;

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

        fn temp_enc_path() -> PathBuf {
            std::env::temp_dir().join(format!("yapstack-sess-test-{}.enc", Uuid::new_v4()))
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

        /// A session with realistically LARGE token/key material — the exact payload that
        /// overflowed the Windows keychain when stored inline.
        fn sample_session() -> Session {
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
            }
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
        fn sealed_path_is_identical_at_boot_read_and_signin_write() {
            // R6 item 4(c): the sealed-session path MUST be the same at the boot READ and the
            // sign-in WRITE. Both go through `resolve_session_enc_path(Some(config_dir))` with
            // the SAME resolved store dir, so they are byte-identical.
            let config_dir = std::env::temp_dir().join(format!("yapstack-cfg-{}", Uuid::new_v4()));
            let boot_read = resolve_session_enc_path(Some(&config_dir)).unwrap();
            let signin_write = resolve_session_enc_path(Some(&config_dir)).unwrap();
            assert_eq!(
                boot_read, signin_write,
                "boot read and sign-in write resolve to the SAME sealed file"
            );
            assert_eq!(
                boot_read,
                config_dir.join(SESSION_ENC_FILENAME),
                "resolves under the config dir, deterministically"
            );
        }

        #[test]
        fn pre_init_fallback_path_diverges_from_config_path() {
            // The bug this guards against: a session touch BEFORE `init_credential_store` sets
            // SESSION_STORE_DIR resolves via the `None` → temp-dir fallback, which does NOT
            // equal the post-init config-dir path — so a boot read that raced ahead of init
            // would look in the temp dir while sign-in wrote under the config dir. lib.rs now
            // hoists init before every session touch; this asserts the divergence the reorder
            // eliminates (config_dir is deliberately not the temp dir).
            let config_dir = std::env::temp_dir().join(format!("yapstack-cfg-{}", Uuid::new_v4()));
            // In a debug (test) build the temp fallback is retained (dev ergonomics), so a
            // `None` store dir resolves under the temp dir. R10 fix 2 removes this fallback in
            // RELEASE; the release-error behaviour is asserted via the seam below.
            let pre_init = resolve_session_enc_path(None).unwrap();
            let post_init = resolve_session_enc_path(Some(&config_dir)).unwrap();
            assert_ne!(
                pre_init, post_init,
                "pre-init temp fallback must NOT collide with the config-dir path (the mismatch)"
            );
            assert_eq!(pre_init, fallback_dir().join(SESSION_ENC_FILENAME));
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
        fn windows_cred_target_name_matches_keyring_convention() {
            // R5 wire-compat: keyring's Windows backend keys the credential by
            // `{username}.{service}` (keyring-3.6.3/src/windows.rs:378). Our shim MUST produce
            // the identical target so an entry written by either is readable by the other.
            assert_eq!(
                cred_target_name(KEYCHAIN_ACCOUNT_SESSION_KEY, KEYCHAIN_SERVICE),
                "session-key-v1.dev.yapstack.app.sync"
            );
            assert_eq!(
                cred_target_name(KEYCHAIN_ACCOUNT_IDENTITY, KEYCHAIN_SERVICE),
                "identity-v1.dev.yapstack.app.sync"
            );
        }

        #[test]
        fn windows_cred_blob_is_keyring_utf16le_and_round_trips() {
            // R5 wire-compat: keyring stores the value as little-endian UTF-16 with NO NUL
            // terminator (keyring-3.6.3/src/windows.rs:86-88). Assert the exact byte layout and
            // a decode round-trip over ASCII, multi-byte, and non-BMP (surrogate-pair) chars —
            // the wrapping-key entry is base64 (ASCII) but the encoding must be fully general.
            assert_eq!(cred_encode_blob("AB"), vec![0x41, 0x00, 0x42, 0x00]);
            assert_eq!(cred_encode_blob(""), Vec::<u8>::new());
            for v in ["", "session-key-b64==", "héllo 世界", "emoji 😀 tail"] {
                assert_eq!(
                    cred_decode_blob(&cred_encode_blob(v)),
                    v,
                    "UTF-16LE blob must round-trip for {v:?}"
                );
                // No NUL terminator: byte length is exactly 2 per UTF-16 code unit.
                assert_eq!(cred_encode_blob(v).len(), v.encode_utf16().count() * 2);
            }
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
        fn release_resolution_without_store_dir_is_error_not_temp() {
            // R10 fix 2: model the RELEASE build via the seam (allow_temp_fallback = false). An
            // unresolved store dir must be an Err — NEVER a silent %TEMP% path — so a sign-in
            // WRITE fails loudly and a boot READ degrades with a clear log instead of sealing the
            // real session under a temp dir.
            let err = resolve_session_enc_path_seam(None, false);
            assert!(
                err.is_err(),
                "release resolution with no store dir must ERROR, not fall back to %TEMP%"
            );
            // With a store dir it resolves deterministically under it, in BOTH modes.
            let dir = std::env::temp_dir().join(format!("yapstack-r10-{}", Uuid::new_v4()));
            assert_eq!(
                resolve_session_enc_path_seam(Some(&dir), false).unwrap(),
                dir.join(SESSION_ENC_FILENAME)
            );
            assert_eq!(
                resolve_session_enc_path_seam(Some(&dir), true).unwrap(),
                dir.join(SESSION_ENC_FILENAME)
            );
            // The DEBUG seam retains the temp fallback (dev ergonomics + unit tests).
            assert_eq!(
                resolve_session_enc_path_seam(None, true).unwrap(),
                fallback_dir().join(SESSION_ENC_FILENAME)
            );
        }

        #[test]
        fn boot_read_error_leaves_cache_unloaded_for_retry() {
            // R10 fix 3: a transient store READ error (Err) must NOT be cached as signed-out —
            // `resolve_cache_from_reads` returns loaded=false so a later poll-driven access
            // retries. A clean Ok(None) IS a genuine signed-out and marks the cache loaded.
            let (s, i, loaded) = resolve_cache_from_reads(Err("boom".into()), Ok(None));
            assert!(s.is_none() && i.is_none());
            assert!(
                !loaded,
                "a read Err must leave the cache UNLOADED (retry), not cache signed-out"
            );

            // A clean signed-out marks the cache loaded (no needless retry).
            let (_, _, loaded_clean) = resolve_cache_from_reads(Ok(None), Ok(None));
            assert!(
                loaded_clean,
                "a clean Ok(None) is a genuine signed-out → cache it"
            );

            // A subsequent SUCCESSFUL read populates the cache.
            let (s3, _, loaded3) = resolve_cache_from_reads(Ok(Some(sample_session())), Ok(None));
            assert!(
                s3.is_some() && loaded3,
                "a later successful read populates the cache"
            );

            // An identity-read error alone also blocks marking loaded.
            let (_, _, loaded4) = resolve_cache_from_reads(Ok(None), Err("id-boom".into()));
            assert!(
                !loaded4,
                "an identity read Err also leaves the cache unloaded"
            );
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

        #[test]
        fn read_log_step_logs_first_failure_and_recovery_only() {
            // R10.1 N3: transition-gated — the FIRST failure and the recovery log; steady-state
            // failing polls and steady-state healthy polls are silent (bounded log growth).
            let mut prev = false;
            // First failure surfaces.
            assert_eq!(read_log_step(&mut prev, true), ReadLogEdge::Failure);
            // Repeated failures are silent (this is the unbounded-warn fix).
            assert_eq!(read_log_step(&mut prev, true), ReadLogEdge::Silent);
            assert_eq!(read_log_step(&mut prev, true), ReadLogEdge::Silent);
            // Recovery surfaces once.
            assert_eq!(read_log_step(&mut prev, false), ReadLogEdge::Recovery);
            // Steady healthy is silent.
            assert_eq!(read_log_step(&mut prev, false), ReadLogEdge::Silent);
            // A fresh failure edge surfaces again (no permanent suppression).
            assert_eq!(read_log_step(&mut prev, true), ReadLogEdge::Failure);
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

        /// Item 1 (fix): the GREEN counterpart to `signout_erases_...` — the per-account anchor
        /// (the SPEC's home for the anti-substitution baselines) SURVIVES a routine sign-out,
        /// so the next sign-in stays a KNOWN device instead of reverting to TOFU. Uses a unique
        /// (server, email) so its keychain/dev-file entry cannot collide with other tests.
        #[test]
        fn account_anchor_survives_signout_keeping_c3_and_counter_baselines() {
            let _slot = super::SESSION_SLOT.blocking_lock();
            let ks = FakeKeyStore::default();
            let path = temp_enc_path();
            let server = "https://anchor-survive-test.invalid";
            let email = "known-device@example.test";
            let real_salt = [0xABu8; 16];

            // Anchor a KNOWN device (as signup/login/enable do) + store the sealed session.
            store_account_anchor(
                server,
                email,
                &AccountAnchor {
                    tenant_id: Uuid::new_v4(),
                    epoch: 0,
                    salt_enc_b64: Some(B64.encode(real_salt)),
                    roster_counter: 7,
                    roster_fingerprint: Some("fp".into()),
                    list_key: None,
                    members: None,
                    removed: Vec::new(),
                    forgotten: false,
                },
            )
            .unwrap();
            let mut known = sample_session();
            known.server_url = server.into();
            known.email = email.into();
            store_session_wrapped(&ks, &path, &known).unwrap();

            // Routine sign-out deletes the sealed session but MUST NOT touch the anchor.
            clear_session_wrapped(&ks, &path).unwrap();
            assert!(
                load_session_wrapped(&ks, &path).unwrap().is_none(),
                "the sealed session is gone after sign-out"
            );

            // The anchor survives with baselines intact → a known device on next sign-in.
            let anchor = load_account_anchor(server, email)
                .unwrap()
                .expect("anchor survives sign-out");
            assert_eq!(
                anchor.roster_counter, 7,
                "§7.4 anti-rollback floor preserved"
            );
            let baseline = B64
                .decode(anchor.salt_enc_b64.as_ref().unwrap().as_bytes())
                .unwrap();
            assert_eq!(baseline, real_salt, "§3.2-C3 salt baseline preserved");
            let hostile = [0xCDu8; 16];
            assert!(
                baseline != hostile,
                "a substituted salt would now be FLAGGED (C3), not silently TOFU-accepted"
            );

            // `sync_forget_account` stops the salt check but keeps the anchor, marked.
            forget_account_anchor(server, email).unwrap();
            assert!(
                !salt_is_unexpected(server, email, &hostile).unwrap(),
                "a forgotten anchor flags no salt"
            );
            let forgotten = load_account_anchor(server, email).unwrap().unwrap();
            assert!(forgotten.forgotten && forgotten.roster_counter == 7);
            let _ = std::fs::remove_file(&path);
        }
    }

    // ----- Typed relay connection probe (T025) -----
    //
    // Live-server cases use a one-shot raw-HTTP responder over a loopback socket (no extra
    // deps; mirrors the `yapstack-sync` transport.rs idiom). Plain-HTTP servers are probed
    // via explicit `http://` URLs so URL normalization does not force `https` onto them;
    // normalization itself is covered by a pure unit test.
    mod probe {
        use super::super::*;
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::thread;

        const APP: &str = "1.0.0";

        /// Read the request until end-of-headers so the client's write completes before we
        /// reply and close.
        fn drain_request(sock: &mut TcpStream) {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                let n = sock.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
        }

        /// Spawn a one-shot responder that serves `response` to the first connection.
        fn serve_once(response: String) -> (String, thread::JoinHandle<()>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = thread::spawn(move || {
                if let Ok((mut sock, _)) = listener.accept() {
                    drain_request(&mut sock);
                    let _ = sock.write_all(response.as_bytes());
                    let _ = sock.flush();
                }
            });
            (format!("http://{addr}"), handle)
        }

        fn http_response(status_line: &str, content_type: &str, body: &str) -> String {
            format!(
                "HTTP/1.1 {status_line}\r\ncontent-type: {content_type}\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
        }

        #[tokio::test(flavor = "current_thread")]
        async fn ok_returns_versions_latency_and_normalized_url() {
            let body =
                r#"{"protocol_version":1,"min_client_version":"1.0.0","engine_version":"0.16.3"}"#;
            let (base, handle) = serve_once(http_response("200 OK", "application/json", body));
            // Pass a trailing slash: normalization must strip it before `/sync/info`.
            let ok = probe_relay(&format!("{base}/"), APP, Duration::from_secs(5))
                .await
                .expect("a valid relay must probe ok");
            assert_eq!(ok.engine_version, "0.16.3");
            assert_eq!(ok.protocol_version, 1);
            assert_eq!(ok.normalized_url, base);
            assert!(ok.latency_ms < 5_000);
            assert!(ok.version_advisory.is_none());
            handle.join().unwrap();
        }

        #[tokio::test(flavor = "current_thread")]
        async fn version_gap_is_advisory_not_failure() {
            let body =
                r#"{"protocol_version":1,"min_client_version":"2.0.0","engine_version":"0.16.3"}"#;
            let (base, handle) = serve_once(http_response("200 OK", "application/json", body));
            let ok = probe_relay(&base, "1.0.0", Duration::from_secs(5))
                .await
                .expect("a version gap must still succeed (advisory, not failure)");
            let adv = ok
                .version_advisory
                .expect("older client than min_client_version → advisory");
            assert_eq!(adv.min_client_version, "2.0.0");
            assert!(adv.raw.contains("2.0.0"));
            handle.join().unwrap();
        }

        #[tokio::test(flavor = "current_thread")]
        async fn html_200_is_not_a_relay() {
            let (base, handle) =
                serve_once(http_response("200 OK", "text/html", "<html>hello</html>"));
            let err = probe_relay(&base, APP, Duration::from_secs(5))
                .await
                .unwrap_err();
            match err {
                RelayProbeError::NotARelay { raw } => assert!(raw.contains("html")),
                other => panic!("expected NotARelay for an HTML 200, got {other:?}"),
            }
            handle.join().unwrap();
        }

        #[tokio::test(flavor = "current_thread")]
        async fn wrong_json_200_is_not_a_relay() {
            let (base, handle) = serve_once(http_response(
                "200 OK",
                "application/json",
                r#"{"res":"pong"}"#,
            ));
            let err = probe_relay(&base, APP, Duration::from_secs(5))
                .await
                .unwrap_err();
            assert!(matches!(err, RelayProbeError::NotARelay { .. }));
            handle.join().unwrap();
        }

        #[tokio::test(flavor = "current_thread")]
        async fn partial_sentinel_200_is_not_a_relay() {
            // engine_version present but protocol_version missing → sentinel must still fail.
            let (base, handle) = serve_once(http_response(
                "200 OK",
                "application/json",
                r#"{"engine_version":"0.16.3"}"#,
            ));
            let err = probe_relay(&base, APP, Duration::from_secs(5))
                .await
                .unwrap_err();
            assert!(matches!(err, RelayProbeError::NotARelay { .. }));
            handle.join().unwrap();
        }

        #[tokio::test(flavor = "current_thread")]
        async fn non_2xx_is_not_a_relay() {
            let (base, handle) = serve_once(http_response("404 Not Found", "text/plain", "nope"));
            let err = probe_relay(&base, APP, Duration::from_secs(5))
                .await
                .unwrap_err();
            match err {
                RelayProbeError::NotARelay { raw } => assert!(raw.contains("404")),
                other => panic!("expected NotARelay for a 404, got {other:?}"),
            }
            handle.join().unwrap();
        }

        #[tokio::test(flavor = "current_thread")]
        async fn connection_refused_is_unreachable() {
            // Bind then immediately drop → a closed port on loopback (refused on connect).
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            drop(listener);
            let err = probe_relay(&format!("http://{addr}"), APP, Duration::from_secs(5))
                .await
                .unwrap_err();
            assert!(
                matches!(err, RelayProbeError::Unreachable { .. }),
                "refused connect must be Unreachable, got {err:?}"
            );
        }

        #[tokio::test(flavor = "current_thread")]
        async fn hanging_handler_times_out_as_unreachable() {
            // Accept but never respond; a short budget must trip reqwest's is_timeout().
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = thread::spawn(move || {
                if let Ok((mut sock, _)) = listener.accept() {
                    drain_request(&mut sock);
                    thread::sleep(Duration::from_millis(500));
                    // Drop without responding — the client times out first.
                    drop(sock);
                }
            });
            let err = probe_relay(&format!("http://{addr}"), APP, Duration::from_millis(150))
                .await
                .unwrap_err();
            assert!(
                matches!(err, RelayProbeError::Unreachable { .. }),
                "timeout must be Unreachable, got {err:?}"
            );
            handle.join().unwrap();
        }

        #[test]
        fn normalize_prepends_https_and_strips_trailing_slashes() {
            assert_eq!(
                normalize_relay_url("sync.yapstack.app"),
                "https://sync.yapstack.app"
            );
            assert_eq!(
                normalize_relay_url("  sync.yapstack.app/  "),
                "https://sync.yapstack.app"
            );
            assert_eq!(
                normalize_relay_url("https://relay.test///"),
                "https://relay.test"
            );
            // An explicit http scheme is a deliberate user choice — never silently upgraded.
            assert_eq!(
                normalize_relay_url("http://192.168.1.9:8080/"),
                "http://192.168.1.9:8080"
            );
        }

        #[test]
        fn version_advisory_direction_and_edges() {
            // Older core → advisory ("update this app"). (T029: this genuine gap still nags.)
            assert!(compute_version_advisory("0.9.0", "1.0.0").is_some());
            // Equal or newer → no advisory (never "the server is behind").
            assert!(compute_version_advisory("1.0.0", "1.0.0").is_none());
            assert!(compute_version_advisory("1.2.0", "1.0.0").is_none());
            // ADR 0006 §5.9: semver precedence, prerelease-aware. A pre-release is older than
            // its release, so the relay's default floor is itself a prerelease
            // (`1.0.0-alpha.0`) and the owner's alpha builds aren't nagged.
            assert!(compute_version_advisory("1.0.0-alpha.12", "1.0.0-alpha.0").is_none());
            assert!(compute_version_advisory("1.0.0-alpha.12", "1.0.0").is_some());
            assert!(client_is_older("1.0.0-alpha.11", "1.0.0-alpha.12"));
            assert!(!client_is_older("1.0.0-alpha.12", "1.0.0-alpha.12"));
            assert!(client_is_older("1.0.0-alpha.12", "1.0.0"));
            assert!(
                client_is_older("1.0.0-alpha.9", "1.0.0-alpha.10"),
                "numeric identifiers"
            );
            assert!(
                client_is_older("1.0.0-alpha", "1.0.0-alpha.1"),
                "fewer fields is lower"
            );
            assert!(
                client_is_older("1.0.0-alpha.1", "1.0.0-beta"),
                "alphanumeric order"
            );
            assert!(
                !client_is_older("1.0.0+build.5", "1.0.0"),
                "build metadata is ignored"
            );
            // A release is NOT older than its own pre-release.
            assert!(compute_version_advisory("1.0.0", "1.0.0-alpha.1").is_none());
            // A genuinely older core is still flagged even when it carries a pre-release tag.
            assert!(compute_version_advisory("0.9.0-beta.1", "1.0.0").is_some());
            // Unparseable server value → no manufactured advisory.
            assert!(compute_version_advisory("1.0.0", "not-a-version").is_none());
        }

        #[test]
        fn tls_classifier_matches_rustls_phrasings_only() {
            assert!(chain_looks_like_tls(
                "error sending request: invalid peer certificate: UnknownIssuer"
            ));
            assert!(chain_looks_like_tls(
                "received fatal alert: HandshakeFailure"
            ));
            assert!(chain_looks_like_tls("rustls: corrupt message"));
            // A plain refused / DNS connect error must NOT be read as TLS.
            assert!(!chain_looks_like_tls(
                "tcp connect error: Connection refused (os error 61)"
            ));
            assert!(!chain_looks_like_tls(
                "dns error: failed to lookup address information"
            ));
        }
    }

    /// SSE-latency tranche: the wake gate, the reconnect backoff schedule, the write-kick
    /// debounce settle logic, and the wake-coalescing invariant.
    mod liveness {
        use super::super::*;
        use std::time::{Duration, Instant};

        #[test]
        fn wake_gate_skips_already_merged_seqs() {
            // Unknown watermark → always wake (we cannot prove we are caught up).
            assert!(should_wake(1, i64::MIN));
            assert!(should_wake(0, i64::MIN));
            // Known watermark → only a seq strictly beyond what we merged is worth a pull.
            assert!(should_wake(11, 10), "a newer seq wakes");
            assert!(!should_wake(10, 10), "our own tip does not re-trigger");
            assert!(!should_wake(9, 10), "an already-merged seq is skipped");
        }

        #[test]
        fn sse_backoff_doubles_and_caps() {
            // 1s → 2 → 4 → 8 → 16 → 30 (capped) → 30 (stays capped).
            let mut d = SSE_BACKOFF_INITIAL;
            assert_eq!(d, Duration::from_secs(1));
            let expected = [2u64, 4, 8, 16, 30, 30, 30];
            for want in expected {
                d = next_sse_backoff(d);
                assert_eq!(d, Duration::from_secs(want), "backoff step to {want}s");
            }
            assert_eq!(d, SSE_BACKOFF_MAX, "never exceeds the cap");
        }

        #[test]
        fn kick_wait_is_trailing_debounce() {
            let now = Instant::now();
            // No pending write → block for a kick.
            assert_eq!(kick_wait(None, now), KickWait::Idle);
            // Deadline reached (or passed) with no newer write → fire once.
            assert_eq!(kick_wait(Some(now), now), KickWait::Fire);
            assert_eq!(
                kick_wait(Some(now - Duration::from_millis(1)), now),
                KickWait::Fire
            );
            // Deadline in the future (a write pushed it out) → keep waiting, do not fire yet.
            // This is the recording-workload guard: continuous writes keep pushing the deadline
            // so the kick never settles and the session rides DRAIN_INTERVAL.
            match kick_wait(Some(now + KICK_DEBOUNCE), now) {
                KickWait::WaitFor(d) => assert!(d <= KICK_DEBOUNCE && d > Duration::ZERO),
                other => panic!("expected WaitFor, got {other:?}"),
            }
        }

        /// The load-bearing anti-busy-loop invariant: `Notify::notify_one` stores AT MOST ONE
        /// permit, so N wakes arriving during an in-flight cycle collapse into exactly ONE
        /// queued follow-up cycle — never a storm. Uses a local `Notify` (identical primitive
        /// to `drain_wake`) so the assertion is deterministic and isolated from other tests.
        #[tokio::test(flavor = "current_thread")]
        async fn wakes_coalesce_to_one_followup() {
            let n = tokio::sync::Notify::new();
            // Five wakes arrive while the "drain" is busy (nobody awaiting yet).
            for _ in 0..5 {
                n.notify_one();
            }
            // The next idle wait returns immediately (the single stored permit)...
            tokio::time::timeout(Duration::from_millis(100), n.notified())
                .await
                .expect("one coalesced permit must wake the first follow-up");
            // ...but a SECOND wait blocks: the five wakes produced only ONE follow-up.
            assert!(
                tokio::time::timeout(Duration::from_millis(50), n.notified())
                    .await
                    .is_err(),
                "coalesced wakes must not queue a second follow-up cycle"
            );
        }

        /// Spawn a debouncer and return once it has claimed `KICK_GEN` (and so armed: both
        /// happen in one critical section). Waiting on `KICK_ARMED` instead is vacuous when an
        /// earlier debouncer already set it, which let the test race the new thread's start.
        fn spawn_debouncer_and_await_claim() -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
            use std::sync::atomic::Ordering;
            let claimed = KICK_GEN.load(Ordering::SeqCst) + 1;
            let handle = spawn_write_kick_debouncer().unwrap();
            let t0 = Instant::now();
            while KICK_GEN.load(Ordering::SeqCst) < claimed {
                assert!(
                    t0.elapsed() < Duration::from_secs(30),
                    "debouncer thread never claimed its generation"
                );
                std::thread::yield_now();
            }
            handle
        }

        /// Regression guard for the re-enable disarm bug: `sync_enable` spawns the NEW
        /// debouncer (inside `spawn_drain`) BEFORE it joins the OLD handle's debouncer
        /// (`prev.stop()`). Without generation ownership (`KICK_GEN`) the stale debouncer's
        /// final `KICK_ARMED = false` clobbered the flag the live one had just set, turning
        /// `note_local_write` into a permanent no-op so every push-kick was dropped.
        ///
        /// This reproduces the exact ordering with the REAL `spawn_write_kick_debouncer` +
        /// stop/join, then asserts the invariant: a live debouncer stays armed.
        #[test]
        fn stale_debouncer_shutdown_disarms_the_live_debouncer() {
            use std::sync::atomic::Ordering;
            let _serial = super::SESSION_SLOT.blocking_lock();
            KICK_ARMED.store(false, Ordering::SeqCst);

            // The OLD drain's debouncer — still alive in SyncRuntimeState (e.g. after a
            // terminal refresh `break`). This is the thread `prev.stop()` will join.
            let (old_shutdown, old_join) = spawn_debouncer_and_await_claim();

            // sync_enable runs `spawn_drain` FIRST → a NEW debouncer is spawned and arms.
            let (new_shutdown, new_join) = spawn_debouncer_and_await_claim();

            // ...THEN `prev.stop()` joins the OLD debouncer, whose final statement stores
            // KICK_ARMED = false.
            old_shutdown.store(true, Ordering::SeqCst);
            kick_channel().cv.notify_all();
            old_join.join().unwrap();

            // Capture the observable state: a LIVE (new) debouncer still exists, so the flag
            // must be armed and a kick must register a deadline.
            let armed_with_live_debouncer = KICK_ARMED.load(Ordering::Acquire);
            *kick_channel()
                .deadline
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            note_local_write();
            let kick_registered = kick_channel()
                .deadline
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some();

            // Tear down the still-live new debouncer and reset the globals for other tests.
            new_shutdown.store(true, Ordering::SeqCst);
            kick_channel().cv.notify_all();
            new_join.join().unwrap();
            *kick_channel()
                .deadline
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            KICK_ARMED.store(false, Ordering::SeqCst);

            assert!(
                armed_with_live_debouncer,
                "a live debouncer must remain armed after a STALE debouncer shuts down"
            );
            assert!(
                kick_registered,
                "note_local_write must register a kick while a live debouncer exists"
            );
        }

        /// `note_local_write` is a cheap no-op when no drain (hence no debouncer) is armed —
        /// it must never panic or set a stray deadline that a later drain would over-fire on.
        #[test]
        fn note_local_write_is_noop_when_unarmed() {
            let _serial = super::SESSION_SLOT.blocking_lock();
            // KICK_ARMED starts false in a unit-test process (no debouncer thread).
            KICK_ARMED.store(false, std::sync::atomic::Ordering::SeqCst);
            *kick_channel()
                .deadline
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            note_local_write();
            assert_eq!(
                *kick_channel().deadline.lock().unwrap(),
                None,
                "an unarmed kick must not set a deadline"
            );
        }
    }

    #[test]
    fn backfill_walk_waits_for_the_first_drain_cycle_then_falls_open() {
        let _slot = SESSION_SLOT.blocking_lock();
        // Boot stagger: the audio lane's backfill walk holds off until the changeset drain has
        // completed ONE cycle, so it is not competing for the write lock during the boot burst
        // (catch-up merge + capture + self-heal). It is a POLITENESS gate, never a dependency:
        // it fails open on a budget so a slow, wedged, or absent drain can never stop a device
        // from backing up its library.
        let never_stop = AtomicBool::new(false);

        // Un-signalled: the waiter times out and reports that it did NOT wait for a cycle.
        reset_first_drain_cycle();
        let t0 = Instant::now();
        assert!(
            !wait_for_first_drain_cycle(&never_stop, Duration::from_millis(120)),
            "an un-signalled gate must fall open on the budget, not block forever"
        );
        assert!(
            t0.elapsed() >= Duration::from_millis(100),
            "the waiter actually waited out its budget"
        );

        // Signalled by a completed cycle: the waiter is released promptly.
        let signaller = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(40));
            note_first_drain_cycle_done();
        });
        let t1 = Instant::now();
        assert!(
            wait_for_first_drain_cycle(&never_stop, Duration::from_secs(10)),
            "a completed drain cycle releases the walk"
        );
        assert!(
            t1.elapsed() < Duration::from_secs(5),
            "released by the signal, not by the budget"
        );
        signaller.join().unwrap();

        // The latch is one-way and re-entrant until the next drain spawn re-arms it.
        assert!(wait_for_first_drain_cycle(
            &never_stop,
            Duration::from_millis(1)
        ));
        note_first_drain_cycle_done();
        assert!(wait_for_first_drain_cycle(
            &never_stop,
            Duration::from_millis(1)
        ));

        // A stopping lane never waits at all (shutdown must not be delayed by the gate).
        reset_first_drain_cycle();
        let stopping = AtomicBool::new(true);
        let t2 = Instant::now();
        assert!(!wait_for_first_drain_cycle(
            &stopping,
            Duration::from_secs(30)
        ));
        assert!(
            t2.elapsed() < Duration::from_secs(1),
            "a stopping lane returns immediately"
        );
        // Leave the global latch open so no other test in this process can be gated by it.
        note_first_drain_cycle_done();
    }
}

#[cfg(test)]
mod recording_folder_tests {
    use super::*;

    const ID: &str = "11111111-1111-4111-8111-111111111111";

    /// A library with one recording folder (`own`) and one it doesn't record into (`other`).
    struct Library {
        _root: tempfile::TempDir,
        conn: rusqlite::Connection,
        own: PathBuf,
        other: PathBuf,
        parts: u32,
    }

    impl Library {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let base = root.path().canonicalize().unwrap();
            let (own, other) = (base.join("own"), base.join("other"));
            for dir in [&own, &other, &own.join("inner")] {
                std::fs::create_dir_all(dir).unwrap();
            }
            let conn = rusqlite::Connection::open(base.join("t.db")).unwrap();
            for m in yapstack_schema::migrations() {
                conn.execute_batch(m.sql).unwrap();
            }
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS audio_save_locations (dir TEXT PRIMARY KEY, registered_at TEXT)",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO audio_save_locations (dir) VALUES (?1)",
                [own.to_str().unwrap()],
            )
            .unwrap();
            Library {
                _root: root,
                conn,
                own,
                other,
                parts: 0,
            }
        }

        fn dirs(&self) -> Vec<PathBuf> {
            crate::db::recorded_into(&self.conn)
        }

        /// A part row for `session` at `path`, with a new id.
        fn part(&mut self, session: &str, path: &str) -> String {
            self.parts += 1;
            let id = Uuid::new_v4().to_string();
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO sessions (id, title, source, status) VALUES (?1, 't', 'MicOnly', 'completed')",
                    [session],
                )
                .unwrap();
            self.conn
                .execute(
                    "INSERT INTO session_audio_parts (id, session_id, part_index, file_path, format, duration_seconds, sample_rate, created_at) \
                     VALUES (?1, ?2, ?3, ?4, 'wav', 1, 16000, 'now')",
                    rusqlite::params![id, session, self.parts, path],
                )
                .unwrap();
            id
        }
    }

    fn write(path: &Path) -> String {
        std::fs::write(path, b"audio").unwrap();
        path.to_string_lossy().into_owned()
    }

    /// Only a recording in a folder this device records into, named after its session, is
    /// queued at start-up, and one outside those folders keeps the walk from counting as done.
    #[cfg(unix)]
    #[test]
    fn only_recordings_in_the_recording_folders_are_queued() {
        let mut lib = Library::new();
        let (own, other) = (lib.own.clone(), lib.other.clone());
        let recording = write(&own.join(format!("{ID}.0.wav")));
        write(&own.join("song.0.wav"));
        write(&own.join("inner").join(format!("{ID}.0.wav")));
        write(&other.join("notes.wav"));
        write(&other.join(format!("{ID}.0.wav")));
        std::os::unix::fs::symlink(other.join("notes.wav"), own.join(format!("{ID}.5.wav")))
            .unwrap();
        let first = lib.part(ID, &recording);
        let o = own.display();
        for (session, path) in [
            (ID, format!("{o}/../other/notes.wav")),
            (ID, format!("{o}/../other/{ID}.0.wav")),
            (ID, format!("{o}/{ID}.5.wav")),
            (ID, format!("{o}/inner/{ID}.0.wav")),
            ("song", format!("{o}/song.0.wav")),
            (ID, format!("{}/{ID}.0.wav", other.display())),
            (ID, "notes.wav".to_string()),
            (ID, format!("{o}/{ID}.9.wav")),
        ] {
            lib.part(session, &path);
        }
        lib.conn
            .execute(
                "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, output_action, wav_file_path) \
                 VALUES (?1, 's', 'n', 'i', 'o', 'paste', ?2)",
                [ID, other.join("notes.wav").to_str().unwrap()],
            )
            .unwrap();

        let report = queue_own_recordings(&lib.conn, &lib.dirs()).unwrap();
        assert_eq!((report.examined, report.enqueued), (10, 1));
        assert_eq!(report.missing_file, 2, "{report:?}");
        assert!(!report.is_complete());
        let queued: Vec<String> = lib
            .conn
            .prepare("SELECT part_id FROM _yapstack_audio_upload_queue")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(queued, [first]);
    }

    #[test]
    fn the_uploader_opens_only_recordings_in_the_recording_folders() {
        let lib = Library::new();
        let dirs = lib.dirs();
        let open = open_for_upload(&dirs);
        let recording = write(&lib.own.join(format!("{ID}.0.wav")));
        let elsewhere = write(&lib.other.join(format!("{ID}.0.wav")));
        assert!(open(&recording, ID).is_ok());
        assert!(open(&elsewhere, ID).is_err());
        assert!(open(&recording, "22222222-2222-4222-8222-222222222222").is_err());
    }

    /// The upload loop's own step, with the folders it reads from the library and the app's
    /// data folder: of two queued recordings it uploads only the one in a recording folder,
    /// not one in a folder above it.
    #[test]
    fn the_upload_loop_uploads_only_recordings_in_the_recording_folders() {
        let mut lib = Library::new();
        let app_data = lib.own.parent().unwrap().join("app");
        std::fs::create_dir_all(app_data.join("audio")).unwrap();
        let dirs = recording_dirs(Some(&app_data.join("audio")), &lib.conn);
        yapstack_sync::audio::ensure_queue_table(&lib.conn).unwrap();
        let mut queued = Vec::new();
        for (n, dir) in [
            &app_data.join("audio"),
            &app_data,
            &lib.own.parent().unwrap().to_path_buf(),
        ]
        .into_iter()
        .enumerate()
        {
            let path = write(&dir.join(format!("{ID}.{n}.wav")));
            let part = lib.part(ID, &path);
            yapstack_sync::audio::enqueue(&lib.conn, &part, &path, ID, 0).unwrap();
            queued.push(part);
        }

        let ctx = yapstack_sync::audio::AudioSealContext {
            vault_key: [7; 32],
            tenant_id: [7; 16],
            epoch: 0,
        };
        static LANE: PubCell<AudioLaneSnapshot> = PubCell::new();
        let relay = yapstack_sync::transport::MockRelay::new();
        let rt = current_thread_rt("test").unwrap();
        let temp = lib.own.parent().unwrap().join("upload-tmp");
        let mut uploaded = Vec::new();
        for _ in 0..10 {
            match upload_next_recording(&rt, &lib.conn, &relay, &ctx, &temp, &dirs, &LANE).unwrap()
            {
                yapstack_sync::audio::DrainStep::Idle => break,
                yapstack_sync::audio::DrainStep::Uploaded { part_id, .. } => uploaded.push(part_id),
                _ => {}
            }
        }
        assert_eq!(uploaded, [queued[0].clone()]);
    }

    /// A single new recording counts as outstanding while its upload is in flight, not only
    /// once it is done, so the status can say it is backing up during a long upload.
    #[test]
    fn the_lane_shows_one_outstanding_while_a_single_upload_is_in_flight() {
        use yapstack_common::sync::PresignResponse;
        use yapstack_sync::transport::{MockRelay, SyncTransport};
        static LANE: PubCell<AudioLaneSnapshot> = PubCell::new();

        /// The mock relay, noting what the lane says while the upload's bytes go up.
        struct Watching {
            relay: MockRelay,
            seen: std::sync::Mutex<Vec<AudioLaneSnapshot>>,
        }
        #[async_trait::async_trait]
        impl SyncTransport for Watching {
            async fn push(
                &self,
                req: yapstack_common::sync::PushRequest,
            ) -> Result<yapstack_common::sync::PushResponse, yapstack_sync::SyncError> {
                self.relay.push(req).await
            }
            async fn pull(
                &self,
                since: i64,
                limit: i64,
            ) -> Result<yapstack_common::sync::PullResponse, yapstack_sync::SyncError> {
                self.relay.pull(since, limit).await
            }
            async fn completeness(
                &self,
            ) -> Result<yapstack_common::sync::CompletenessResponse, yapstack_sync::SyncError>
            {
                self.relay.completeness().await
            }
            async fn presign_audio(
                &self,
                sha256: &str,
                size: u64,
                part_id: &str,
                session_id: &str,
            ) -> Result<PresignResponse, yapstack_sync::SyncError> {
                self.relay
                    .presign_audio(sha256, size, part_id, session_id)
                    .await
            }
            async fn put_audio(
                &self,
                upload_url: &str,
                temp_path: &Path,
                content_length: u64,
            ) -> Result<(), yapstack_sync::SyncError> {
                self.seen.lock().unwrap().push(LANE.get());
                self.relay
                    .put_audio(upload_url, temp_path, content_length)
                    .await
            }
        }

        let mut lib = Library::new();
        let dirs = lib.dirs();
        yapstack_sync::audio::ensure_queue_table(&lib.conn).unwrap();
        let path = write(&lib.own.join(format!("{ID}.0.wav")));
        let part = lib.part(ID, &path);
        yapstack_sync::audio::enqueue_on_save(&lib.conn, &part, &path, ID).unwrap();

        let ctx = yapstack_sync::audio::AudioSealContext {
            vault_key: [7; 32],
            tenant_id: [7; 16],
            epoch: 0,
        };
        let relay = Watching {
            relay: MockRelay::new(),
            seen: Default::default(),
        };
        let rt = current_thread_rt("test").unwrap();
        let temp = lib.own.parent().unwrap().join("upload-tmp");
        let step =
            upload_next_recording(&rt, &lib.conn, &relay, &ctx, &temp, &dirs, &LANE).unwrap();
        assert!(
            matches!(step, yapstack_sync::audio::DrainStep::Uploaded { .. }),
            "{step:?}"
        );

        let seen = relay.seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "one upload");
        assert_eq!(seen[0].outstanding, 1, "{:?}", seen[0]);
        assert_eq!(seen[0].backfill_outstanding, 0, "{:?}", seen[0]);
    }

    /// Uploads checked again after a relay restore are the library, not new recordings.
    #[test]
    fn rechecked_uploads_count_as_backfill() {
        static LANE: PubCell<AudioLaneSnapshot> = PubCell::new();
        let mut lib = Library::new();
        yapstack_sync::audio::ensure_queue_table(&lib.conn).unwrap();
        let path = write(&lib.own.join(format!("{ID}.0.wav")));
        let part = lib.part(ID, &path);
        yapstack_sync::audio::enqueue_on_save(&lib.conn, &part, &path, ID).unwrap();
        lib.conn
            .execute("UPDATE _yapstack_audio_upload_queue SET state='done'", [])
            .unwrap();
        yapstack_sync::audio::recheck_uploaded(&lib.conn).unwrap();

        publish_audio_lane_to(&lib.conn, &LANE);
        let lane = LANE.get();
        assert_eq!(
            (lane.outstanding, lane.backfill_outstanding),
            (1, 1),
            "{lane:?}"
        );
    }

    #[test]
    fn saving_queues_only_this_devices_parts() {
        let mut lib = Library::new();
        let recording = write(&lib.own.join(format!("{ID}.0.wav")));
        let elsewhere = write(&lib.other.join(format!("{ID}.1.wav")));
        let mine = lib.part(ID, &recording);
        lib.part(ID, &elsewhere);
        let parts = own_session_parts(&lib.conn, &lib.dirs(), ID).unwrap();
        assert_eq!(parts, [(mine, recording.clone())]);

        for (id, path) in [
            (ID, &elsewhere),
            ("33333333-3333-4333-8333-333333333333", &recording),
        ] {
            lib.conn
                .execute(
                    "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, output_action, wav_file_path) \
                     VALUES (?1, 's', 'n', 'i', 'o', 'paste', ?2)",
                    [id, path.as_str()],
                )
                .unwrap();
        }
        assert_eq!(own_dictation_recording(&lib.conn, &lib.dirs(), ID), None);
        let dictation = write(&lib.own.join("44444444-4444-4444-8444-444444444444.wav"));
        lib.conn
            .execute(
                "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, output_action, wav_file_path) \
                 VALUES ('44444444-4444-4444-8444-444444444444', 's', 'n', 'i', 'o', 'paste', ?1)",
                [&dictation],
            )
            .unwrap();
        assert_eq!(
            own_dictation_recording(
                &lib.conn,
                &lib.dirs(),
                "44444444-4444-4444-8444-444444444444"
            ),
            Some(dictation)
        );
    }

    #[test]
    fn a_downloaded_part_is_named_by_its_id_only() {
        let db = Path::new("/lib/yapstack.db");
        assert_eq!(
            fetch_cache_path(db, ID, "wav").unwrap(),
            Path::new("/lib/audio-fetch-cache").join(format!("{ID}.wav"))
        );
        for id in ["../../notes", "notes", ""] {
            assert!(fetch_cache_path(db, id, "wav").is_err(), "{id}");
        }
    }
}
