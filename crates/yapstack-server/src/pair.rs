// SPDX-License-Identifier: AGPL-3.0-only
//! Pairing's routes (CRYPTO_SPEC §15.8): the mailbox, the enrolment permission, the password
//! check and the paired device's one sign-in. Adding the device is in `devices::put_roster`.
//!
//! The new device has no account when it calls these, so it shows only the session id it read
//! from the code. That travels in a header, where proxy access logs don't collect it.

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde::Deserialize;
use uuid::Uuid;
use yapstack_common::auth::{
    PairFinishRequest, PairFinishResponse, PairPasswordRequest, PairPasswordResponse,
    PAIR_SESSION_HEADER,
};
use yapstack_crypto::pairing::{verify_signin_proof, SigninClaim};
use zeroize::Zeroizing;

use crate::db;
use crate::error::AppError;
use crate::extract::{AuthTenant, ClientIp};
use crate::mailbox::{Address, MailboxError, Opener, SessionId, Slot};
use crate::state::AppState;

impl From<MailboxError> for AppError {
    fn from(e: MailboxError) -> Self {
        match e {
            MailboxError::Gone => AppError::NotFound,
            MailboxError::Taken => AppError::AlreadyWritten,
            MailboxError::AccountFull
            | MailboxError::AddressFull
            | MailboxError::TooManyWaiting => AppError::RateLimited,
            MailboxError::Full => AppError::Unavailable("too many devices are pairing".into()),
        }
    }
}

/// The session id: 32 hexadecimal digits in [`PAIR_SESSION_HEADER`].
fn session_id(headers: &HeaderMap) -> Result<SessionId, AppError> {
    let mut id = [0u8; 16];
    headers
        .get(PAIR_SESSION_HEADER)
        .and_then(|v| hex::decode_to_slice(v.as_bytes(), &mut id).ok())
        .ok_or_else(|| {
            AppError::BadRequest(format!("{PAIR_SESSION_HEADER}: expected 32 hex digits"))
        })?;
    Ok(id)
}

fn opener(auth: &AuthTenant) -> Option<Opener> {
    auth.client_id.map(|client_id| Opener {
        tenant_id: auth.tenant_id,
        client_id,
    })
}

/// `POST /pair/session` — an approved device opens the session it shows a code for, and the
/// enrolment permission that goes with it (CRYPTO_SPEC §15.8).
///
/// The sign-in its token names must not have ended: signing out or a password change leaves
/// the access token working for up to 15 minutes more, for what a token alone allows. Checked
/// after the user row is locked, the order the sign-in routes use, so a password change can't
/// come in between. That sign-in owns the permission, and ending it deletes the permission.
pub async fn open(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    if !st.ratelimit.check(auth.tenant_id, &ip) {
        return Err(AppError::RateLimited);
    }
    let opener = opener(&auth).ok_or(AppError::Forbidden)?;
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    // User, device, permissions, tokens.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR SHARE")
        .bind(auth.user_id)
        .execute(&mut *tx)
        .await?;
    crate::devices::require_active_caller_locked(&mut tx, auth.tenant_id, auth.client_id).await?;
    crate::auth::require_live_sign_in(&mut tx, &auth).await?;
    let id = session_id(&headers)?;
    delete_expired(&mut tx, auth.tenant_id).await?;
    // A new session replaces the device's own open one.
    sqlx::query(
        "DELETE FROM pair_permissions \
         WHERE workspace_id = $1 AND opener_client_id = $2 AND state = 'open'",
    )
    .bind(auth.tenant_id)
    .bind(opener.client_id)
    .execute(&mut *tx)
    .await?;
    // An id in use, also by another account whose row this one can't see, is never taken over.
    let added = sqlx::query(
        "INSERT INTO pair_permissions (session_id, workspace_id, opener_client_id, owner_family, \
                                       state) \
         VALUES ($1, $2, $3, $4, 'open') ON CONFLICT (session_id) DO NOTHING",
    )
    .bind(id.as_slice())
    .bind(auth.tenant_id)
    .bind(opener.client_id)
    .bind(auth.sign_in)
    .execute(&mut *tx)
    .await?;
    if added.rows_affected() != 1 {
        return Err(AppError::AlreadyWritten);
    }
    // Opened while the rows are still locked, so a password change can't end the sign-in first.
    st.mailbox.open(id, opener, Address::of(&ip))?;
    if let Err(e) = tx.commit().await {
        st.mailbox.cancel(&id, opener);
        return Err(e.into());
    }
    Ok(Json(serde_json::json!({ "status": "ok" })))
}

