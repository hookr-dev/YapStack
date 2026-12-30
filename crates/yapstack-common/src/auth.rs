// SPDX-License-Identifier: AGPL-3.0-only
//! Auth-ceremony wire DTOs shared by the desktop client and the blind relay
//! (SYNC_SPEC §3 — DTOs shared by client and relay; CRYPTO_SPEC §3/§4/§6/§7).
//!
//! ONE definition, both stacks: the relay (`yapstack-server`) and the desktop
//! sync client compile against these exact shapes so the JSON contract can never
//! skew between producer and consumer. Every type derives BOTH `Serialize` and
//! `Deserialize` because each side needs the opposite direction of the same
//! struct (the client serializes requests / deserializes responses; the server
//! does the reverse).
//!
//! These carry only what the spec permits the relay to see: the `auth_key`
//! (a second-hash verifier input the server hashes-then-discards, §3.1), KDF
//! salts, and OPAQUE wrapped-key / signed-roster blobs. They NEVER carry the
//! password or the `master_key`/`vault_key` in the clear (§3.2). `wrapped_*`
//! and `device_list` fields are base64 / opaque JSON the relay stores verbatim
//! and cannot decrypt or forge.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

// --------------------------------------------------------------------- signup

/// `POST /auth/signup` body (§3.2). The client derives `auth_key` client-side and
/// hands it over ONCE; the server second-hashes it into a `verifier` and discards
/// it. `wrapped_vault_key_*` are committing envelopes (§4.2/§6.2) inert without the
/// password / recovery code. `device_list` is the first-device self-enrolled signed
/// roster (§3.2 C2: counter 0, epoch 0).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignupRequest {
    pub email: String,
    /// base64 of the 32-byte `auth_key` (§2.3). Discarded after computing `verifier`.
    pub auth_key: String,
    /// base64 of the recovery auth key: a SECOND, independent second-hash input derived
    /// client-side from the 160-bit recovery code (§6). The server second-hashes it into
    /// a `recovery_verifier` (exactly like the password `verifier`, §3.1) and discards
    /// it — the recovery code itself never leaves the device, and no password-equivalent
    /// is ever stored. This is what `POST /auth/recover` authenticates against before it
    /// serves `wrapped_vault_key_recovery`.
    pub recovery_auth_key: String,
    pub salt_enc: String,
    pub wrapped_vault_key_password: String,
    pub wrapped_vault_key_recovery: String,
    /// First-device self-enrolled signed roster (§3.2 C2): counter 0, epoch 0.
    pub device_list: RosterEnvelope,
}

/// A signed device-roster envelope (§7.3). The server stores `device_list` (opaque
/// JSON) and `signature` verbatim and never authors or forges it (it holds no vault
/// key). `counter`/`vault_key_epoch` are the anti-rollback watermarks (§7.4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RosterEnvelope {
    /// Opaque signed roster body (§7.3). Stored verbatim; the server never authors it.
    pub device_list: Value,
    pub signature: String, // base64 Ed25519 signature
    pub counter: i64,
    pub vault_key_epoch: i64,
    /// The enrolling device (§7.1 fresh UUIDv4) and its Ed25519 public key.
    pub client_id: Uuid,
    pub ed25519_pub: String, // base64
    #[serde(default)]
    pub label: String,
    /// Operating system of the enrolling device (`std::env::consts::OS`: "macos",
    /// "windows", "linux"); advisory index metadata for the devices UI, like `label`.
    #[serde(default)]
    pub platform: String,
}

/// Access+refresh token pair returned by signup / refresh. `tenant_id` is bound into
/// the JWTs at issuance and is never request-supplied.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub tenant_id: Uuid,
}

// ----------------------------------------------------------------- login begin

/// `POST /auth/login/begin` — round 1 of §3.2.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginBeginRequest {
    pub email: String,
}

/// Round-1 response: the account's `salt_enc`, OR a deterministic DECOY salt for an
/// unknown email (no account-existence oracle, §3.2). The client caches its own
/// `salt_enc` and MUST alert on mismatch for a known device (§3.2 C3).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginBeginResponse {
    /// base64 of the served `salt_enc`.
    pub salt_enc: String,
    /// base64 of a fresh 32-byte login nonce (A10 proof of possession), valid 5 minutes,
    /// single-use, bound to this email. Absent on relays that predate A10.
    #[serde(default)]
    pub nonce: Option<String>,
}

// ---------------------------------------------------------------- login finish

