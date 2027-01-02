// SPDX-License-Identifier: AGPL-3.0-only
//! The signed-in session, and the status and sign-in types the app's commands return.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::key_stop::KeyStopKind;
use crate::version::VersionAdvisory;
use crate::B64;

/// The signed-in session held in the OS keychain (macOS Keychain / Windows
/// Credential Manager via `keyring`). Holds the vault key and bearer token —
/// the secrets that must NEVER touch the webview or the plaintext DB. No `Debug`:
/// a `{:?}` of this struct would dump the vault key and tokens into the log file.
#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub server_url: String,
    pub email: String,
    /// base64 of the 32-byte vault key (CRYPTO_SPEC §4.1).
    pub vault_key_b64: String,
    /// `vault_key_epoch` (§7.4 anti-rollback).
    pub epoch: u32,
    /// Workspace/tenant id bound into changeset AAD (§5.2).
    pub tenant_id: Uuid,
    /// Access bearer token (§3.2). Short-lived (15 min); rotated by the refresh flow.
    pub bearer: String,
    /// Long-lived (30 d) refresh token (§5/§10). Used to mint a fresh access token when
    /// the drain sees a 401 (Bug A). `Option` with a serde default so an EXISTING
    /// persisted session written before this field existed still deserializes: a missing
    /// refresh token degrades to "needs re-login" (the drain surfaces auth-expired), it
    /// is NEVER a deserialization failure that would sign the owner out. NEVER logged.
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// This device's fingerprint, base32 4×4 (§7.5.5).
    pub device_fingerprint: Option<String>,
    /// True once `crr_migrate` has run and the drain is live.
    pub sync_enabled: bool,
    /// This install's fresh `client_id` (§7.1 UUIDv4). Stable across re-logins on the
    /// same device; a brand-new install mints a new one and enrolls as PENDING (§7.5).
    #[serde(default)]
    pub client_id: Uuid,
    /// base64 of this device's 32-byte Ed25519 signing seed (§7.1). The keypair identity
    /// listed in the roster; kept in the keychain, never transmitted.
    #[serde(default)]
    pub device_sk_b64: String,
    /// First-seen `salt_enc` (base64) for the §3.2-C3 known-device salt-mismatch alert.
    #[serde(default)]
    pub salt_enc_b64: Option<String>,
    /// Highest signed-roster `counter` verified for this account (§7.4 client anti-rollback).
    #[serde(default)]
    pub roster_counter: i64,
    /// Fingerprint of the last verified signed roster (§7.5.5) for the out-of-band epoch check.
    #[serde(default)]
    pub roster_fingerprint: Option<String>,
    /// base64 of the account's earlier vault keys ([`crate::key_follow`]). Absent until the
    /// first key change. Earlier versions of the app ignore it, and drop it when they save.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyring_b64: Option<String>,
}

impl Session {
    /// Whether the account's key was ever changed, as far as this device knows.
    pub fn holds_newer_keys(&self) -> bool {
        self.epoch > 0 || self.keyring_b64.is_some()
    }

    pub fn vault_key(&self) -> Result<[u8; 32], String> {
        let bytes = B64
            .decode(self.vault_key_b64.as_bytes())
            .map_err(|_| "corrupt vault key in keychain".to_string())?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| "vault key wrong length".to_string())?;
        Ok(arr)
    }
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRosterEntryDto {
    pub fingerprint: String,
    pub is_self: bool,
    pub pending: bool,
    pub label: Option<String>,
    /// "macos" | "windows" | "linux" as the device reported at enrollment; None when
    /// unknown (a device enrolled before platforms were recorded).
    pub platform: Option<String>,
    /// RFC 3339 time of a pull the relay recorded for this device; None when it has none.
    /// The relay re-stamps at most hourly (SYNC_SPEC §9.3) and also stamps a pull it then
    /// refuses, so this is contact to within an hour, not proof the device synced.
    pub last_seen: Option<String>,
    /// A waiting device's request, for Decline to name (CRYPTO_SPEC §15.10).
    pub request_id: Option<String>,
    /// Decline is offered: the device waits, the relay has the route, and the device list this
    /// install saved doesn't already list it.
    pub can_decline: bool,
    /// The number shown when this install paired the device (CRYPTO_SPEC §15.4 step 11).
    /// None for a device it didn't pair.
    pub paired_number: Option<String>,
}

/// Args for `sync_signup` (mirrors `SignupRequest` in `lib/sync.ts`).
#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SignupArgs {
    pub server_url: String,
    pub email: String,
    pub password: String,
}

/// One-time `sync_signup` result (mirrors `SignupResult` in `lib/sync.ts`).
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SignupResultDto {
    pub recovery_code: String,
    pub device_fingerprint: String,
}