/// `POST /pair/password` — when T asks for the account password, it checks the one typed here
/// (§15.8). Only for the device that opened this session and is still in it, under the sign-in
/// limit. The answer is the password wrap, which T opens to compare with its vault key.
/// A wrong key is 403 `wrong_password`; a token that isn't valid is the usual 401 before that.
pub async fn password(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<PairPasswordRequest>,
) -> Result<Json<PairPasswordResponse>, AppError> {
    let id = session_id(&headers)?;
    // Per account and network: an IPv6 client counts as its /64, as at password sign-in.
    if !st
        .login_ratelimit
        .check(auth.tenant_id, &crate::ratelimit::network_of(&ip))
    {
        return Err(AppError::RateLimited);
    }
    let auth_key = Zeroizing::new(
        B64.decode(&req.auth_key)
            .map_err(|_| AppError::BadRequest("auth_key: invalid base64".into()))?,
    );
    auth.client_id.ok_or(AppError::Forbidden)?;
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    let (open,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM pair_permissions \
                        WHERE session_id = $1 AND workspace_id = $2 AND state = 'open' \
                          AND owner_family = $3 \
                          AND opened_at > now() - interval '10 minutes')",
    )
    .bind(id.as_slice())
    .bind(auth.tenant_id)
    .bind(auth.sign_in)
    .fetch_one(&mut *tx)
    .await?;
    if !open {
        return Err(AppError::NotFound);
    }
    let (verifier, server_salt, wrap): (Vec<u8>, Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT verifier, server_salt, wrapped_vault_key_password FROM users WHERE id = $1",
    )
    .bind(auth.user_id)
    .fetch_one(&mut *tx)
    .await?;
    let computed = st.server_verifier(auth_key, server_salt).await?;
    if !crate::auth::ct_eq(&computed, &verifier) {
        return Err(AppError::WrongPassword);
    }
    Ok(Json(PairPasswordResponse {
        wrapped_vault_key_password: B64.encode(wrap),
    }))
}