/// `POST /auth/login/finish` — round 2 of §3.2. `auth_key` is derived client-side
/// from the password + the round-1 `salt_enc`; the password itself never leaves the
/// device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginFinishRequest {
    pub email: String,
    pub auth_key: String,
    #[serde(default)]
    pub client_id: Option<Uuid>,
    /// A NEW (unknown) device bootstrapping via password login (§7.5 step 1) presents
    /// its fresh Ed25519 public key so the relay can enroll it as a PENDING device row
    /// (authenticated, but NOT yet a signed-roster sync peer — no auto-promotion). Absent
    /// for an already-known device; when absent the login never mutates the roster.
    #[serde(default)]
    pub ed25519_pub: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    /// Operating system of the enrolling device (see `RosterEnvelope::platform`).
    #[serde(default)]
    pub platform: Option<String>,
    /// A10 proof of possession: the `login/begin` nonce (base64) and the device's Ed25519
    /// signature (base64, 64 bytes) over `login_pop_message(nonce, client_id, ed25519_pub,
    /// email_lower)`. REQUIRED for the token to be bound to `client_id`; a request that
    /// names a device without a valid proof is treated as device-less (older client): the
    /// token carries no `client_id`, nothing is enrolled, and the write gate refuses it.
    #[serde(default)]
    pub nonce: Option<String>,
    #[serde(default)]
    pub proof: Option<String>,
}

/// Round-2 success response: the token pair plus the bootstrap material — `salt_enc`,
/// the password-wrapped vault key (unwrapped locally with `master_key`), and the
/// signed roster JSON (§7.5).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginFinishResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub tenant_id: Uuid,
    pub salt_enc: String,
    pub wrapped_vault_key_password: String,
    pub device_list: Option<Value>,
    /// base64 Ed25519 signature over the served roster (§7.5 step 2). A bootstrapping
    /// device verifies `device_list` against this using the vault-derived roster key it
    /// unwraps locally; the relay never authors or verifies it (it holds no vault key).
    pub signature: Option<String>,
    /// base64 of the account's earlier vault keys, sealed under the current one (CRYPTO_SPEC
    /// §16.3). Absent at epoch 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapped_keyring: Option<String>,
}

// --------------------------------------------------------------------- refresh

/// `POST /auth/refresh` body — rotation + reuse detection (SYNC_SPEC §5.8, §9.1).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

// --------------------------------------------------------------------- recover

/// `POST /auth/recover` body (§6.2). Authenticate with the recovery code so the relay
/// will serve `wrapped_vault_key_recovery`. `recovery_auth_key` is derived client-side
/// from the recovery code and second-hashed server-side against the stored
/// `recovery_verifier` (constant-time), EXACTLY like the password verifier (§3.1) — no
/// account-existence or recovery oracle. The raw recovery code never leaves the device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoverRequest {
    pub email: String,
    pub recovery_auth_key: String,
    /// The recovering device's identity (CRYPTO_SPEC §7.5 amendment A7), the same
    /// enrolment fields `login/finish` carries. When present the relay enrols an unknown
    /// device as `pending` with a one-shot **recovery grant** that lets it upload the next
    /// roster itself (a user whose only device is lost has nobody left to approve it), and
    /// binds `client_id` into the issued tokens. Absent (older clients): tokens carry no
    /// device and nothing is enrolled.
    #[serde(default)]
    pub client_id: Option<Uuid>,
    #[serde(default)]
    pub ed25519_pub: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    /// A10 proof of possession (see `LoginFinishRequest`): the nonce comes from a
    /// preceding `login/begin` for the same email.
    #[serde(default)]
    pub nonce: Option<String>,
    #[serde(default)]
    pub proof: Option<String>,
}

/// `POST /auth/recover` success (§6.2). Carries the RECOVERY-wrapped vault key — the
/// blob the relay stores at signup but NEVER serves on the login path — so the client
/// can unwrap the vault key with the recovery code and then re-wrap under a new
/// password. `device_list`/`signature` let the recovering device verify the roster
/// (§7.5). Tokens log the recovering device in (client_id bound at issuance).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoverResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub tenant_id: Uuid,
    pub salt_enc: String,
    pub wrapped_vault_key_recovery: String,
    pub device_list: Option<Value>,
    pub signature: Option<String>,
    /// base64 of the account's earlier vault keys, sealed under the current one (CRYPTO_SPEC
    /// §16.3). Absent at epoch 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapped_keyring: Option<String>,
}

// ------------------------------------------------------------- change password

