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
//!   * `vault_key_epoch` monotonicity (never decreases).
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
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Serialize;
use uuid::Uuid;
use yapstack_common::auth::{
    DeclineDeviceRequest, DeviceInfo, RosterFetchResponse, RosterUploadRequest,
    RosterUploadResponse,
};

use crate::db;
use crate::error::AppError;
use crate::extract::{AuthTenant, ClientIp};
use crate::state::AppState;

/// Ed25519 detached signatures are exactly 64 bytes (RFC 8032).
const ED25519_SIG_LEN: usize = 64;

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

/// One entry of `GET /devices`.
#[derive(Serialize)]
pub struct ListedDevice {
    #[serde(flatten)]
    device: DeviceInfo,
    /// This `revoked` device was waiting, and its request was declined (CRYPTO_SPEC §15.10).
    /// Not a status of its own: older apps treat a status they don't know as approved.
    declined: bool,
    /// The device's latest request to join, which a decline has to name.
    request_id: Uuid,
}

#[derive(Serialize)]
pub struct DeviceListResponse {
    devices: Vec<ListedDevice>,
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
    tx.commit().await?;

    let devices = rows
        .into_iter()
        .map(|r| ListedDevice {
            declined: r.declined,
            request_id: r.request_id,
            device: DeviceInfo {
                client_id: r.client_id,
                ed25519_pub: B64.encode(&r.ed25519_pub),
                label: r.label,
                platform: r.platform,
                status: r.status,
                added_at: r.added_at.to_rfc3339(),
                sync_capability: r.sync_capability,
                capability_seen_at: r.capability_seen_at.map(|t| t.to_rfc3339()),
            },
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
pub async fn get_roster(
    State(st): State<AppState>,
    auth: AuthTenant,
) -> Result<Json<RosterFetchResponse>, AppError> {
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    let row: Option<(serde_json::Value, Vec<u8>, i64, i64)> = sqlx::query_as(
        "SELECT device_list, signature, counter, vault_key_epoch FROM device_roster \
         WHERE workspace_id = $1",
    )
    .bind(auth.tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;

    // A roster row always exists for an authenticated tenant (created at signup); its
    // absence is a corrupt account, not a client-supplied condition.
    let Some((device_list, signature, counter, vault_key_epoch)) = row else {
        return Err(AppError::NotFound);
    };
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
/// [`AppError::Forbidden`] when the caller is not an active device; a DB error otherwise.
pub async fn require_active_caller(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    client_id: Option<Uuid>,
) -> Result<(), AppError> {
    let caller = client_id.ok_or(AppError::Forbidden)?;
    let status: Option<(String,)> =
        sqlx::query_as("SELECT status FROM devices WHERE workspace_id = $1 AND client_id = $2")
            .bind(tenant_id)
            .bind(caller)
            .fetch_optional(&mut **tx)
            .await?;
    if matches!(status.as_ref(), Some((s,)) if s == "active") {
        Ok(())
    } else {
        Err(AppError::Forbidden)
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
/// [`AppError::Forbidden`] when the caller is not an active device; a DB error otherwise.
pub async fn require_active_caller_locked(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    client_id: Option<Uuid>,
) -> Result<(), AppError> {
    let caller = client_id.ok_or(AppError::Forbidden)?;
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
        Err(AppError::Forbidden)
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
    Json(req): Json<RosterUploadRequest>,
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

    let caller = auth.client_id.ok_or(AppError::Forbidden)?;

    // Lock the roster row for this tenant FIRST, then compare-and-set (§7.4). The lock is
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
        _ => return Err(AppError::Forbidden),
    };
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

    // ANTI-ROLLBACK (§7.4): the counter MUST strictly increase. `<=` is rejected — this
    // is what blocks replay of an old roster to re-admit an evicted device.
    if req.counter <= stored_counter {
        return Err(AppError::Conflict(
            "roster counter is not newer than the stored roster".into(),
        ));
    }
    // The vault-key epoch is monotonic non-decreasing (§4.4/§7.4): a roster may keep the
    // same epoch (membership-only change) but never lower it (that would be a rollback
    // past a vault-key rotation).
    if req.vault_key_epoch < stored_epoch {
        return Err(AppError::Conflict(
            "vault_key_epoch is older than the stored roster".into(),
        ));
    }
    // A7 strictness for the recovery path: exactly the next counter (no skipping ahead
    // past a concurrent approval — the client re-fetches and retries on 409), the SAME
    // epoch (a recovering device cannot rotate), and the caller must list itself active
    // (the grant exists only so the device can admit ITSELF).
    if recovery_bootstrap {
        if req.counter != stored_counter + 1 {
            return Err(AppError::Conflict(
                "recovery re-bootstrap must advance the roster counter by exactly one".into(),
            ));
        }
        if req.vault_key_epoch != stored_epoch {
            return Err(AppError::Forbidden);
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

    // A request that another device declined can't be approved (§15.10). A decline takes the
    // roster lock too, so whichever commits first wins, and the roster stays as it was.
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
    if !req.revoked_devices.is_empty() {
        sqlx::query(
            "UPDATE devices SET status = 'revoked', recovery_grant_at = NULL, recovered_at = NULL \
             WHERE workspace_id = $1 AND client_id = ANY($2)",
        )
        .bind(auth.tenant_id)
        .bind(&req.revoked_devices)
        .execute(&mut *tx)
        .await?;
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
