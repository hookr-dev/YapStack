// SPDX-License-Identifier: AGPL-3.0-only
//! Device-authorization endpoints (CRYPTO_SPEC §7.3/§7.4/§7.5).
//!
//! The relay stays BLIND. It stores the signed roster (`device_list`, `signature`)
//! verbatim and opaquely — it holds no vault key and NEVER reads the roster to learn
//! membership or content. It enforces only:
//!   * §7.4 anti-rollback on the plaintext integer `counter` (strictly-increasing,
//!     under a `FOR UPDATE` row lock so concurrent uploads are compare-and-set safe),
//!   * structural signature PRESENCE (a 64-byte Ed25519 signature must accompany the
//!     roster — full cryptographic verification against the vault-derived roster key is
//!     a CLIENT responsibility, §7.5 step 2/step 4; the relay cannot verify it without
//!     the vault key and does not try),
//!   * an upload keeps the stored `vault_key_epoch` (CRYPTO_SPEC §16.6).
//!
//! `devices.status` (pending|active) is a plaintext index the relay maintains from
//! client-supplied metadata (`active_devices`). For MEMBERSHIP it is not the crypto
//! source of truth — clients trust the signed roster, which they verify themselves. It
//! IS, however, the relay's server-side WRITE-AUTHZ gate for `PUT /devices/roster`:
//! only a caller whose own device row is `active` may replace the roster (§7.5). This
//! stops a pending/unapproved caller (or a stolen pending-device token) from
//! overwriting the roster (DoS) or self-promoting via a crafted roster. Honest devices
//! still independently full-verify the signed roster; this gate is defense-in-depth
//! integrity/availability, not a confidentiality control.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Serialize;
use uuid::Uuid;
use yapstack_common::auth::{
    DeclineDeviceRequest, DeviceInfo, PairedDeviceInfo, PairingRosterUploadRequest,
    RosterFetchResponse, RosterUploadRequest, RosterUploadResponse,
};
use yapstack_common::sync::SYNC_CAPABILITY_HEADER;
use yapstack_crypto::pairing::{verify_enrol_proof, EnrolClaim};
use yapstack_crypto::roster::SignedRoster;

use crate::db;
use crate::error::AppError;
use crate::extract::{AuthTenant, ClientIp};
use crate::state::AppState;
use crate::sync::capability::{self, FloorLock};

/// Ed25519 detached signatures are exactly 64 bytes (RFC 8032).
const ED25519_SIG_LEN: usize = 64;

/// The platforms that make an account need sync capability level 2 (CRYPTO_SPEC §16.6).
const PHONES: [&str; 2] = ["ios", "android"];

/// The device says so itself, so this guards against mixing app versions, not against a lie.
pub(crate) fn is_phone(platform: &str) -> bool {
    PHONES.contains(&platform)
}

#[derive(sqlx::FromRow)]
struct DeviceRow {
    client_id: Uuid,
    ed25519_pub: Vec<u8>,
    label: String,
    platform: String,
    status: String,
    added_at: chrono::DateTime<chrono::Utc>,
    sync_capability: i32,
    capability_seen_at: Option<chrono::DateTime<chrono::Utc>>,
    declined: bool,
    request_id: Uuid,
}

#[derive(Serialize)]
pub struct DeviceListResponse {
    devices: Vec<DeviceInfo>,
}

/// `GET /devices` — the account's device index (pending + active) for the approving
/// device to review (§7.5 step 3). RLS-scoped to the caller's workspace via the
/// validated JWT (`tenant_id` never request-supplied).
pub async fn list(
    State(st): State<AppState>,
    auth: AuthTenant,
) -> Result<Json<DeviceListResponse>, AppError> {
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    let rows: Vec<DeviceRow> = sqlx::query_as(
        "SELECT client_id, ed25519_pub, label, platform, status, added_at, \
                sync_capability, capability_seen_at, declined_at IS NOT NULL AS declined, \
                request_id \
         FROM devices WHERE workspace_id = $1 ORDER BY added_at",
    )
    .bind(auth.tenant_id)
    .fetch_all(&mut *tx)
    .await?;
    if rows.is_empty() && !db::workspace_exists(&mut tx, auth.tenant_id).await? {
        return Err(AppError::Unauthorized);
    }
    tx.commit().await?;

    let devices = rows
        .into_iter()
        .map(|r| DeviceInfo {
            client_id: r.client_id,
            ed25519_pub: B64.encode(&r.ed25519_pub),
            label: r.label,
            platform: r.platform,
            status: r.status,
            added_at: r.added_at.to_rfc3339(),
            sync_capability: r.sync_capability,
            capability_seen_at: r.capability_seen_at.map(|t| t.to_rfc3339()),
            // A `revoked` device that was waiting, and its request was declined (CRYPTO_SPEC
            // §15.10). Not a status of its own: older apps treat a status they don't know as
            // approved.
            declined: r.declined,
            // The device's latest request to join, which a decline has to name.
            request_id: Some(r.request_id),
        })
        .collect();
    Ok(Json(DeviceListResponse { devices }))
}