/// `PUT /auth/password` (CRYPTO_SPEC §4.3 as amended by A9). The client re-derives
/// `auth_key'`/`master_key'` from the NEW password under the account's EXISTING
/// `salt_enc` (A9: the salt is retained so every known device's C3 baseline stays valid),
/// re-wraps the vault key under `master_key'`, and uploads the new second-hash input plus
/// the new wrap. No content is re-encrypted. The relay revokes every OTHER device's refresh
/// families, so they sign in again with the new password (SYNC_SPEC §5.6).
///
/// Authorization: the caller must be an ACTIVE device, and must EITHER present the
/// `current_auth_key` (re-authentication — a stolen 15-minute access token alone cannot
/// change the password) OR have signed in with the recovery code within the last 15
/// minutes (the forgotten-password case, where no current key exists to present).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    /// base64 of the CURRENT `auth_key`; required unless the caller recovered recently.
    #[serde(default)]
    pub current_auth_key: Option<String>,
    /// base64 of the NEW `auth_key` (§2.3). Second-hashed and discarded like at signup.
    pub auth_key: String,
    /// The vault key re-wrapped under the NEW `master_key` (committing envelope, §4.2).
    pub wrapped_vault_key_password: String,
    /// The epoch of the vault key in the wrap (CRYPTO_SPEC §16.6). Absent means 0.
    #[serde(default)]
    pub vault_key_epoch: u32,
}

// ------------------------------------------------------------- recovery code

/// `POST /auth/password/check` (CRYPTO_SPEC §16.6): the account password typed on a device that
/// is already signed in. Has no `Debug`: `auth_key` is secret.
#[derive(Clone, Serialize, Deserialize)]
pub struct PasswordCheckRequest {
    /// base64 of the `auth_key` of the password the person typed.
    pub auth_key: String,
}

/// The answer to a correct `auth_key`. The caller checks that the wrap opens to the vault key
/// it already holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasswordCheckResponse {
    pub wrapped_vault_key_password: String,
}

/// `GET /auth/recovery-code`, and the answer to `PUT /auth/recovery-code`: which recovery code
/// counts now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryCodeInfo {
    /// 0 for the code from sign-up, one more for each replacement.
    pub version: u64,
    /// base64 of SHA-256 over the stored wrap, which the proof of §16.7 signs too. It names the
    /// code, where a version doesn't: two devices, or a restored relay, can reach the same one.
    /// It can't be used to test a guess at the code, because the wrap has a random nonce.
    pub wrap_hash: String,
    /// False only while a code made by a vault-key rotation hasn't been confirmed.
    pub saved: bool,
    /// RFC 3339. `None` for the code from sign-up.
    pub changed_at: Option<String>,
    /// The device that made the current code. `None` for the code from sign-up.
    pub changed_by: Option<Uuid>,
}

/// `PUT /auth/recovery-code` (CRYPTO_SPEC §16.7). The code itself never leaves the device. Has
/// no `Debug`: `recovery_auth_key` is secret.
#[derive(Clone, Serialize, Deserialize)]
pub struct ReplaceRecoveryCodeRequest {
    /// The current version + 1.
    pub version: u64,
    pub vault_key_epoch: u32,
    /// base64 of the vault key wrapped under the new code (committing envelope, §4.2).
    pub wrapped_vault_key_recovery: String,
    /// base64 of the new code's 32-byte `recovery_auth_key` (§6.2). Second-hashed and discarded.
    pub recovery_auth_key: String,
    /// base64 of the device key's signature over `yapstack.recovery.replace.v1`.
    pub proof: String,
}

/// `POST /auth/recovery-code/saved`: the user confirmed having saved the code of this version. The
/// answer is a [`RecoveryCodeInfo`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RecoveryCodeSavedRequest {
    pub version: u64,
}

// ------------------------------------------------------------- vault-key rotation

/// `GET /account/keys?after=<epoch>` (CRYPTO_SPEC §16.6): what a device needs to get from the
/// vault key it holds to the current one. Has no `Debug`: it holds envelopes.
#[derive(Clone, Serialize, Deserialize)]
pub struct AccountKeysResponse {
    pub vault_key_epoch: u32,
    pub device_list: Value,
    /// base64 Ed25519 signature over the list.
    pub signature: String,
    /// base64. Absent at epoch 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapped_keyring: Option<String>,
    /// The caller's own, with `to_epoch` after the one it asked for, ascending.
    pub envelopes: Vec<VaultKeyEnvelope>,
}

/// One step in [`AccountKeysResponse`]: the key of `to_epoch`, for a device that has the one of
/// `from_epoch`.
#[derive(Clone, Serialize, Deserialize)]
pub struct VaultKeyEnvelope {
    pub from_epoch: u32,
    pub to_epoch: u32,
    /// base64 of 80 bytes.
    pub envelope: String,
}