/// `POST /auth/pair/finish` — the paired device signs in once, with its device key (§15.8).
///
/// The account comes from the email, as at password sign-in, because row-level security hides
/// the permission until the account is known. Every failure is the same 401, and a failed
/// attempt leaves the permission as it was. Locks the user, then the device, then the
/// permission, so a password change or a removal either comes first, and the sign-in fails, or
/// waits for it and then ends it.
pub async fn finish(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(req): Json<PairFinishRequest>,
) -> Result<Json<PairFinishResponse>, AppError> {
    // Per network, as at password sign-in: an IPv6 client counts as its /64.
    if !st
        .login_ratelimit
        .check(Uuid::nil(), &crate::ratelimit::network_of(&ip))
    {
        return Err(AppError::RateLimited);
    }
    let refused = || AppError::Unauthorized;
    let mut id = [0u8; 16];
    hex::decode_to_slice(&req.session_id, &mut id).map_err(|_| refused())?;
    let proof: [u8; 64] = B64
        .decode(&req.proof)
        .ok()
        .and_then(|p| p.try_into().ok())
        .ok_or_else(refused)?;
    let account: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT l.user_id, l.workspace_id FROM yapstack_lookup_login($1) l")
            .bind(&req.email)
            .fetch_optional(&st.pool)
            .await?;
    let (user_id, tenant_id) = account.ok_or_else(refused)?;

    let mut tx = db::begin_tenant_tx(&st.pool, tenant_id).await?;
    let (email, salt_enc): (String, Vec<u8>) =
        sqlx::query_as("SELECT email, salt_enc FROM users WHERE id = $1 FOR SHARE")
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await?;
    let device: Option<(Vec<u8>, String)> = sqlx::query_as(
        "SELECT ed25519_pub, status FROM devices \
         WHERE workspace_id = $1 AND client_id = $2 FOR SHARE",
    )
    .bind(tenant_id)
    .bind(req.client_id)
    .fetch_optional(&mut *tx)
    .await?;
    // Removing N also deletes its permission, so this is a second check, kept on the sign-in
    // path in case a later way of ending a device leaves its permission behind.
    let key: [u8; 32] = match device {
        Some((key, status)) if status == "active" => key.try_into().map_err(|_| refused())?,
        _ => return Err(refused()),
    };
    let handshake: Option<(Vec<u8>,)> = sqlx::query_as(
        // Only an enrolled row names a paired device.
        "SELECT handshake_hash FROM pair_permissions \
         WHERE session_id = $1 AND workspace_id = $2 \
           AND paired_client_id = $3 AND enrolled_at > now() - interval '10 minutes' \
         FOR UPDATE",
    )
    .bind(id.as_slice())
    .bind(tenant_id)
    .bind(req.client_id)
    .fetch_optional(&mut *tx)
    .await?;
    let handshake: [u8; 32] = handshake
        .and_then(|(h,)| h.try_into().ok())
        .ok_or_else(refused)?;
    let claim = SigninClaim {
        session_id: &id,
        handshake_hash: &handshake,
        tenant_id: tenant_id.as_bytes(),
        client_id: req.client_id.as_bytes(),
    };
    verify_signin_proof(&key, &claim, &proof).map_err(|_| refused())?;

    sqlx::query("DELETE FROM pair_permissions WHERE session_id = $1")
        .bind(id.as_slice())
        .execute(&mut *tx)
        .await?;
    delete_expired(&mut tx, tenant_id).await?;
    let tokens =
        crate::auth::issue_pair(&st, &mut tx, user_id, tenant_id, Some(req.client_id)).await?;
    let list = crate::auth::fetch_roster(&mut tx, tenant_id)
        .await?
        .ok_or(AppError::NotFound)?;
    tx.commit().await?;
    tracing::info!("paired device signed in");
    Ok(Json(PairFinishResponse {
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        tenant_id,
        email,
        salt_enc: B64.encode(salt_enc),
        device_list: list.device_list,
        signature: B64.encode(list.signature),
        wrapped_keyring: list.wrapped_keyring.map(|k| B64.encode(k)),
    }))
}

// ------------------------------------------------------------- the permission's ends

