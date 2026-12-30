// SPDX-License-Identifier: AGPL-3.0-only
//! Changing the account's vault key (CRYPTO_SPEC §16.6, A13): the rotation itself, what a device
//! that is behind fetches, and the epoch check of the routes that take new content.
//!
//! The relay can open none of what it stores here. It checks that the request comes from an
//! active device with its own key and the account password, that it covers exactly the devices on
//! the list, and that of two rotations one wins. Whether the wraps hold the right key, only the
//! device that made them can check.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde::Deserialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;
use yapstack_common::auth::{
    AccountKeysResponse, RotateKeyRequest, RotateKeyResponse, VaultKeyEnvelope,
};
use yapstack_common::sync::{KEY_EPOCH_HEADER, SYNC_CAPABILITY_HEADER};
use yapstack_crypto::roster::{RosterDeviceEntry, SignedRoster};
use yapstack_crypto::rotation::{
    next_epoch, DeviceEnvelope, RotateClaim, MAX_WRAPPED_KEYRING_BYTES, WRAP_BYTES,
};
use zeroize::Zeroizing;

use crate::auth::{b64_decode, ct_eq, fetch_roster, gen_salt, require_live_sign_in};
use crate::db;
use crate::devices::require_active_caller_locked;
use crate::error::AppError;
use crate::extract::{AuthTenant, ClientIp};
use crate::state::AppState;
use crate::sync::capability::{self, FloorLock};

fn epoch_from_db(epoch: i64) -> Result<u32, AppError> {
    u32::try_from(epoch).map_err(|_| AppError::Internal("vault_key_epoch out of range".into()))
}

/// The epoch of the account's current vault key.
///
/// # Errors
/// A DB error.
pub async fn stored_epoch(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
) -> Result<u32, AppError> {
    let (epoch,): (i64,) =
        sqlx::query_as("SELECT vault_key_epoch FROM device_roster WHERE workspace_id = $1")
            .bind(tenant)
            .fetch_one(&mut **tx)
            .await?;
    epoch_from_db(epoch)
}