/// `POST /account/rotate` (CRYPTO_SPEC §16.6). Binary fields are base64. Has no `Debug`: the two
/// auth keys are secret.
#[derive(Clone, Serialize, Deserialize)]
pub struct RotateKeyRequest {
    pub from_epoch: u32,
    /// The same devices as the stored list, with the next counter and the next epoch.
    pub device_list: Value,
    pub signature: String,
    pub current_auth_key: String,
    pub wrapped_vault_key_password: String,
    pub wrapped_vault_key_recovery: String,
    pub recovery_auth_key: String,
    pub wrapped_keyring: String,
    /// One for each device of the list, ascending by client id bytes.
    pub envelopes: Vec<RotationEnvelope>,
    /// The device key's signature over `yapstack.rotate.v1`.
    pub proof: String,
}

/// The new key for one device, in [`RotateKeyRequest`].
#[derive(Clone, Serialize, Deserialize)]
pub struct RotationEnvelope {
    pub client_id: Uuid,
    /// base64 of 80 bytes.
    pub envelope: String,
}

/// The answer to a rotation that was accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RotateKeyResponse {
    pub vault_key_epoch: u32,
    /// Of the new recovery code, for `POST /auth/recovery-code/saved`.
    pub recovery_version: u64,
}

// --------------------------------------------------------------------- devices

/// One device as seen by the relay's advisory device index (§7.5). `status` is a UI
/// hint the relay maintains from client-supplied metadata; the CRYPTOGRAPHIC source of
/// truth for membership is always the signed roster (`device_list`), which clients
/// verify — the relay never reads it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub client_id: Uuid,
    /// base64 of the device's 32-byte Ed25519 public key.
    pub ed25519_pub: String,
    pub label: String,
    /// Operating system the device reported at enrollment ("macos" | "windows" |
    /// "linux" | ""), for the devices UI. Advisory, like `label`.
    #[serde(default)]
    pub platform: String,
    /// `"pending"` (enrolled, awaiting approval), `"active"` (in an accepted roster), or
    /// `"revoked"` (removed from the roster by another device; must re-enrol via login).
    pub status: String,
    pub added_at: String,
    /// The sync capability level the device last reported on a pull (ADR 0006 §5).
    #[serde(default)]
    pub sync_capability: i32,
    /// RFC 3339 time of that report; `None` until its first pull on a capability relay.
    #[serde(default)]
    pub capability_seen_at: Option<String>,
    /// A `revoked` device that was waiting and whose request another device declined
    /// (CRYPTO_SPEC §15.10). Absent on older relays.
    #[serde(default)]
    pub declined: bool,
    /// This request to join; a decline names it. Absent on older relays.
    #[serde(default)]
    pub request_id: Option<Uuid>,
}

/// `GET /devices` — the account's device index (pending + active) for the approving
/// device to review (§7.5 step 3). RLS-scoped to the caller's workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevicesResponse {
    pub devices: Vec<DeviceInfo>,
}

/// `PUT /devices/roster` — upload a re-signed device roster (§7.5 step 3, §7.4). The
/// `device_list`/`signature` are stored VERBATIM and opaquely (the relay holds no vault
/// key and never reads them). `counter` is the plaintext anti-rollback watermark (§7.4):
/// the relay accepts the upload ONLY if `counter` STRICTLY EXCEEDS the stored counter,
/// enforced under a row lock — no roster content is read to do this. `active_devices`
/// is plaintext metadata naming the client_ids the new roster lists as active, used to
/// advance the advisory `devices.status` (pending→active); it is NEVER derived from the
/// opaque roster.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RosterUploadRequest {
    pub device_list: Value,
    pub signature: String,
    pub counter: i64,
    pub vault_key_epoch: i64,
    #[serde(default)]
    pub active_devices: Vec<Uuid>,
    /// Device removal (SYNC_SPEC §15.D): client_ids the re-signed roster DROPPED. The
    /// relay marks them `revoked`, revokes their refresh families, and its write gate
    /// refuses their remaining access tokens. Plaintext metadata like `active_devices`,
    /// never derived from the opaque roster. Refused on the recovery re-bootstrap path
    /// and must never include the caller.
    #[serde(default)]
    pub revoked_devices: Vec<Uuid>,
    /// Re-authentication for removal: base64 of the caller's CURRENT `auth_key`,
    /// REQUIRED whenever `revoked_devices` is non-empty (a stolen 15-minute access token
    /// alone must not be able to evict every other device). Ignored otherwise.
    #[serde(default)]
    pub current_auth_key: Option<String>,
}

