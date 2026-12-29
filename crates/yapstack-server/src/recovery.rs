// SPDX-License-Identifier: AGPL-3.0-only
//! Replacing the recovery code (CRYPTO_SPEC §16.7, A14), and the password check a device makes
//! before it (§16.6). Every route needs an active device with a live sign-in.
//!
//! The relay never sees the code: only its `recovery_auth_key`, which it hashes and discards as
//! at sign-up, and the wrap, which it can't open. It can't see the identity check the app made
//! either, only that the device's own key signed the request.

use axum::extract::State;
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use uuid::Uuid;
use yapstack_common::auth::{
    PasswordCheckRequest, PasswordCheckResponse, RecoveryCodeInfo, RecoveryCodeSavedRequest,
    ReplaceRecoveryCodeRequest,
};
use yapstack_crypto::recovery::ReplaceClaim;
use zeroize::Zeroizing;

use crate::auth::{b64_decode, ct_eq, gen_salt, require_live_sign_in};
use crate::db;
use crate::devices::{require_active_caller, require_active_caller_locked};
use crate::error::AppError;
use crate::extract::{AuthTenant, ClientIp};
use crate::state::AppState;

/// `POST /auth/password/check` — the account password typed on a device that is signed in
/// already. The answer is the password wrap, which the app opens to compare with its vault key.
/// A wrong key is 403 `wrong_password`; a token that isn't valid is the usual 401 before that.
/// Under the same limit as `POST /pair/password`.
pub async fn check_password(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
    Json(req): Json<PasswordCheckRequest>,
) -> Result<Json<PasswordCheckResponse>, AppError> {
    if !st
        .login_ratelimit
        .check(auth.tenant_id, &crate::ratelimit::network_of(&ip))
    {
        return Err(AppError::RateLimited);
    }
    let auth_key = Zeroizing::new(b64_decode("auth_key", &req.auth_key)?);
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    require_active_caller(&mut tx, auth.tenant_id, auth.client_id).await?;
    require_live_sign_in(&mut tx, &auth).await?;
    let (verifier, server_salt, wrap): (Vec<u8>, Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT verifier, server_salt, wrapped_vault_key_password FROM users WHERE id = $1",
    )
    .bind(auth.user_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    let computed = st.server_verifier(auth_key, server_salt).await?;
    if !ct_eq(&computed, &verifier) {
        return Err(AppError::WrongPassword);
    }
    Ok(Json(PasswordCheckResponse {
        wrapped_vault_key_password: B64.encode(wrap),
    }))
}

/// `GET /auth/recovery-code` — which code counts now, when it was made and on which device.
pub async fn info(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
) -> Result<Json<RecoveryCodeInfo>, AppError> {
    if !st.ratelimit.check(auth.tenant_id, &ip) {
        return Err(AppError::RateLimited);
    }
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    require_active_caller(&mut tx, auth.tenant_id, auth.client_id).await?;
    require_live_sign_in(&mut tx, &auth).await?;
    let info = read_info(&mut tx, auth.user_id).await?;
    tx.commit().await?;
    Ok(Json(info))
}

async fn read_info(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
) -> Result<RecoveryCodeInfo, AppError> {
    type Row = (i64, Vec<u8>, bool, Option<DateTime<Utc>>, Option<Uuid>);
    let (version, wrap_hash, saved, changed_at, changed_by): Row = sqlx::query_as(
        "SELECT recovery_version, sha256(wrapped_vault_key_recovery), recovery_saved, \
                recovery_changed_at, recovery_changed_by \
         FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(RecoveryCodeInfo {
        version: u64::try_from(version)
            .map_err(|_| AppError::Internal("negative recovery_version".into()))?,
        wrap_hash: B64.encode(wrap_hash),
        saved,
        changed_at: changed_at.map(|t| t.to_rfc3339()),
        changed_by,
    })
}

/// `recovery_version`, wrap, salt and verifier. The last two are NULL for an account without a
/// recovery sign-in.
type StoredCode = (i64, Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>);