/// `GET /devices/roster` — the stored signed roster + its authoritative anti-rollback
/// watermarks (§7.4/§7.5). Served verbatim and opaquely (the relay holds no vault key and
/// never reads the roster). Readable by ANY authenticated device in the tenant — including
/// a still-PENDING device bootstrapping — so a client can re-anchor its `counter` from the
/// authoritative value before signing a new roster, instead of relying on a stale cached
/// counter (the approval 409-lock fix). Authz is the validated JWT's `tenant_id` (RLS
/// scope, never request-supplied); no active-device gate, as a pending device also needs
/// this to bootstrap. This is a pure READ — it advances nothing.
///
/// Refused to an app below a floor of 2 or more, which would call the list forged
/// (CRYPTO_SPEC §16.6).
pub async fn get_roster(
    State(st): State<AppState>,
    auth: AuthTenant,
    headers: HeaderMap,
) -> Result<Json<RosterFetchResponse>, AppError> {
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    let row: Option<(serde_json::Value, Vec<u8>, i64, i64)> = sqlx::query_as(
        "SELECT device_list, signature, counter, vault_key_epoch FROM device_roster \
         WHERE workspace_id = $1",
    )
    .bind(auth.tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    // A roster row always exists for an account the relay has (created at signup); its
    // absence is a corrupt account, not a client-supplied condition. Without the account
    // (the relay's database was emptied), the token's sign-in is refused.
    let Some((device_list, signature, counter, vault_key_epoch)) = row else {
        return Err(if db::workspace_exists(&mut tx, auth.tenant_id).await? {
            AppError::NotFound
        } else {
            AppError::Unauthorized
        });
    };
    // After the list: a rotation in between is then refused here, not served as a forged list.
    capability::require_level(&mut tx, auth.tenant_id, &headers).await?;
    tx.commit().await?;
    Ok(Json(RosterFetchResponse {
        device_list,
        signature: B64.encode(signature),
        counter,
        vault_key_epoch,
    }))
}

/// The relay's active-device gate (§7.5 defense-in-depth): the caller — identified
/// ONLY by the `client_id` bound into its access token — must have an `active` row in the
/// tenant's device index. A PENDING (awaiting approval) device, an unknown device, or a
/// token without a device identity (a login that carried no valid proof, A10) is refused.
/// Applied to every route that writes on behalf of a device: `POST /sync/push`,
/// `POST /audio/presign`, `POST /snapshot/presign` and `PUT /auth/password` (SYNC_SPEC
/// §15.B, §5.6). `PUT /devices/roster` carries its own gate in `put_roster` (an active
/// caller, or a pending caller holding a fresh recovery grant — CRYPTO_SPEC A7). Routes that
/// reveal notes, recordings or how many there are use [`require_active_caller_locked`].
/// `GET /devices` and `GET /devices/roster` stay open: a waiting device needs them to see
/// that it was approved. The lookup runs inside the caller's tenant transaction so it is
/// RLS-scoped.
///
/// # Errors
/// [`AppError::Forbidden`] when the caller is not an active device;
/// [`AppError::Unauthorized`] when the token names an account the relay doesn't have; a DB
/// error otherwise.
pub async fn require_active_caller(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    client_id: Option<Uuid>,
) -> Result<(), AppError> {
    let Some(caller) = client_id else {
        return Err(refusal(tx, tenant_id).await);
    };
    let status: Option<(String,)> =
        sqlx::query_as("SELECT status FROM devices WHERE workspace_id = $1 AND client_id = $2")
            .bind(tenant_id)
            .bind(caller)
            .fetch_optional(&mut **tx)
            .await?;
    if matches!(status.as_ref(), Some((s,)) if s == "active") {
        Ok(())
    } else {
        Err(refusal(tx, tenant_id).await)
    }
}

/// [`require_active_caller`], but the caller's row stays locked until commit, so
/// a concurrent revocation either commits first (and is seen, refusing the caller) or waits
/// for this transaction. Used by the floor raise, which must not succeed for a caller that
/// is revoked while it waits on the floor row, and by every content read: once a removal has
/// been confirmed, no read for that device is still running in the database.
///
/// `FOR NO KEY UPDATE`, not `FOR SHARE`: new share locks overtake a waiting removal, so a
/// device that keeps reading could hold off its own removal. This way they queue behind it.
/// The price is that one device's reads run one after another in the database.
///
/// # Errors
/// [`AppError::Forbidden`] when the caller is not an active device;
/// [`AppError::Unauthorized`] when the token names an account the relay doesn't have; a DB
/// error otherwise.
pub async fn require_active_caller_locked(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    client_id: Option<Uuid>,
) -> Result<(), AppError> {
    let Some(caller) = client_id else {
        return Err(refusal(tx, tenant_id).await);
    };
    let status: Option<(String,)> = sqlx::query_as(
        "SELECT status FROM devices WHERE workspace_id = $1 AND client_id = $2 \
         FOR NO KEY UPDATE",
    )
    .bind(tenant_id)
    .bind(caller)
    .fetch_optional(&mut **tx)
    .await?;
    if matches!(status.as_ref(), Some((s,)) if s == "active") {
        Ok(())
    } else {
        Err(refusal(tx, tenant_id).await)
    }
}

/// Why a caller that isn't an active device is refused: [`AppError::Forbidden`] in an account
/// the relay has, and [`AppError::Unauthorized`] when the token names an account it doesn't
/// (its database was emptied after the token was issued), so the app treats it as the ended
/// sign-in it is.
async fn refusal(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, tenant_id: Uuid) -> AppError {
    match db::workspace_exists(tx, tenant_id).await {
        Ok(true) => AppError::Forbidden,
        Ok(false) => AppError::Unauthorized,
        Err(e) => e.into(),
    }
}

/// A device that the caller adds by pairing (CRYPTO_SPEC §15.8). Built from the request before
/// anything is locked, with the detached fields checked against the list itself.
struct Enrolment {
    client_id: Uuid,
    public_key: [u8; 32],
    label: String,
    platform: String,
    session_id: [u8; 16],
    handshake_hash: [u8; 32],
    roster_digest: [u8; 32],
    roster_signature: [u8; 64],
    proof: [u8; 64],
}

type PairingFields = (
    Option<PairedDeviceInfo>,
    Option<String>,
    Option<String>,
    Option<String>,
);

impl Enrolment {
    fn from_request(
        req: &RosterUploadRequest,
        signature: &[u8],
        caller: Option<Uuid>,
        fields: PairingFields,
    ) -> Result<Option<Self>, AppError> {
        let (device, session, handshake, proof) = match fields {
            (None, None, None, None) => return Ok(None),
            (Some(d), Some(s), Some(h), Some(p)) => (d, s, h, p),
            _ => {
                return Err(AppError::BadRequest(
                    "paired_device, pair_session, pair_handshake and enrol_proof go together"
                        .into(),
                ))
            }
        };
        let bad = |field: &str| AppError::BadRequest(format!("{field}: not valid"));
        let decode = |field: &str, s: &str| B64.decode(s).map_err(|_| bad(field));
        if device.label.len() > 64 {
            return Err(bad("label"));
        }
        if !(1..=32).contains(&device.platform.len())
            || !device.platform.bytes().all(|b| (0x20..=0x7e).contains(&b))
        {
            return Err(bad("platform"));
        }
        let mut session_id = [0u8; 16];
        hex::decode_to_slice(&session, &mut session_id).map_err(|_| bad("pair_session"))?;
        let public_key: [u8; 32] = decode("ed25519_pub", &device.ed25519_pub)?
            .try_into()
            .map_err(|_| bad("ed25519_pub"))?;

        // The relay trusts no detached field: the counter, the epoch and the members come from
        // the list that T signed, and the digest in T's proof is of that list's bytes.
        let list: SignedRoster =
            serde_json::from_value(req.device_list.clone()).map_err(|_| bad("device_list"))?;
        let roster_digest =
            yapstack_crypto::roster::digest(&list).map_err(|_| bad("device_list"))?;
        let members: Vec<Uuid> = list.devices.iter().map(|d| d.client_id).collect();
        let mut named = req.active_devices.clone();
        let mut listed = members.clone();
        named.sort_unstable();
        listed.sort_unstable();
        let unique = listed.windows(2).all(|w| w[0] != w[1]);
        if i64::try_from(list.counter).ok() != Some(req.counter)
            || i64::from(list.vault_key_epoch) != req.vault_key_epoch
            || named != listed
            || !unique
        {
            return Err(AppError::BadRequest(
                "counter, vault_key_epoch and active_devices must be the signed list's".into(),
            ));
        }
        // The list names the new device with the key it gave through the channel, and the
        // caller, which signs for it, is on it too.
        let entry = list
            .devices
            .iter()
            .find(|d| d.client_id == device.client_id);
        let listed_key = entry.and_then(|d| B64.decode(&d.ed25519_pub).ok());
        if listed_key.as_deref() != Some(public_key.as_slice()) {
            return Err(bad("paired_device"));
        }
        let caller = caller.ok_or(AppError::Forbidden)?;
        // Not itself: it has a sign-in, and after a password change this would renew it.
        if device.client_id == caller || !members.contains(&caller) {
            return Err(AppError::Forbidden);
        }
        Ok(Some(Self {
            client_id: device.client_id,
            public_key,
            label: device.label,
            platform: device.platform,
            session_id,
            handshake_hash: decode("pair_handshake", &handshake)?
                .try_into()
                .map_err(|_| bad("pair_handshake"))?,
            roster_digest,
            roster_signature: signature.try_into().map_err(|_| bad("signature"))?,
            proof: decode("enrol_proof", &proof)?
                .try_into()
                .map_err(|_| bad("enrol_proof"))?,
        }))
    }

    /// Check the caller's right to add this device, and give the device a row that the upload
    /// then approves. Runs after the user and roster locks; takes the device rows, then the
    /// permission, then reads the caller's sign-in.
    async fn admit(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        auth: &AuthTenant,
        caller: Uuid,
        active_devices: &[Uuid],
    ) -> Result<(), AppError> {
        // With the key the relay knows for the caller, so that a stolen access token isn't
        // enough to add a device that stays.
        let (caller_key,): (Vec<u8>,) = sqlx::query_as(
            "SELECT ed25519_pub FROM devices WHERE workspace_id = $1 AND client_id = $2",
        )
        .bind(auth.tenant_id)
        .bind(caller)
        .fetch_one(&mut **tx)
        .await?;
        let caller_key: [u8; 32] = caller_key.try_into().map_err(|_| AppError::Forbidden)?;
        let claim = EnrolClaim {
            session_id: &self.session_id,
            handshake_hash: &self.handshake_hash,
            tenant_id: auth.tenant_id.as_bytes(),
            approver_client_id: caller.as_bytes(),
            client_id: self.client_id.as_bytes(),
            public_key: &self.public_key,
            roster_digest: &self.roster_digest,
            roster_signature: &self.roster_signature,
        };
        verify_enrol_proof(&caller_key, &claim, &self.proof).map_err(|_| AppError::Forbidden)?;

        // The new device is the only one this upload may make active.
        let others: Vec<Uuid> = active_devices
            .iter()
            .copied()
            .filter(|id| *id != self.client_id)
            .collect();
        let (already_active,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM devices \
             WHERE workspace_id = $1 AND client_id = ANY($2) AND status = 'active'",
        )
        .bind(auth.tenant_id)
        .bind(&others)
        .fetch_one(&mut **tx)
        .await?;
        if already_active != others.len() as i64 {
            return Err(AppError::Forbidden);
        }

        // `pending` until the upload approves it, like any other new device.
        let added = sqlx::query(
            "INSERT INTO devices \
             (client_id, workspace_id, user_id, ed25519_pub, label, platform, status) \
             VALUES ($1, $2, $3, $4, $5, $6, 'pending') ON CONFLICT (client_id) DO NOTHING",
        )
        .bind(self.client_id)
        .bind(auth.tenant_id)
        .bind(auth.user_id)
        .bind(self.public_key.as_slice())
        .bind(&self.label)
        .bind(&self.platform)
        .execute(&mut **tx)
        .await?;
        let mut removed_at = None;
        if added.rows_affected() != 1 {
            // Known already: waiting, removed, declined, or a device whose earlier pairing
            // stopped half-way. A row of another account is hidden, so it reads as none.
            let known: Option<(Vec<u8>, Option<chrono::DateTime<chrono::Utc>>)> = sqlx::query_as(
                "SELECT ed25519_pub, removed_at FROM devices \
                 WHERE workspace_id = $1 AND client_id = $2 FOR UPDATE",
            )
            .bind(auth.tenant_id)
            .bind(self.client_id)
            .fetch_optional(&mut **tx)
            .await?;
            match known {
                None => return Err(AppError::DeviceOtherAccount),
                Some((key, _)) if key != self.public_key => {
                    return Err(AppError::DeviceKeyMismatch)
                }
                Some((_, when)) => removed_at = when,
            }
            sqlx::query(
                "UPDATE devices SET label = $3, platform = $4, \
                        status = CASE WHEN status = 'revoked' THEN 'pending' ELSE status END \
                 WHERE workspace_id = $1 AND client_id = $2",
            )
            .bind(auth.tenant_id)
            .bind(self.client_id)
            .bind(&self.label)
            .bind(&self.platform)
            .execute(&mut **tx)
            .await?;
        }

        // Every device of the new list before the permission, as sign-out and opening a session
        // take the caller's device row before they end a permission.
        sqlx::query(
            "SELECT 1 FROM devices WHERE workspace_id = $1 AND client_id = ANY($2) \
             ORDER BY client_id FOR NO KEY UPDATE",
        )
        .bind(auth.tenant_id)
        .bind(active_devices)
        .execute(&mut **tx)
        .await?;

        // The caller's open permission, for the sign-in its token names. A sign-in belongs to
        // one device, so that is also the device that opened it. Locked, so that a cancel or a
        // sign-out can't end it between here and the update in `enrolled`.
        let opened_at: Option<(chrono::DateTime<chrono::Utc>,)> = sqlx::query_as(
            "SELECT opened_at FROM pair_permissions \
             WHERE session_id = $1 AND workspace_id = $2 AND state = 'open' \
               AND owner_family = $3 \
               AND opened_at > now() - interval '10 minutes' \
             FOR UPDATE",
        )
        .bind(self.session_id.as_slice())
        .bind(auth.tenant_id)
        .bind(auth.sign_in)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((opened_at,)) = opened_at else {
            return Err(AppError::PairSessionEnded);
        };
        // A removal after the pairing started wins. One started after it may add it again.
        if removed_at.is_some_and(|removed| removed >= opened_at) {
            return Err(AppError::PairDeviceRemoved);
        }
        crate::auth::require_live_sign_in(tx, auth).await
    }

    /// The permission is N's now, for its one sign-in.
    async fn enrolled(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        tenant_id: Uuid,
    ) -> Result<(), AppError> {
        let enrolled = sqlx::query(
            "UPDATE pair_permissions \
             SET state = 'enrolled', paired_client_id = $3, handshake_hash = $4, \
                 enrolled_at = now() \
             WHERE session_id = $1 AND workspace_id = $2",
        )
        .bind(self.session_id.as_slice())
        .bind(tenant_id)
        .bind(self.client_id)
        .bind(self.handshake_hash.as_slice())
        .execute(&mut **tx)
        .await?;
        // `admit` holds the row, so it is still there.
        if enrolled.rows_affected() != 1 {
            return Err(AppError::Internal("pairing permission gone".into()));
        }
        crate::pair::delete_expired(tx, tenant_id).await
    }
}

/// `PUT /devices/roster` — upload a re-signed roster with §7.4 anti-rollback.
///
/// The counter monotonicity is a compare-and-set on the PLAINTEXT integer `counter`
/// carried alongside the opaque roster — no roster content is read. `SELECT ... FOR
/// UPDATE` locks the tenant's roster row before the compare so two concurrent uploads
/// cannot both pass a stale check (the second blocks, re-reads the advanced counter, and
/// is rejected). This is the C2 bootstrap-rollback fix: an attacker replaying an old
/// signed roster to re-admit an evicted device is rejected because its `counter` is not
/// strictly greater than the stored one.
pub async fn put_roster(
    State(st): State<AppState>,
    auth: AuthTenant,
    headers: HeaderMap,
    Json(PairingRosterUploadRequest {
        roster: req,
        paired_device,
        pair_session,
        pair_handshake,
        enrol_proof,
    }): Json<PairingRosterUploadRequest>,
) -> Result<Json<RosterUploadResponse>, AppError> {
    // Signature PRESENCE / well-formedness (a 64-byte Ed25519 signature must accompany
    // the roster). The relay does NOT verify it against the vault-derived roster key —
    // it holds no vault key; clients do that (§7.5 step 2). Reject an absent/malformed
    // signature so the stored blob is never an unsigned roster.
    let signature = B64
        .decode(&req.signature)
        .map_err(|_| AppError::BadRequest("signature: invalid base64".into()))?;
    if signature.len() != ED25519_SIG_LEN {
        return Err(AppError::BadRequest("signature: expected 64 bytes".into()));
    }
    let enrolment = Enrolment::from_request(
        &req,
        &signature,
        auth.client_id,
        (paired_device, pair_session, pair_handshake, enrol_proof),
    )?;

    // AUTHZ (§7.5): only an ALREADY-ACTIVE device may write the roster. The caller is
    // the `client_id` bound into its access token at login (server-validated, never
    // request-supplied). A PENDING (awaiting-approval) or unknown caller — including a
    // holder of a pending device's stolen access token — is rejected, closing the
    // roster-overwrite DoS and the advisory self-promotion path (a pending device can no
    // longer author a roster naming itself active). Signup remains the BOOTSTRAP that
    // writes the FIRST active roster directly (no active device exists yet at signup, so
    // that path never reaches this gate). A caller whose token carries no `client_id`
    // (e.g. the recovery login) also cannot mutate the roster here.
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;

    // Refused like every other write gate: a 403 in an account the relay has, a 401 when the
    // token names one it doesn't (its database was emptied after the token was issued).
    let Some(caller) = auth.client_id else {
        return Err(refusal(&mut tx, auth.tenant_id).await);
    };

    // The user row comes first, as in every route that starts or ends sign-ins: a password
    // change that is running either finished before this, or waits and then ends what this
    // upload enrols (CRYPTO_SPEC §15.8).
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR SHARE")
        .bind(auth.user_id)
        .execute(&mut *tx)
        .await?;

    // Admitting a phone raises the capability floor, whose lock comes before the list's. Only
    // then: it waits for every running pull, which a removal must not.
    let brings_phone = enrolment.as_ref().is_some_and(|e| is_phone(&e.platform))
        || names_new_phone(&mut tx, auth.tenant_id, &req.active_devices).await?;
    let floor = if brings_phone {
        Some(capability::lock_floor(&mut tx, auth.tenant_id, FloorLock::Update).await?)
    } else {
        None
    };

    // Then lock the roster row for this tenant, then compare-and-set (§7.4). The lock is
    // held to commit, so concurrent uploads are serialized and every check below —
    // including the caller's status read — sees a consistent state.
    let current: Option<(i64, i64)> = sqlx::query_as(
        "SELECT counter, vault_key_epoch FROM device_roster \
         WHERE workspace_id = $1 FOR UPDATE",
    )
    .bind(auth.tenant_id)
    .fetch_optional(&mut *tx)
    .await?;

    // AUTHZ: an ACTIVE caller writes freely (subject to anti-rollback below). A caller that
    // is not active is admitted ONLY through the A7 recovery re-bootstrap path: its row
    // carries a FRESH `recovery_grant_at` (stamped solely by a successful recovery-code
    // login carrying its identity, within the last 15 minutes), and its upload must be
    // exactly the next counter at the unchanged epoch, must name itself active, and may
    // not promote anyone else. Anyone else (pending without a grant, an expired grant,
    // unknown, or a token with no device) is refused.
    let caller_row: Option<(String, bool)> = sqlx::query_as(
        "SELECT status, \
                (recovery_grant_at IS NOT NULL \
                 AND recovery_grant_at > now() - interval '15 minutes') AS grant_fresh \
         FROM devices WHERE workspace_id = $1 AND client_id = $2",
    )
    .bind(auth.tenant_id)
    .bind(caller)
    .fetch_optional(&mut *tx)
    .await?;
    let recovery_bootstrap = match caller_row {
        Some((ref s, _)) if s == "active" => false,
        Some((_, true)) => true,
        _ => return Err(refusal(&mut tx, auth.tenant_id).await),
    };
    // Pairing never comes together with a removal. A caller on the recovery path can't pair
    // either: its gate below lets it make no device active but itself.
    if enrolment.is_some() && !req.revoked_devices.is_empty() {
        return Err(AppError::Forbidden);
    }
    // Device removal (§15.D) is an ACTIVE caller's action only, never self-directed, a
    // removed id cannot simultaneously be named active, and it requires RE-AUTHENTICATION
    // with the caller's current `auth_key` (constant-time against the stored verifier),
    // so a stolen 15-minute access token alone cannot evict every other device.
    if !req.revoked_devices.is_empty() {
        if recovery_bootstrap || req.revoked_devices.contains(&caller) {
            return Err(AppError::Forbidden);
        }
        if req.revoked_devices.len() > 32 {
            return Err(AppError::BadRequest(
                "too many devices in one removal".into(),
            ));
        }
        if req
            .revoked_devices
            .iter()
            .any(|id| req.active_devices.contains(id))
        {
            return Err(AppError::BadRequest(
                "a device cannot be both revoked and active".into(),
            ));
        }
        let Some(cur_b64) = req.current_auth_key.as_deref() else {
            return Err(AppError::Unauthorized);
        };
        let cur = zeroize::Zeroizing::new(
            B64.decode(cur_b64)
                .map_err(|_| AppError::BadRequest("current_auth_key: invalid base64".into()))?,
        );
        let row: Option<(Vec<u8>, Vec<u8>)> =
            sqlx::query_as("SELECT verifier, server_salt FROM users WHERE id = $1")
                .bind(auth.user_id)
                .fetch_optional(&mut *tx)
                .await?;
        let Some((verifier, server_salt)) = row else {
            return Err(AppError::Unauthorized);
        };
        let computed = st.server_verifier(cur, server_salt).await?;
        if !crate::auth::ct_eq(&computed, &verifier) {
            return Err(AppError::Unauthorized);
        }
    }

    // A roster row always exists for an authenticated tenant (created at signup). Its
    // absence would be a corrupt account, not a client-supplied condition.
    let Some((stored_counter, stored_epoch)) = current else {
        return Err(AppError::NotFound);
    };

    // A list changes who is on the account, never its vault key (§16.6). Checked before the
    // counter: a device with an older key must learn that, not just that its list is old.
    if req.vault_key_epoch != stored_epoch {
        return Err(AppError::KeyEpochStale(
            u32::try_from(stored_epoch)
                .map_err(|_| AppError::Internal("vault_key_epoch out of range".into()))?,
        ));
    }
    // ANTI-ROLLBACK (§7.4): the counter MUST strictly increase. `<=` is rejected — this
    // is what blocks replay of an old roster to re-admit an evicted device.
    if req.counter <= stored_counter {
        return Err(AppError::Conflict(
            "roster counter is not newer than the stored roster".into(),
        ));
    }
    // A7 strictness for the recovery path: exactly the next counter (no skipping ahead
    // past a concurrent approval — the client re-fetches and retries on 409), and the caller
    // must list itself active (the grant exists only so the device can admit ITSELF).
    if recovery_bootstrap {
        if req.counter != stored_counter + 1 {
            return Err(AppError::Conflict(
                "recovery re-bootstrap must advance the roster counter by exactly one".into(),
            ));
        }
        if !req.active_devices.contains(&caller) {
            return Err(AppError::Forbidden);
        }
        // Every OTHER id named active must already be active in the index: the grant
        // never promotes a third party. The honest client names the signed roster's
        // members plus itself, all already active, so this is never a false negative.
        let others: Vec<Uuid> = req
            .active_devices
            .iter()
            .copied()
            .filter(|id| *id != caller)
            .collect();
        if !others.is_empty() {
            let (already_active,): (i64,) = sqlx::query_as(
                "SELECT count(*) FROM devices \
                 WHERE workspace_id = $1 AND client_id = ANY($2) AND status = 'active'",
            )
            .bind(auth.tenant_id)
            .bind(&others)
            .fetch_one(&mut *tx)
            .await?;
            if already_active != others.len() as i64 {
                return Err(AppError::Forbidden);
            }
        }
    }

    if let Some(enrolment) = &enrolment {
        enrolment
            .admit(&mut tx, &auth, caller, &req.active_devices)
            .await?;
    }

    // A request that another device declined can't be approved (§15.10). A decline takes the
    // roster lock too, so whichever commits first wins, and the roster stays as it was. After
    // `admit`, which has made a declined device that is being paired wait again: pairing may
    // still add it.
    let (declined,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM devices WHERE workspace_id = $1 \
                        AND client_id = ANY($2) AND declined_at IS NOT NULL)",
    )
    .bind(auth.tenant_id)
    .bind(&req.active_devices)
    .fetch_one(&mut *tx)
    .await?;
    if declined {
        return Err(AppError::DeviceDeclined);
    }

    // No phone beside an app that couldn't follow a change of the vault key (§16.6). After
    // `admit`, which gives a paired device its row.
    if names_new_phone(&mut tx, auth.tenant_id, &req.active_devices).await? {
        // The first look came before the list was locked, and missed a phone that joined since.
        let levels = floor
            .ok_or_else(|| AppError::Conflict("the devices changed meanwhile; retry".into()))?;
        let level = capability::header_level(&headers, SYNC_CAPABILITY_HEADER)?;
        capability::raise_for_key_rotation(&mut tx, auth.tenant_id, caller, level, levels).await?;
    }

    // Store the opaque roster + signature + the advanced watermarks verbatim.
    sqlx::query(
        "UPDATE device_roster \
         SET device_list = $2, signature = $3, counter = $4, vault_key_epoch = $5, \
             updated_at = now() \
         WHERE workspace_id = $1",
    )
    .bind(auth.tenant_id)
    .bind(&req.device_list)
    .bind(&signature)
    .bind(req.counter)
    .bind(req.vault_key_epoch)
    .execute(&mut *tx)
    .await?;

    // Advance the ADVISORY device index from the client-supplied active-device metadata
    // (NOT read from the opaque roster). Devices the new roster names as active are
    // promoted pending→active; this is how a pending device becomes a sync peer (§7.5).
    // Promotion also CLEARS any recovery grant on the promoted rows: the grant is
    // one-shot, and an approved device has no further use for it.
    if !req.active_devices.is_empty() {
        sqlx::query(
            "UPDATE devices SET status = 'active', recovery_grant_at = NULL \
             WHERE workspace_id = $1 AND client_id = ANY($2)",
        )
        .bind(auth.tenant_id)
        .bind(&req.active_devices)
        .execute(&mut *tx)
        .await?;
    }
    // Device removal (§15.D): mark the dropped members revoked (clearing any grants) and
    // kill their refresh families. Their access tokens die at expiry; the active-device
    // gate refuses them immediately.
    if let Some(enrolment) = &enrolment {
        enrolment.enrolled(&mut tx, auth.tenant_id).await?;
    }
    if !req.revoked_devices.is_empty() {
        sqlx::query(
            "UPDATE devices SET status = 'revoked', recovery_grant_at = NULL, recovered_at = NULL, \
                    removed_at = now() \
             WHERE workspace_id = $1 AND client_id = ANY($2)",
        )
        .bind(auth.tenant_id)
        .bind(&req.revoked_devices)
        .execute(&mut *tx)
        .await?;
        crate::pair::end_for_devices(&mut tx, auth.tenant_id, &req.revoked_devices).await?;
        sqlx::query(
            "UPDATE refresh_tokens SET revoked = true \
             WHERE workspace_id = $1 AND client_id = ANY($2) AND NOT revoked",
        )
        .bind(auth.tenant_id)
        .bind(&req.revoked_devices)
        .execute(&mut *tx)
        .await?;
    }
    // And the caller's own grant is consumed by ANY roster write it makes, so a stale
    // stamp never outlives a normal approval.
    sqlx::query(
        "UPDATE devices SET recovery_grant_at = NULL \
         WHERE workspace_id = $1 AND client_id = $2 AND recovery_grant_at IS NOT NULL",
    )
    .bind(auth.tenant_id)
    .bind(caller)
    .execute(&mut *tx)
    .await?;

    // Before the commit, not after: the rows above are locked, so a removed device that
    // reconnects now waits and is refused, no later change can reach its open stream, and a
    // caller that hangs up during the commit can't leave that stream open. If the commit
    // fails, the device just reconnects.
    if !req.revoked_devices.is_empty() {
        st.sse.end_streams(auth.tenant_id, &req.revoked_devices);
    }
    tx.commit().await?;
    Ok(Json(RosterUploadResponse {
        counter: req.counter,
        vault_key_epoch: req.vault_key_epoch,
    }))
}

