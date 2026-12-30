// SPDX-License-Identifier: AGPL-3.0-only
//! Uniform HTTP error type. Internal/DB errors NEVER leak details to the client.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use yapstack_common::sync::{SyncCapabilityBlocked, SyncCapabilityLevels, SyncCapabilityRefusal};
use yapstack_entitlements::wire::QuotaExceeded;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("bad request: {0}")]
    BadRequest(String),
    #[error("unauthorized")]
    Unauthorized,
    #[error("forbidden")]
    Forbidden,
    #[error("conflict: {0}")]
    Conflict(String),
    /// Another message is already in this pairing slot, or the session id is in use: HTTP 409
    /// `already_written`.
    #[error("already written")]
    AlreadyWritten,
    /// A pairing upload names a device id that belongs to another account: HTTP 409
    /// `device_other_account`.
    #[error("device of another account")]
    DeviceOtherAccount,
    /// A pairing upload names one of this account's devices with another key: HTTP 409
    /// `device_key_mismatch`.
    #[error("device key mismatch")]
    DeviceKeyMismatch,
    /// A pairing upload has no open permission for the caller's sign-in: HTTP 409
    /// `pair_session_ended`.
    #[error("pairing session ended")]
    PairSessionEnded,
    /// A pairing upload would make active a device that was removed after the pairing
    /// started: HTTP 409 `pair_device_removed`.
    #[error("paired device removed")]
    PairDeviceRemoved,
    /// `POST /pair/password` was given a key that isn't the account password, by a caller whose
    /// sign-in is valid: HTTP 403 `wrong_password`. Not a 401, which clients answer by renewing
    /// their token, and only after the token is checked, so it tells nothing to anyone else.
    #[error("wrong password")]
    WrongPassword,
    /// The recovery code was replaced meanwhile, by another device or an earlier request: HTTP
    /// 409 `recovery_code_changed`.
    #[error("recovery code changed")]
    RecoveryCodeChanged,
    /// The request was made for another vault key than the account's current one: HTTP 409
    /// `key_epoch_stale`, carrying the current epoch. Not `conflict`, which makes a client drop
    /// its unsent changes.
    #[error("vault key epoch stale")]
    KeyEpochStale(u32),
    /// Another device changed the vault key or the device list first: HTTP 409
    /// `rotation_conflict`.
    #[error("rotation conflict")]
    RotationConflict,
    /// An approval names a device whose request was declined: HTTP 409 `device_declined`.
    #[error("device declined")]
    DeviceDeclined,
    /// A decline names a device that is already approved: HTTP 409 `already_approved`.
    #[error("already approved")]
    AlreadyApproved,
    /// A decline names a device that just signed in with the recovery code: HTTP 409
    /// `recovering`.
    #[error("recovering")]
    Recovering,
    /// A decline names an earlier request of a device that has asked again since: HTTP 409
    /// `request_changed`.
    #[error("request changed")]
    RequestChanged,
    /// A declined device renews its sign-in: a 401 like any other dead sign-in, which is all
    /// an older app looks at, with the code `device_declined`.
    #[error("sign-in declined")]
    SignInDeclined,
    /// A device that another device removed renews its sign-in: a 401 like any other dead
    /// sign-in, with the code `device_removed`. Only after the token's signature is checked, so
    /// only someone holding a refresh token issued to that device learns it.
    #[error("sign-in removed")]
    SignInRemoved,
    #[error("not found")]
    NotFound,
    /// The single-choke-point quota breach (HTTP 429). Carries the machine-readable
    /// `quota_exceeded` shape (ENTITLEMENTS_SEAM.md) verbatim.
    #[error("quota exceeded")]
    Quota(Box<QuotaExceeded>),
    /// Push rate limit (SYNC_SPEC §9.4) — distinct from a quota breach.
    #[error("rate limited")]
    RateLimited,
    /// A required subsystem (e.g. object storage) is not configured. NEVER used to
    /// gate reads.
    #[error("service unavailable: {0}")]
    Unavailable(String),
    /// The caller's sync capability is below the workspace floor (ADR 0006 §5.7): HTTP 426
    /// `update_required`, carrying the current levels.
    #[error("update required")]
    UpdateRequired(SyncCapabilityLevels),
    /// A push batch declares a capability level above the floor the relay holds right now
    /// (ADR 0006 §5.4): HTTP 409 `sync_capability_floor`, carrying the current levels.
    #[error("sync capability floor")]
    CapabilityFloor(SyncCapabilityLevels),
    /// A floor raise was refused because in-window devices report a lower level: HTTP 409
    /// `sync_capability_blocked` with the blocking devices.
    #[error("sync capability raise blocked")]
    CapabilityBlocked(Box<SyncCapabilityBlocked>),
    #[error("database error")]
    Db(#[from] sqlx::Error),
    #[error("internal error")]
    Internal(String),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        // The quota error has a bespoke, published body shape — emit it directly.
        if let AppError::Quota(q) = &self {
            return (StatusCode::TOO_MANY_REQUESTS, Json(q.as_ref())).into_response();
        }
        match &self {
            AppError::UpdateRequired(l) => {
                return (
                    StatusCode::UPGRADE_REQUIRED,
                    Json(capability_refusal(
                        "update_required",
                        "Update YapStack to keep syncing",
                        *l,
                    )),
                )
                    .into_response();
            }
            AppError::CapabilityFloor(l) => {
                return (
                    StatusCode::CONFLICT,
                    Json(capability_refusal(
                        "sync_capability_floor",
                        "batch needs a higher workspace sync capability",
                        *l,
                    )),
                )
                    .into_response();
            }
            AppError::CapabilityBlocked(b) => {
                return (StatusCode::CONFLICT, Json(b.as_ref())).into_response();
            }
            AppError::KeyEpochStale(epoch) => {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "code": "key_epoch_stale",
                        "message": "the account has another vault key",
                        "vault_key_epoch": epoch,
                    })),
                )
                    .into_response();
            }
            _ => {}
        }
        let (status, code, message) = match &self {
            AppError::BadRequest(m) => (StatusCode::BAD_REQUEST, "bad_request", m.clone()),
            // Constant-time-ish uniform message: never distinguish "unknown user" from
            // "bad verifier" (account-existence oracle avoidance, CRYPTO_SPEC §3.2).
            AppError::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "invalid credentials".into(),
            ),
            AppError::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "forbidden".into()),
            AppError::WrongPassword => (
                StatusCode::FORBIDDEN,
                "wrong_password",
                "wrong password".into(),
            ),
            AppError::Conflict(m) => (StatusCode::CONFLICT, "conflict", m.clone()),
            AppError::DeviceOtherAccount => (
                StatusCode::CONFLICT,
                "device_other_account",
                "this device belongs to another account".into(),
            ),
            AppError::DeviceKeyMismatch => (
                StatusCode::CONFLICT,
                "device_key_mismatch",
                "this device is registered with another key".into(),
            ),
            AppError::PairSessionEnded => (
                StatusCode::CONFLICT,
                "pair_session_ended",
                "this pairing has ended".into(),
            ),
            AppError::PairDeviceRemoved => (
                StatusCode::CONFLICT,
                "pair_device_removed",
                "this device was removed after the pairing started".into(),
            ),
            AppError::AlreadyWritten => (
                StatusCode::CONFLICT,
                "already_written",
                "another message is already there".into(),
            ),
            AppError::RecoveryCodeChanged => (
                StatusCode::CONFLICT,
                "recovery_code_changed",
                "the recovery code was changed meanwhile".into(),
            ),
            AppError::RotationConflict => (
                StatusCode::CONFLICT,
                "rotation_conflict",
                "another device changed the account first".into(),
            ),
            AppError::DeviceDeclined => (
                StatusCode::CONFLICT,
                "device_declined",
                "this device's request was declined".into(),
            ),
            AppError::AlreadyApproved => (
                StatusCode::CONFLICT,
                "already_approved",
                "this device is already approved".into(),
            ),
            AppError::Recovering => (
                StatusCode::CONFLICT,
                "recovering",
                "this device signed in with the recovery code".into(),
            ),
            AppError::RequestChanged => (
                StatusCode::CONFLICT,
                "request_changed",
                "this device has asked again".into(),
            ),
            AppError::SignInDeclined => (
                StatusCode::UNAUTHORIZED,
                "device_declined",
                "this device's request was declined".into(),
            ),
            AppError::SignInRemoved => (
                StatusCode::UNAUTHORIZED,
                "device_removed",
                "this device was removed".into(),
            ),
            AppError::NotFound => (StatusCode::NOT_FOUND, "not_found", "not found".into()),
            AppError::RateLimited => (
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "too many requests".into(),
            ),
            AppError::Unavailable(m) => (StatusCode::SERVICE_UNAVAILABLE, "unavailable", m.clone()),
            AppError::Quota(_)
            | AppError::UpdateRequired(_)
            | AppError::CapabilityFloor(_)
            | AppError::CapabilityBlocked(_)
            | AppError::KeyEpochStale(_) => unreachable!("handled above"),
            AppError::Db(e) => {
                tracing::error!(error = %e, "database error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "internal error".into(),
                )
            }
            AppError::Internal(m) => {
                tracing::error!(detail = %m, "internal error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "internal error".into(),
                )
            }
        };
        (status, Json(json!({ "code": code, "message": message }))).into_response()
    }
}

fn capability_refusal(code: &str, message: &str, l: SyncCapabilityLevels) -> SyncCapabilityRefusal {
    SyncCapabilityRefusal {
        code: code.into(),
        message: message.into(),
        required_sync_capability: l.required_sync_capability,
        requested_sync_capability: l.requested_sync_capability,
    }
}