/// `PUT /devices/roster` as the relay reads it: [`RosterUploadRequest`], which apps from before
/// pairing send unchanged, and the four fields that add a device by pairing (CRYPTO_SPEC
/// §15.8). All four or none.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingRosterUploadRequest {
    #[serde(flatten)]
    pub roster: RosterUploadRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_device: Option<PairedDeviceInfo>,
    /// The session id, as 32 hexadecimal digits, as in [`PAIR_SESSION_HEADER`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_session: Option<String>,
    /// base64 of the 32-byte handshake hash of the pairing channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_handshake: Option<String>,
    /// base64 of the caller's 64-byte signature over the enrolment, made with its device key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrol_proof: Option<String>,
}

/// The new device, as it introduced itself through the pairing channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedDeviceInfo {
    pub client_id: Uuid,
    /// base64 of the device's 32-byte Ed25519 public key.
    pub ed25519_pub: String,
    /// At most 64 bytes.
    pub label: String,
    /// 1 to 32 printable ASCII characters.
    pub platform: String,
}

/// `POST /pair/password`, with the session id in [`PAIR_SESSION_HEADER`]. Has no `Debug`:
/// `auth_key` is secret.
#[derive(Clone, Serialize, Deserialize)]
pub struct PairPasswordRequest {
    /// base64 of the `auth_key` of the password the person typed.
    pub auth_key: String,
}

/// The answer to a correct `auth_key`. The caller checks that the wrap opens to the vault key
/// it already holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairPasswordResponse {
    pub wrapped_vault_key_password: String,
}

/// `POST /auth/pair/finish`: a paired device signs in once with its device key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairFinishRequest {
    /// From the grant.
    pub email: String,
    /// 32 hexadecimal digits.
    pub session_id: String,
    pub client_id: Uuid,
    /// base64 of the device key's signature over `yapstack.pair.signin.v1`.
    pub proof: String,
}

/// What the device compares with the grant it got through the pairing channel. There is no
/// wrapped vault key: that came through the channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairFinishResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub tenant_id: Uuid,
    pub email: String,
    /// base64.
    pub salt_enc: String,
    pub device_list: Value,
    /// base64.
    pub signature: String,
    /// base64 of the account's earlier vault keys, sealed under the current one (CRYPTO_SPEC
    /// §16.3). Absent at epoch 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapped_keyring: Option<String>,
}

/// `PUT /devices/roster` success: the accepted anti-rollback watermarks, echoed back so
/// the client can confirm the relay advanced to exactly its `counter`/`vault_key_epoch`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RosterUploadResponse {
    pub counter: i64,
    pub vault_key_epoch: i64,
}

/// `POST /devices/decline` — turn down a waiting device's request to join.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeclineDeviceRequest {
    /// The waiting device.
    pub client_id: Uuid,
    /// Its `request_id` in the device list that the person decided on.
    pub request_id: Uuid,
}

/// `GET /devices/roster` — the stored signed roster (§7.5), served verbatim so ANY
/// authenticated device (including a still-pending one bootstrapping) can re-anchor its
/// anti-rollback `counter` before signing a new roster. `device_list`/`signature` are the
/// opaque blobs the relay stored (it holds no vault key and never authored them); the
/// caller verifies them with the vault-derived roster key. `counter`/`vault_key_epoch`
/// are the authoritative anti-rollback watermarks (§7.4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RosterFetchResponse {
    pub device_list: Value,
    pub signature: String,
    pub counter: i64,
    pub vault_key_epoch: i64,
}

/// Carries the pairing session id, as 32 hexadecimal digits, on every `/pair/` request
/// (CRYPTO_SPEC §15.8). A header, so that proxy access logs don't collect it.
pub const PAIR_SESSION_HEADER: &str = "x-yapstack-pair-session";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_finish_client_id_defaults_when_absent() {
        // A first (signup) device may omit client_id; it must deserialize to None,
        // preserving the server's existing #[serde(default)] behavior.
        let req: LoginFinishRequest =
            serde_json::from_str(r#"{"email":"a@b.c","auth_key":"AAAA"}"#).unwrap();
        assert_eq!(req.client_id, None);
    }

    #[test]
    fn token_response_roundtrips_both_directions() {
        // The shared DTO must serialize (server) AND deserialize (client) the same shape.
        let t = TokenResponse {
            access_token: "a".into(),
            refresh_token: "r".into(),
            tenant_id: Uuid::nil(),
        };
        let json = serde_json::to_string(&t).unwrap();
        let back: TokenResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(back.access_token, "a");
        assert_eq!(back.tenant_id, Uuid::nil());
    }
}