/// Rows that no longer count. Called whenever a row of the account is made or used.
pub(crate) async fn delete_expired(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query(
        "DELETE FROM pair_permissions WHERE workspace_id = $1 \
         AND coalesce(enrolled_at, opened_at) <= now() - interval '10 minutes'",
    )
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// A password change or a recovery: every row of the account.
pub(crate) async fn end_all(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query("DELETE FROM pair_permissions WHERE workspace_id = $1")
        .bind(tenant_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// A removal: the rows of a removed T or N.
pub(crate) async fn end_for_devices(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    devices: &[Uuid],
) -> Result<(), AppError> {
    sqlx::query(
        "DELETE FROM pair_permissions WHERE workspace_id = $1 \
         AND (opener_client_id = ANY($2) OR paired_client_id = ANY($2))",
    )
    .bind(tenant_id)
    .bind(devices)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// After sign-ins end (sign-out, or a refresh token used twice): the open rows they owned. Runs
/// after the tokens are revoked, which is after their rows are locked. No transaction that
/// holds a permission row waits for a token row, so this order can't deadlock.
pub(crate) async fn end_open_of_ended_sign_ins(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query(
        "DELETE FROM pair_permissions p WHERE p.workspace_id = $1 AND p.state = 'open' \
         AND NOT EXISTS (SELECT 1 FROM refresh_tokens r \
                         WHERE r.workspace_id = $1 AND r.family_id = p.owner_family \
                           AND NOT r.revoked AND r.rotated_at IS NULL \
                           AND r.expires_at > now())",
    )
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Deletes expired permissions of every account at start and then every 5 minutes, so none
/// stays more than 15 minutes.
pub fn spawn_sweep(state: &AppState) {
    let pool = state.pool.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(5 * 60));
        loop {
            every.tick().await;
            match sqlx::query_scalar::<_, i64>("SELECT yapstack_sweep_pair_permissions()")
                .fetch_one(&pool)
                .await
            {
                Ok(deleted) => tracing::debug!(deleted, "expired pairing permissions swept"),
                Err(e) => tracing::warn!(error = %e, "pairing permission sweep failed"),
            }
        }
    });
}

#[derive(Deserialize)]
pub struct SlotQuery {
    /// 1 to 6, for M1 to M6.
    slot: u8,
}

impl SlotQuery {
    fn slot(&self) -> Result<Slot, AppError> {
        Slot::new(self.slot).ok_or_else(|| AppError::BadRequest("slot: expected 1 to 6".into()))
    }
}

/// Both message routes: the session has to exist before anything is counted or stored, so
/// someone who only guesses at ids leaves nothing behind in memory.
fn known_session(st: &AppState, headers: &HeaderMap, ip: &str) -> Result<SessionId, AppError> {
    let id = session_id(headers)?;
    if !st.mailbox.is_open(&id) {
        return Err(AppError::NotFound);
    }
    // By address, an IPv6 client as its /64, so that changing address doesn't reset it.
    if !st
        .pair_ratelimit
        .check(Uuid::nil(), &Address::of(ip).as_key())
    {
        return Err(AppError::RateLimited);
    }
    Ok(id)
}

/// `PUT /pair/message?slot=` — the body is the message, up to 4 KiB. The new device's slots
/// need only the session id. The others need the token of the device that opened the session.
pub async fn write(
    State(st): State<AppState>,
    auth: Option<AuthTenant>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Query(q): Query<SlotQuery>,
    message: Bytes,
) -> Result<Json<serde_json::Value>, AppError> {
    let slot = q.slot()?;
    let id = known_session(&st, &headers, &ip)?;
    if message.is_empty() {
        return Err(AppError::BadRequest("message: empty".into()));
    }
    // Not a 404: an access token can run out in the middle of a session and be renewed.
    if slot.is_openers() && auth.is_none() {
        return Err(AppError::Unauthorized);
    }
    let writer = auth.as_ref().and_then(opener);
    st.mailbox.write(&id, slot, writer, &message)?;
    Ok(Json(serde_json::json!({ "status": "ok" })))
}

/// `GET /pair/message?slot=` — the message as it was written, or 204 if it hasn't come after
/// 25 seconds. 404 once the session is over.
pub async fn read(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Query(q): Query<SlotQuery>,
) -> Result<Response, AppError> {
    let slot = q.slot()?;
    let id = known_session(&st, &headers, &ip)?;
    Ok(match st.mailbox.read(&id, slot).await? {
        None => StatusCode::NO_CONTENT.into_response(),
        Some(message) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            Bytes::copy_from_slice(&message),
        )
            .into_response(),
    })
}

/// `DELETE /pair/session` — the device that opened a session ends it. The answer is the same
/// when there is nothing to end, or when it belongs to another device.
pub async fn cancel(
    State(st): State<AppState>,
    auth: AuthTenant,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let id = session_id(&headers)?;
    if let Some(opener) = opener(&auth) {
        // Not a permission that an upload already used: that one is N's now.
        let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
        sqlx::query(
            "DELETE FROM pair_permissions \
             WHERE session_id = $1 AND workspace_id = $2 AND opener_client_id = $3 \
               AND state = 'open'",
        )
        .bind(id.as_slice())
        .bind(auth.tenant_id)
        .bind(opener.client_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        st.mailbox.cancel(&id, opener);
    }
    Ok(Json(serde_json::json!({ "status": "ok" })))
}
