// SPDX-License-Identifier: AGPL-3.0-only
//! The pairing mailbox's routes (CRYPTO_SPEC §15.8). Adding the new device and its one sign-in
//! come later.
//!
//! The new device has no account when it calls these, so it shows only the session id it read
//! from the code. That travels in a header, where proxy access logs don't collect it.

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use uuid::Uuid;
use yapstack_common::auth::PAIR_SESSION_HEADER;

use crate::db;
use crate::error::AppError;
use crate::extract::{AuthTenant, ClientIp};
use crate::mailbox::{MailboxError, Opener, SessionId, Slot};
use crate::state::AppState;

impl From<MailboxError> for AppError {
    fn from(e: MailboxError) -> Self {
        match e {
            MailboxError::Gone => AppError::NotFound,
            MailboxError::Taken => AppError::AlreadyWritten,
            MailboxError::AccountFull | MailboxError::TooManyWaiting => AppError::RateLimited,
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

/// `POST /pair/session` — an approved device opens the session it shows a code for.
///
/// Its sign-in must not have been ended: a password change ends every other device's sign-in,
/// but their access tokens work for up to 15 minutes more. Checked after the user row is
/// locked, the order the sign-in routes use, so a password change can't come in between.
pub async fn open(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let id = session_id(&headers)?;
    if !st.ratelimit.check(auth.tenant_id, &ip) {
        return Err(AppError::RateLimited);
    }
    let opener = opener(&auth).ok_or(AppError::Forbidden)?;
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR SHARE")
        .bind(auth.user_id)
        .execute(&mut *tx)
        .await?;
    crate::devices::require_active_caller_locked(&mut tx, auth.tenant_id, auth.client_id).await?;
    let (signed_in,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM refresh_tokens \
                        WHERE workspace_id = $1 AND client_id = $2 AND NOT revoked \
                          AND rotated_at IS NULL AND expires_at > now())",
    )
    .bind(auth.tenant_id)
    .bind(opener.client_id)
    .fetch_one(&mut *tx)
    .await?;
    if !signed_in {
        return Err(AppError::Unauthorized);
    }
    // Opened while the rows are still locked, so a password change can't end the sign-in first.
    st.mailbox.open(id, opener)?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({ "status": "ok" })))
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
    if !st.pair_ratelimit.check(Uuid::nil(), ip) {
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
        st.mailbox.cancel(&id, opener);
    }
    Ok(Json(serde_json::json!({ "status": "ok" })))
}