/// `PUT /auth/recovery-code` — replace the recovery code. The wrap, the salt and the verifier
/// change together, so the old code counts until the commit and not after it.
///
/// Of two devices that read the same version, the second gets `recovery_code_changed`. The same
/// request sent again succeeds and changes nothing, so a lost reply can be retried.
///
/// What the old code gave ends with it: a fresh recovery grant (A7) and the 15 minutes in which
/// a password can be changed without the current one (A9).
pub async fn replace(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
    Json(req): Json<ReplaceRecoveryCodeRequest>,
) -> Result<Json<RecoveryCodeInfo>, AppError> {
    if !st.ratelimit.check(auth.tenant_id, &ip) {
        return Err(AppError::RateLimited);
    }
    let recovery_auth_key =
        Zeroizing::new(b64_decode("recovery_auth_key", &req.recovery_auth_key)?);
    let wrap = b64_decode(
        "wrapped_vault_key_recovery",
        &req.wrapped_vault_key_recovery,
    )?;
    // As for a password change: a truncated request must not leave the account with a code that
    // opens nothing. The wrap is a committing envelope of a 32-byte key (§1.3, §4.2).
    if recovery_auth_key.len() != 32 {
        return Err(AppError::BadRequest(
            "recovery_auth_key: expected 32 bytes".into(),
        ));
    }
    if wrap.len() != 105 {
        return Err(AppError::BadRequest(
            "wrapped_vault_key_recovery: expected a 105-byte committing envelope".into(),
        ));
    }
    let proof: [u8; 64] = b64_decode("proof", &req.proof)?
        .try_into()
        .map_err(|_| AppError::BadRequest("proof: expected 64 bytes".into()))?;
    let version = i64::try_from(req.version)
        .map_err(|_| AppError::BadRequest("version: out of range".into()))?;

    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    // User, device, tokens: the order the sign-in routes use. The user row is what a recovery,
    // a password change and every list upload lock first, so none of them runs meanwhile.
    let row: Option<StoredCode> = sqlx::query_as(
        "SELECT recovery_version, wrapped_vault_key_recovery, recovery_salt, recovery_verifier \
         FROM users WHERE id = $1 FOR UPDATE",
    )
    .bind(auth.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (stored_version, stored_wrap, stored_salt, stored_verifier) =
        row.ok_or(AppError::Unauthorized)?;
    require_active_caller_locked(&mut tx, auth.tenant_id, auth.client_id).await?;
    require_live_sign_in(&mut tx, &auth).await?;
    let caller = auth.client_id.ok_or(AppError::Forbidden)?;

    let epoch = crate::rotation::stored_epoch(&mut tx, auth.tenant_id).await?;
    if req.vault_key_epoch != epoch {
        return Err(AppError::KeyEpochStale(epoch));
    }
    let again = version == stored_version && wrap == stored_wrap;
    if !again && stored_version.checked_add(1) != Some(version) {
        return Err(AppError::RecoveryCodeChanged);
    }
    let (device_key,): (Vec<u8>,) = sqlx::query_as(
        "SELECT ed25519_pub FROM devices WHERE workspace_id = $1 AND client_id = $2",
    )
    .bind(auth.tenant_id)
    .bind(caller)
    .fetch_one(&mut *tx)
    .await?;
    let device_key: [u8; 32] = device_key.try_into().map_err(|_| AppError::Forbidden)?;
    ReplaceClaim {
        tenant_id: auth.tenant_id.as_bytes(),
        client_id: caller.as_bytes(),
        version: req.version,
        vault_key_epoch: req.vault_key_epoch,
        wrapped_vault_key_recovery: &wrap,
        recovery_auth_key: &recovery_auth_key,
    }
    .verify(&device_key, &proof)
    .map_err(|_| AppError::Forbidden)?;

    if again {
        let (Some(salt), Some(verifier)) = (stored_salt, stored_verifier) else {
            return Err(AppError::RecoveryCodeChanged);
        };
        let computed = st.server_verifier(recovery_auth_key, salt).await?;
        if !ct_eq(&computed, &verifier) {
            return Err(AppError::RecoveryCodeChanged);
        }
        return Ok(Json(read_info(&mut tx, auth.user_id).await?));
    }

    let salt = gen_salt();
    let verifier = st.server_verifier(recovery_auth_key, salt.to_vec()).await?;
    sqlx::query(
        "UPDATE users SET wrapped_vault_key_recovery = $2, recovery_salt = $3, \
                recovery_verifier = $4, recovery_version = $5, recovery_saved = true, \
                recovery_changed_at = now(), recovery_changed_by = $6 \
         WHERE id = $1",
    )
    .bind(auth.user_id)
    .bind(&wrap)
    .bind(salt.as_slice())
    .bind(verifier.as_slice())
    .bind(version)
    .bind(caller)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE devices SET recovery_grant_at = NULL, recovered_at = NULL \
         WHERE workspace_id = $1 \
           AND (recovery_grant_at IS NOT NULL OR recovered_at IS NOT NULL)",
    )
    .bind(auth.tenant_id)
    .execute(&mut *tx)
    .await?;
    let info = read_info(&mut tx, auth.user_id).await?;
    tx.commit().await?;
    tracing::info!("recovery code replaced");
    Ok(Json(info))
}

/// `POST /auth/recovery-code/saved` — the user confirmed the code that a rotation made (§16.6).
/// Confirming it twice succeeds.
pub async fn saved(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
    Json(req): Json<RecoveryCodeSavedRequest>,
) -> Result<Json<RecoveryCodeInfo>, AppError> {
    if !st.ratelimit.check(auth.tenant_id, &ip) {
        return Err(AppError::RateLimited);
    }
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    // Locked, so that a rotation can't put another code there in between.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(auth.user_id)
        .execute(&mut *tx)
        .await?;
    require_active_caller_locked(&mut tx, auth.tenant_id, auth.client_id).await?;
    require_live_sign_in(&mut tx, &auth).await?;
    if read_info(&mut tx, auth.user_id).await?.version != req.version {
        return Err(AppError::RecoveryCodeChanged);
    }
    sqlx::query("UPDATE users SET recovery_saved = true WHERE id = $1")
        .bind(auth.user_id)
        .execute(&mut *tx)
        .await?;
    let info = read_info(&mut tx, auth.user_id).await?;
    tx.commit().await?;
    Ok(Json(info))
}