/// `sync_login_begin` result (mirrors `LoginBeginResult` in `lib/sync.ts`).
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LoginBeginResultDto {
    pub salt_mismatch: bool,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatusDto {
    pub phase: String,
    pub server_url: String,
    pub email: Option<String>,
    pub device_fingerprint: Option<String>,
    pub roster: Vec<DeviceRosterEntryDto>,
    pub vault_key_epoch: Option<u32>,
    pub roster_fingerprint: Option<String>,
    pub sync_enabled: bool,
    pub last_error: Option<String>,
    /// T024 push progress. Unacked outbox entries still to push (0 == up to date).
    pub pending_entries: u64,
    /// Total ciphertext bytes of those unacked entries (base64 upload is ~4/3 of this).
    pub pending_bytes: u64,
    /// Entries acked since the current drain thread started (cumulative this session).
    pub acked_this_session: u64,
    /// RFC3339 of the last time the outbox fully drained with the relay reachable;
    /// null before the first successful drain. The panel renders it relative to now.
    pub last_success: Option<String>,
    /// R12: changesets this device is still behind the last-known relay tip on the PULL side
    /// (0 when caught up or the tip is unknown). Drives the "catching up (N to go)" copy. A
    /// device is honestly "up to date" only when this is 0 AND the outbox is empty.
    pub pull_behind: u64,
    /// Item 1: DURABLE count of crypto-quarantined changesets (peer writes pulled but not
    /// decryptable). Non-zero => the sync panel shows a persistent, non-dismissable warning
    /// row ("N unreadable changeset(s)") with a Retry affordance. Shown INDEPENDENTLY of the
    /// up-to-date state: a caught-up device can still carry unreadable changesets. A potential
    /// tamper/corruption signal — never auto-dismissed.
    pub crypto_quarantined: u64,
    /// Names of what stays on this device because it is over the 5 MB a relay accepts.
    pub too_big_to_sync: Vec<String>,
    /// S2 — audio upload lane (DISTINCT from changeset sync). Blobs (recordings) still to
    /// seal+upload to the relay across both priorities (0 == every local recording is backed
    /// up). Surfaced under the "audio-upload" label in the panel; never merged with the
    /// changeset backlog.
    pub audio_upload_outstanding: u64,
    /// Of `audio_upload_outstanding`, the low-priority backfill of the existing library (D9).
    pub audio_backfill_outstanding: u64,
    /// Audio blobs the uploader marked `failed` (needs attention; app-start + manual retry).
    pub audio_upload_failed: u64,
    /// Recordings made on this device whose audio is neither here nor on the relay.
    pub audio_missing: u64,
    /// Cumulative recordings the relay confirms it holds for this device.
    pub audio_uploaded_total: u64,
    /// Whether the one-time idempotent backfill walk has completed on this device (D9).
    pub audio_backfill_complete: bool,
    /// SYNC_SPEC §15.D: this device was REMOVED from the account by another device. Its
    /// tokens are dying (refresh family revoked, writes refused); the page tells the user
    /// to sign out and, if they want it back, sign in again to be re-approved.
    pub removed: bool,
    /// CRYPTO_SPEC §15.10: this device waited, and another device declined its request.
    pub declined: bool,
    /// CRYPTO_SPEC §15.9: devices that appeared on a verified device list, until dismissed.
    pub added_devices: Vec<AddedDevice>,
    /// Sync stopped because this device can't go on with the account's key.
    pub key_stop: Option<KeyStopDto>,
    /// Signing out may delete keys of the account that are nowhere else.
    pub signing_out_may_delete_keys: bool,
    /// ADR 0006 §5: a sync capability notice for lane status, or `None`.
    pub capability_notice: Option<SyncCapabilityNoticeDto>,
    /// ADR 0006 §5.9: this app is older than the relay's `min_client_version`, refreshed
    /// at drain start, on reconnect and every 15 min (last-seen kept while unreachable).
    pub version_advisory: Option<VersionAdvisory>,
    /// ADR 0006 §1: synced tables whose `CreateSyncTable` migration didn't finish on this
    /// device at launch (and that the drain's boot heal hasn't converted since). Their
    /// peers' rows wait in the quarantine; lane status asks for a restart. Usually empty.
    pub sync_table_setup_failures: Vec<String>,
    /// ADR 0006 §5.6: the workspace levels the relay last returned (persisted per
    /// workspace, so known before the relay answers), or `None` while no drain runs or no
    /// level is known yet. UX only: it enables features, never authorizes a push.
    pub relay_capability: Option<RelayCapabilityDto>,
}

/// Why sync stopped, in words, and what kind of stop it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyStopDto {
    pub kind: KeyStopKind,
    pub message: String,
}

impl From<KeyStopKind> for KeyStopDto {
    fn from(kind: KeyStopKind) -> Self {
        Self {
            kind,
            message: kind.sentence().to_string(),
        }
    }
}

/// The workspace's sync capability levels as lane status shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RelayCapabilityDto {
    /// The floor: the relay refuses a push of rows above this level.
    pub required: i32,
    /// The highest level a device asked the floor to rise to.
    pub requested: i32,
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
    pub label: Option<String>,
    pub platform: Option<String>,
    /// RFC 3339 time of the device's last recorded pull.
    pub last_seen: String,
    /// The roster fingerprint, so the panel can offer the existing Remove; `None` when the
    /// device isn't in the current roster.
    pub fingerprint: Option<String>,
}

/// A device that appeared on a verified list since the one before it, until the person
/// dismisses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AddedDevice {
    pub name: String,
    pub fingerprint: String,
}

pub fn same_account(a: &Session, b: &Session) -> bool {
    a.tenant_id == b.tenant_id && a.client_id == b.client_id
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