/// Whether a list that names these devices active would admit a phone that isn't active yet.
async fn names_new_phone(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    named: &[Uuid],
) -> Result<bool, AppError> {
    let (found,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM devices WHERE workspace_id = $1 AND client_id = ANY($2) \
                        AND status <> 'active' AND platform = ANY($3))",
    )
    .bind(tenant_id)
    .bind(named)
    .bind(PHONES)
    .fetch_one(&mut **tx)
    .await?;
    Ok(found)
}

/// `POST /devices/decline` — an active device turns down a waiting one (CRYPTO_SPEC §15.10).
/// It needs no password, because it gives nobody access and the other device can ask again.
///
/// The row becomes `revoked` with `declined_at` set, and loses its sign-ins and any leftover
/// of a recovery. The signed roster doesn't change, as a waiting device was never in it. Declining
/// twice succeeds, so a lost reply can be retried. The decline names the request that the
/// person saw: if the device has asked again since, it is refused with `request_changed`,
/// because nobody has decided on the new request yet. An approved device is refused with
/// `already_approved`, and one with a fresh recovery grant (A7) with `recovering`: whoever
/// has the recovery code can approve it anyway, and someone at an unlocked device must not be
/// able to keep them out. Anything else that isn't waiting in this account is a 404.
pub async fn decline(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
    Json(req): Json<DeclineDeviceRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    if !st.ratelimit.check(auth.tenant_id, &ip) {
        return Err(AppError::RateLimited);
    }
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    // The lock an approval takes, and first, as there. Approvals and removals are the only
    // ways in or out of `active`, so the caller's status below can't change any more.
    sqlx::query("SELECT 1 FROM device_roster WHERE workspace_id = $1 FOR UPDATE")
        .bind(auth.tenant_id)
        .execute(&mut *tx)
        .await?;
    require_active_caller(&mut tx, auth.tenant_id, auth.client_id).await?;

    // Locked, so a recovery sign-in running now has either set its grant or comes after.
    let target: Option<(String, bool, Uuid, bool)> = sqlx::query_as(
        "SELECT status, declined_at IS NOT NULL, request_id, \
                (recovery_grant_at IS NOT NULL \
                 AND recovery_grant_at > now() - interval '15 minutes') \
         FROM devices WHERE workspace_id = $1 AND client_id = $2 FOR UPDATE",
    )
    .bind(auth.tenant_id)
    .bind(req.client_id)
    .fetch_optional(&mut *tx)
    .await?;
    match target {
        Some((s, ..)) if s == "active" => return Err(AppError::AlreadyApproved),
        // Removed, and it hasn't asked again.
        Some((s, false, ..)) if s != "pending" => return Err(AppError::NotFound),
        None => return Err(AppError::NotFound),
        Some((_, _, id, _)) if id != req.request_id => return Err(AppError::RequestChanged),
        Some((_, true, ..)) => return Ok(Json(serde_json::json!({ "status": "ok" }))),
        Some((.., true)) => return Err(AppError::Recovering),
        Some(_) => {}
    }
    sqlx::query(
        "UPDATE devices SET status = 'revoked', declined_at = now(), \
                            recovery_grant_at = NULL, recovered_at = NULL \
         WHERE workspace_id = $1 AND client_id = $2",
    )
    .bind(auth.tenant_id)
    .bind(req.client_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE refresh_tokens SET revoked = true \
         WHERE workspace_id = $1 AND client_id = $2 AND NOT revoked",
    )
    .bind(auth.tenant_id)
    .bind(req.client_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({ "status": "ok" })))
}