/// New content must be sealed under the current vault key, by its number in [`KEY_EPOCH_HEADER`].
/// A missing header is epoch 0, which every app from before rotation means. A plain read is
/// enough: what passes just before a rotation is content the keyring still opens (§16.6).
///
/// # Errors
/// [`AppError::KeyEpochStale`]; [`AppError::BadRequest`] for a header that isn't a number; a DB
/// error otherwise.
pub async fn require_epoch(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    headers: &HeaderMap,
) -> Result<(), AppError> {
    let sent: u32 = match headers.get(KEY_EPOCH_HEADER) {
        None => 0,
        Some(v) => v
            .to_str()
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .ok_or_else(|| AppError::BadRequest(format!("{KEY_EPOCH_HEADER}: not an epoch")))?,
    };
    let stored = stored_epoch(tx, tenant).await?;
    if sent != stored {
        return Err(AppError::KeyEpochStale(stored));
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct KeysQuery {
    /// The epoch of the key the caller holds.
    after: u32,
}

/// `GET /account/keys?after=<epoch>` — the current list and keyring, and the caller's own
/// envelopes since the key it holds.
pub async fn keys(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
    Query(q): Query<KeysQuery>,
) -> Result<Json<AccountKeysResponse>, AppError> {
    if !st.ratelimit.check(auth.tenant_id, &ip) {
        return Err(AppError::RateLimited);
    }
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    // Holds off a rotation, so that the list and the envelopes read below belong together.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR SHARE")
        .bind(auth.user_id)
        .execute(&mut *tx)
        .await?;
    require_active_caller_locked(&mut tx, auth.tenant_id, auth.client_id).await?;
    require_live_sign_in(&mut tx, &auth).await?;
    let list = fetch_roster(&mut tx, auth.tenant_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let rows: Vec<(i64, i64, Vec<u8>)> = sqlx::query_as(
        "SELECT from_epoch, to_epoch, envelope FROM vault_key_envelopes \
         WHERE workspace_id = $1 AND client_id = $2 AND to_epoch > $3 ORDER BY to_epoch",
    )
    .bind(auth.tenant_id)
    .bind(auth.client_id)
    .bind(i64::from(q.after))
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let envelopes = rows
        .into_iter()
        .map(|(from, to, envelope)| {
            Ok(VaultKeyEnvelope {
                from_epoch: epoch_from_db(from)?,
                to_epoch: epoch_from_db(to)?,
                envelope: B64.encode(envelope),
            })
        })
        .collect::<Result<_, AppError>>()?;
    Ok(Json(AccountKeysResponse {
        vault_key_epoch: epoch_from_db(list.vault_key_epoch)?,
        device_list: list.device_list,
        signature: B64.encode(list.signature),
        wrapped_keyring: list.wrapped_keyring.map(|k| B64.encode(k)),
        envelopes,
    }))
}

/// A rotation request with every field decoded and its length checked. Has no `Debug`: it holds
/// secrets.
struct Rotation {
    list: SignedRoster,
    signature: [u8; 64],
    current_auth_key: Zeroizing<Vec<u8>>,
    wrapped_password: [u8; WRAP_BYTES],
    wrapped_recovery: [u8; WRAP_BYTES],
    recovery_auth_key: Zeroizing<Vec<u8>>,
    wrapped_keyring: Vec<u8>,
    envelopes: Vec<DeviceEnvelope>,
    proof: [u8; 64],
}

fn exactly<const N: usize>(field: &str, value: &str) -> Result<[u8; N], AppError> {
    b64_decode(field, value)?
        .try_into()
        .map_err(|_| AppError::BadRequest(format!("{field}: expected {N} bytes")))
}

impl Rotation {
    fn decode(req: &RotateKeyRequest) -> Result<Self, AppError> {
        let recovery_auth_key =
            Zeroizing::new(b64_decode("recovery_auth_key", &req.recovery_auth_key)?);
        if recovery_auth_key.len() != 32 {
            return Err(AppError::BadRequest(
                "recovery_auth_key: expected 32 bytes".into(),
            ));
        }
        // At least one key, each 36 bytes, in the same envelope as a 32-byte vault key (§16.3).
        let wrapped_keyring = b64_decode("wrapped_keyring", &req.wrapped_keyring)?;
        let keys = wrapped_keyring.len().checked_sub(WRAP_BYTES - 32);
        if wrapped_keyring.len() > MAX_WRAPPED_KEYRING_BYTES
            || !keys.is_some_and(|n| n > 0 && n % 36 == 0)
        {
            return Err(AppError::BadRequest("wrapped_keyring: wrong length".into()));
        }
        Ok(Self {
            list: serde_json::from_value(req.device_list.clone())
                .map_err(|_| AppError::BadRequest("device_list: not valid".into()))?,
            signature: exactly("signature", &req.signature)?,
            current_auth_key: Zeroizing::new(b64_decode(
                "current_auth_key",
                &req.current_auth_key,
            )?),
            wrapped_password: exactly(
                "wrapped_vault_key_password",
                &req.wrapped_vault_key_password,
            )?,
            wrapped_recovery: exactly(
                "wrapped_vault_key_recovery",
                &req.wrapped_vault_key_recovery,
            )?,
            recovery_auth_key,
            wrapped_keyring,
            envelopes: req
                .envelopes
                .iter()
                .map(|e| {
                    Ok(DeviceEnvelope {
                        client_id: e.client_id.into_bytes(),
                        envelope: exactly("envelope", &e.envelope)?,
                    })
                })
                .collect::<Result<_, AppError>>()?,
            proof: exactly("proof", &req.proof)?,
        })
    }
}

/// Sorted by client id bytes, the order the envelopes come in.
fn sorted(mut devices: Vec<RosterDeviceEntry>) -> Vec<RosterDeviceEntry> {
    devices.sort_by_key(|d| d.client_id);
    devices
}

/// `POST /account/rotate` — replace the vault key (§16.6). All of it or nothing, in one
/// transaction under the locks a sign-in, a password change and a device list take, so of two
/// rotations the second finds another epoch and is refused.
///
/// Under the sign-in limit of `POST /pair/password`, because it checks the password.
pub async fn rotate(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<RotateKeyRequest>,
) -> Result<Json<RotateKeyResponse>, AppError> {
    if !st
        .login_ratelimit
        .check(auth.tenant_id, &crate::ratelimit::network_of(&ip))
    {
        return Err(AppError::RateLimited);
    }
    let level = capability::header_level(&headers, SYNC_CAPABILITY_HEADER)?;
    let new = Rotation::decode(&req)?;
    let to_epoch = next_epoch(req.from_epoch)
        .map_err(|_| AppError::BadRequest("from_epoch: out of range".into()))?;

    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;

    // 1. User, floor, list, devices (§15.8). The floor keeps out pulls, which stamp levels.
    let user: Option<(Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT verifier, server_salt FROM users WHERE id = $1 FOR UPDATE")
            .bind(auth.user_id)
            .fetch_optional(&mut *tx)
            .await?;
    let (verifier, server_salt) = user.ok_or(AppError::Unauthorized)?;
    let levels = capability::lock_floor(&mut tx, auth.tenant_id, FloorLock::Update).await?;
    let stored: Option<(serde_json::Value, i64, i64)> = sqlx::query_as(
        "SELECT device_list, counter, vault_key_epoch FROM device_roster \
         WHERE workspace_id = $1 FOR UPDATE",
    )
    .bind(auth.tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (stored_list, stored_counter, stored_epoch) = stored.ok_or(AppError::NotFound)?;
    let devices: Vec<(Uuid, Vec<u8>, String)> = sqlx::query_as(
        "SELECT client_id, ed25519_pub, status FROM devices WHERE workspace_id = $1 \
         ORDER BY client_id FOR NO KEY UPDATE",
    )
    .bind(auth.tenant_id)
    .fetch_all(&mut *tx)
    .await?;
    require_active_caller_locked(&mut tx, auth.tenant_id, auth.client_id).await?;
    require_live_sign_in(&mut tx, &auth).await?;
    let caller = auth.client_id.ok_or(AppError::Forbidden)?;

    // 2. No older app may be shut out, and with that the floor rises (7).
    capability::raise_for_key_rotation(&mut tx, auth.tenant_id, caller, level, levels).await?;

    // 3. One winner.
    if i64::from(req.from_epoch) != stored_epoch
        || i64::try_from(new.list.counter).ok() != stored_counter.checked_add(1)
    {
        return Err(AppError::RotationConflict);
    }

    // 4. The password.
    let computed = st
        .server_verifier(new.current_auth_key.clone(), server_salt)
        .await?;
    if !ct_eq(&computed, &verifier) {
        return Err(AppError::WrongPassword);
    }

    // 5. The new list names the next epoch and exactly the stored devices, each of them active and
    // with one envelope.
    if new.list.vault_key_epoch != to_epoch {
        return Err(AppError::BadRequest(
            "device_list: expected the next epoch".into(),
        ));
    }
    let stored_list: SignedRoster = serde_json::from_value(stored_list)
        .map_err(|_| AppError::Internal("stored device list not readable".into()))?;
    let listed = sorted(new.list.devices);
    if listed != sorted(stored_list.devices) {
        return Err(AppError::BadRequest(
            "device_list: expected the devices of the stored list".into(),
        ));
    }
    let active = |id: Uuid| {
        devices
            .iter()
            .any(|(known, _, status)| *known == id && status == "active")
    };
    if !listed.iter().all(|d| active(d.client_id)) {
        return Err(AppError::BadRequest(
            "device_list: a device is not active".into(),
        ));
    }
    if !listed
        .iter()
        .map(|d| d.client_id.into_bytes())
        .eq(new.envelopes.iter().map(|e| e.client_id))
    {
        return Err(AppError::BadRequest(
            "envelopes: expected one for each device, in order".into(),
        ));
    }

    // 6. With the key the relay knows for the caller, so that a token isn't enough.
    let device_key: [u8; 32] = devices
        .into_iter()
        .find(|(id, ..)| *id == caller)
        .and_then(|(_, key, _)| key.try_into().ok())
        .ok_or(AppError::Forbidden)?;
    RotateClaim {
        tenant_id: auth.tenant_id.as_bytes(),
        client_id: caller.as_bytes(),
        from_epoch: req.from_epoch,
        list_signature: &new.signature,
        wrapped_vault_key_password: &new.wrapped_password,
        wrapped_vault_key_recovery: &new.wrapped_recovery,
        recovery_auth_key: &new.recovery_auth_key,
        wrapped_keyring: &new.wrapped_keyring,
        envelopes: &new.envelopes,
    }
    .verify(&device_key, &new.proof)
    .map_err(|_| AppError::Forbidden)?;

    // 7. The floor is raised already.
    sqlx::query(
        "UPDATE device_roster \
         SET device_list = $2, signature = $3, counter = counter + 1, vault_key_epoch = $4, \
             wrapped_keyring = $5, updated_at = now() \
         WHERE workspace_id = $1",
    )
    .bind(auth.tenant_id)
    .bind(&req.device_list)
    .bind(new.signature.as_slice())
    .bind(i64::from(to_epoch))
    .bind(&new.wrapped_keyring)
    .execute(&mut *tx)
    .await?;
    let salt = gen_salt();
    let recovery_verifier = st
        .server_verifier(new.recovery_auth_key, salt.to_vec())
        .await?;
    let (recovery_version,): (i64,) = sqlx::query_as(
        "UPDATE users SET wrapped_vault_key_password = $2, wrapped_vault_key_recovery = $3, \
                recovery_salt = $4, recovery_verifier = $5, \
                recovery_version = recovery_version + 1, recovery_saved = false, \
                recovery_changed_at = now(), recovery_changed_by = $6 \
         WHERE id = $1 RETURNING recovery_version",
    )
    .bind(auth.user_id)
    .bind(new.wrapped_password.as_slice())
    .bind(new.wrapped_recovery.as_slice())
    .bind(salt.as_slice())
    .bind(recovery_verifier.as_slice())
    .bind(caller)
    .fetch_one(&mut *tx)
    .await?;
    let (ids, envelopes): (Vec<Uuid>, Vec<Vec<u8>>) = new
        .envelopes
        .iter()
        .map(|e| (Uuid::from_bytes(e.client_id), e.envelope.to_vec()))
        .unzip();
    sqlx::query(
        "INSERT INTO vault_key_envelopes (workspace_id, to_epoch, client_id, from_epoch, envelope) \
         SELECT $1, $2, e.client_id, $3, e.envelope \
         FROM unnest($4::uuid[], $5::bytea[]) AS e(client_id, envelope)",
    )
    .bind(auth.tenant_id)
    .bind(i64::from(to_epoch))
    .bind(stored_epoch)
    .bind(&ids)
    .bind(&envelopes)
    .execute(&mut *tx)
    .await?;
    // Waiting devices sign in again for the new key. What the old code gave ends with it.
    sqlx::query(
        "UPDATE refresh_tokens SET revoked = true \
         WHERE workspace_id = $1 AND NOT revoked \
           AND (client_id IS NULL OR client_id NOT IN \
                (SELECT client_id FROM devices WHERE workspace_id = $1 AND status = 'active'))",
    )
    .bind(auth.tenant_id)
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
    crate::pair::end_all(&mut tx, auth.tenant_id).await?;

    // 8.
    let last_seq: Option<(i64,)> =
        sqlx::query_as("SELECT next_seq - 1 FROM tenant_seq WHERE workspace_id = $1")
            .bind(auth.tenant_id)
            .fetch_optional(&mut *tx)
            .await?;
    tx.commit().await?;
    st.sse
        .wake(auth.tenant_id, last_seq.map_or(0, |(seq,)| seq));
    tracing::info!("vault key changed");
    Ok(Json(RotateKeyResponse {
        vault_key_epoch: to_epoch,
        recovery_version: u64::try_from(recovery_version)
            .map_err(|_| AppError::Internal("negative recovery_version".into()))?,
    }))
}
