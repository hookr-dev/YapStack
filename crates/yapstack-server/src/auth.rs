// SPDX-License-Identifier: AGPL-3.0-only
//! Auth endpoints per CRYPTO_SPEC §3.
//!
//! The server stores `verifier = Argon2id(auth_key, server_salt)` (§3.1) — never
//! `auth_key`, never the password, never any unwrapped key. Wrapped vault keys and
//! KDF salts are stored opaquely (inert without the password/recovery code) and
//! handed to bootstrapping devices. `tenant_id` is bound into JWTs at issuance and is
//! never request-supplied.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chrono::{Duration, Utc};
use serde_json::Value;
use uuid::Uuid;
use zeroize::Zeroizing;

// The auth request/response DTOs are the ONE shared definition in
// `yapstack-common` (SYNC_SPEC §3): the desktop client and this relay compile
// against the same shapes so the wire contract can never skew. The handler logic —
// second-hash verifier, decoy salt, two-round login, JWT rotation/reuse — is
// unchanged; only the DTO's home moved.
use yapstack_common::auth::{
    ChangePasswordRequest, LoginBeginRequest, LoginBeginResponse, LoginFinishRequest,
    LoginFinishResponse, RecoverRequest, RecoverResponse, RefreshRequest, SignupRequest,
    TokenResponse,
};
use yapstack_common::sync::KEY_ROTATION_CAPABILITY;

use crate::db;
use crate::error::AppError;
use crate::extract::{AuthTenant, ClientIp};
use crate::jwt::REFRESH_TTL_SECS;
use crate::state::AppState;
use crate::sync::capability;

// --------------------------------------------------------------------- helpers

pub(crate) fn b64_decode(field: &str, s: &str) -> Result<Vec<u8>, AppError> {
    B64.decode(s)
        .map_err(|_| AppError::BadRequest(format!("{field}: invalid base64")))
}

/// Constant-time byte comparison for the verifier check (no early-exit timing
/// oracle). Length mismatch returns false without leaking where.
pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(crate) fn gen_salt() -> [u8; 16] {
    let mut s = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut s);
    s
}

// --------------------------------------------------------------------- signup

/// `POST /auth/signup`
pub async fn signup(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<SignupRequest>,
) -> Result<Json<TokenResponse>, AppError> {
    // Per-network throttle keyed on the trustworthy client IP (nil workspace), applied before
    // any DB work so a signup flood can't churn the box. An IPv6 client counts as its /64, so
    // changing address within it doesn't give it a fresh budget.
    if !st
        .signup_ratelimit
        .check(Uuid::nil(), &crate::ratelimit::network_of(&ip))
    {
        return Err(AppError::RateLimited);
    }
    // Optional invite gate: when `YAPSTACK_SIGNUP_INVITE` is set, require a matching
    // `X-YapStack-Invite` header (constant-time compare). Unset ⇒ open (default).
    if let Some(expected) = st.signup_invite.as_deref() {
        let provided = headers
            .get("x-yapstack-invite")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if !ct_eq(provided.as_bytes(), expected.as_bytes()) {
            return Err(AppError::Unauthorized);
        }
    }

    // auth_key is secret key material (§2.3); hold it in memory that zeroizes on drop.
    let auth_key = Zeroizing::new(b64_decode("auth_key", &req.auth_key)?);
    // recovery_auth_key is likewise a second-hash INPUT (§6.2), not a stored secret;
    // zeroize it too and discard after computing the recovery verifier below.
    let recovery_auth_key =
        Zeroizing::new(b64_decode("recovery_auth_key", &req.recovery_auth_key)?);
    let salt_enc = b64_decode("salt_enc", &req.salt_enc)?;
    // Pin the client salt_enc length: real accounts store exactly 16 bytes, matching the
    // login/begin decoy salt, so a decoy can never be length-distinguished from a real one.
    if salt_enc.len() != 16 {
        return Err(AppError::BadRequest("salt_enc: expected 16 bytes".into()));
    }
    let wrapped_pw = b64_decode(
        "wrapped_vault_key_password",
        &req.wrapped_vault_key_password,
    )?;
    let wrapped_rec = b64_decode(
        "wrapped_vault_key_recovery",
        &req.wrapped_vault_key_recovery,
    )?;
    let signature = b64_decode("device_list.signature", &req.device_list.signature)?;
    let ed_pub = b64_decode("device_list.ed25519_pub", &req.device_list.ed25519_pub)?;

    // Server picks a fresh per-account server_salt and stores the SECOND hash (§3.1).
    // The Argon2id hash runs on the blocking pool under the concurrency semaphore
    // (see `AppState::server_verifier`); the spent `auth_key` moves in and zeroizes there.
    let server_salt = gen_salt();
    let verifier = st.server_verifier(auth_key, server_salt.to_vec()).await?;
    // The recovery code authenticates the SAME way (§6.2): an independent per-account
    // salt + second hash of the client-derived recovery auth key. Stored, then discarded
    // — the relay can verify a presented recovery code but never recover it or the code.
    let recovery_salt = gen_salt();
    let recovery_verifier = st
        .server_verifier(recovery_auth_key, recovery_salt.to_vec())
        .await?;

    let user_id = Uuid::new_v4();
    let workspace_id = Uuid::new_v4();

    // One RLS guard primitive for the whole crate. Setting it up front is a no-op for the
    // non-RLS `users`/`workspaces` inserts below and arms the tenant-scoped ones after them.
    let mut tx = db::begin_tenant_tx(&st.pool, workspace_id).await?;

    // Identity bootstrap tables (non-RLS). Unique(lower(email)) enforces one account.
    let inserted = sqlx::query(
        "INSERT INTO users (id, email, verifier, server_salt, salt_enc, \
         wrapped_vault_key_password, wrapped_vault_key_recovery, \
         recovery_salt, recovery_verifier) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         ON CONFLICT ((lower(email))) DO NOTHING",
    )
    .bind(user_id)
    .bind(&req.email)
    .bind(verifier.as_slice())
    .bind(server_salt.as_slice())
    .bind(&salt_enc)
    .bind(&wrapped_pw)
    .bind(&wrapped_rec)
    .bind(recovery_salt.as_slice())
    .bind(recovery_verifier.as_slice())
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(AppError::Conflict("email already registered".into()));
    }

    sqlx::query("INSERT INTO workspaces (id, name) VALUES ($1, $2)")
        .bind(workspace_id)
        .bind("")
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'owner')",
    )
    .bind(workspace_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;

    // `client_id` is a global PK. The workspace is brand new, so a row that is already there
    // belongs to another account: this install signed up before. Refuse it the way a second
    // sign-in is refused (SYNC_SPEC §6.1); dropping `tx` undoes the account rows above.
    let device = sqlx::query(
        "INSERT INTO devices (client_id, workspace_id, user_id, ed25519_pub, label, platform) \
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (client_id) DO NOTHING",
    )
    .bind(req.device_list.client_id)
    .bind(workspace_id)
    .bind(user_id)
    .bind(&ed_pub)
    .bind(&req.device_list.label)
    .bind(&req.device_list.platform)
    .execute(&mut *tx)
    .await?;
    if device.rows_affected() == 0 {
        return Err(AppError::Conflict(
            "client_id is already enrolled under a different account".into(),
        ));
    }

    sqlx::query(
        "INSERT INTO device_roster (workspace_id, device_list, signature, counter, vault_key_epoch) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(workspace_id)
    .bind(&req.device_list.device_list)
    .bind(&signature)
    .bind(req.device_list.counter)
    .bind(req.device_list.vault_key_epoch)
    .execute(&mut *tx)
    .await?;

    // No older app may join an account with a phone (CRYPTO_SPEC §16.6).
    if crate::devices::is_phone(&req.device_list.platform) {
        sqlx::query(
            "INSERT INTO tenant_sync_capability (workspace_id, required_sync_capability) \
             VALUES ($1, $2)",
        )
        .bind(workspace_id)
        .bind(KEY_ROTATION_CAPABILITY)
        .execute(&mut *tx)
        .await?;
    }

    let tokens = issue_pair(
        &st,
        &mut tx,
        user_id,
        workspace_id,
        Some(req.device_list.client_id),
    )
    .await?;

    tx.commit().await?;
    Ok(Json(tokens))
}

// ----------------------------------------------------------------- login begin

/// `POST /auth/login/begin` — round 1 of §3.2.
pub async fn login_begin(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(req): Json<LoginBeginRequest>,
) -> Result<Json<LoginBeginResponse>, AppError> {
    // Bounded on the per-network bucket of routes without a sign-in (it writes a nonce row
    // per call; an IPv6
    // client counts as its /64), and the stored email is length-capped (RFC 5321 maximum) so
    // an unauthenticated caller cannot grow `login_nonces` with megabyte strings. Applied
    // before any lookup — no oracle.
    if !st.anonymous_ratelimit.check(Uuid::nil(), &ip) {
        return Err(AppError::RateLimited);
    }
    if req.email.len() > 254 {
        return Err(AppError::BadRequest("email: too long".into()));
    }
    let row: Option<(Vec<u8>,)> =
        sqlx::query_as("SELECT salt_enc FROM users WHERE lower(email) = lower($1)")
            .bind(&req.email)
            .fetch_optional(&st.pool)
            .await?;

    let salt = match row {
        Some((salt_enc,)) => salt_enc,
        None => {
            // Decoy salt = HKDF(server_pepper, email) — deterministic per email, so a
            // probe cannot distinguish "unknown account" from "real salt".
            yapstack_crypto::hkdf::expand(
                st.config.server_pepper.as_bytes(),
                req.email.to_lowercase().as_bytes(),
                16,
            )
        }
    };
    // A10 proof-of-possession nonce: issued for known AND unknown emails alike (no
    // oracle), single-use, 5-minute validity, pruned after 10.
    let mut nonce = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut nonce);
    let _ = sqlx::query("DELETE FROM login_nonces WHERE issued_at < now() - interval '10 minutes'")
        .execute(&st.pool)
        .await;
    sqlx::query("INSERT INTO login_nonces (nonce, email_lower) VALUES ($1, $2)")
        .bind(nonce.as_slice())
        .bind(req.email.to_lowercase())
        .execute(&st.pool)
        .await?;
    Ok(Json(LoginBeginResponse {
        salt_enc: B64.encode(salt),
        nonce: Some(B64.encode(nonce)),
    }))
}

/// A decoded A10 proof of possession whose nonce has been spent.
struct LoginPop {
    client_id: Uuid,
    presented: [u8; 32],
    nonce: Vec<u8>,
    proof: [u8; 64],
}

/// Decode a login/recover request's A10 fields (all base64) and consume the nonce
/// (single-use, 5 min, bound to this email). `None` when any field is missing: the caller is
/// then device-less. Call this BEFORE opening the tenant transaction: the nonce is spent on
/// its own pool connection, and sign-ins that each hold one while waiting for another can
/// take the whole pool and stall. Any bad or spent nonce is a uniform 401.
async fn take_login_pop(
    pool: &sqlx::PgPool,
    email: &str,
    client_id: Option<Uuid>,
    presented_pub_b64: Option<&str>,
    nonce_b64: Option<&str>,
    proof_b64: Option<&str>,
) -> Result<Option<LoginPop>, AppError> {
    let (Some(client_id), Some(presented_pub_b64), Some(nonce_b64), Some(proof_b64)) =
        (client_id, presented_pub_b64, nonce_b64, proof_b64)
    else {
        return Ok(None);
    };
    let presented: [u8; 32] = b64_decode("ed25519_pub", presented_pub_b64)?
        .as_slice()
        .try_into()
        .map_err(|_| AppError::BadRequest("ed25519_pub: expected 32 bytes".into()))?;
    let nonce = B64.decode(nonce_b64).map_err(|_| AppError::Unauthorized)?;
    let proof: [u8; 64] = B64
        .decode(proof_b64)
        .map_err(|_| AppError::Unauthorized)?
        .try_into()
        .map_err(|_| AppError::Unauthorized)?;
    // Consume-as-check: exactly one fresh row for this nonce AND this email. Autocommitted,
    // so a proof that then fails still burns the nonce (single attempt, not single success).
    let consumed = sqlx::query(
        "DELETE FROM login_nonces WHERE nonce = $1 AND email_lower = $2 \
           AND issued_at > now() - interval '5 minutes'",
    )
    .bind(&nonce)
    .bind(email.to_lowercase())
    .execute(pool)
    .await?;
    if consumed.rows_affected() != 1 {
        return Err(AppError::Unauthorized);
    }
    Ok(Some(LoginPop {
        client_id,
        presented,
        nonce,
        proof,
    }))
}

/// A10 proof of possession. Verifies the device's signature over `login_pop_message` against
/// the STORED public key when a row for `client_id` exists in this tenant (identity
/// substitution fails even if the request presents a different key) or the presented key when
/// the device is new. Returns the public key on success. Any failure is a uniform 401.
async fn verify_login_pop(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    email: &str,
    pop: &LoginPop,
) -> Result<Vec<u8>, AppError> {
    let stored: Option<(Vec<u8>,)> = sqlx::query_as(
        "SELECT ed25519_pub FROM devices WHERE workspace_id = $1 AND client_id = $2",
    )
    .bind(workspace_id)
    .bind(pop.client_id)
    .fetch_optional(&mut **tx)
    .await?;
    let key: [u8; 32] = match stored {
        Some((k,)) => k
            .as_slice()
            .try_into()
            .map_err(|_| AppError::Unauthorized)?,
        None => pop.presented,
    };
    let message = yapstack_crypto::sign::login_pop_message(
        &pop.nonce,
        pop.client_id.as_bytes(),
        &pop.presented,
        &email.to_lowercase(),
    );
    yapstack_crypto::sign::verify_login_pop(&key, &message, &pop.proof)
        .map_err(|_| AppError::Unauthorized)?;
    Ok(key.to_vec())
}

// ---------------------------------------------------------------- login finish

#[derive(sqlx::FromRow)]
struct AuthRow {
    id: Uuid,
    workspace_id: Uuid,
    verifier: Vec<u8>,
    server_salt: Vec<u8>,
    salt_enc: Vec<u8>,
}

/// `POST /auth/login/finish` — round 2 of §3.2.
pub async fn login_finish(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<LoginFinishRequest>,
) -> Result<Json<LoginFinishResponse>, AppError> {
    // Per-IP throttle keyed on the trustworthy client IP (nil workspace), applied BEFORE
    // the user lookup so it is identical for known and unknown emails (no user-existence
    // oracle) and caps online verifier-guessing. An IPv6 client counts as its /64, so it
    // can't get a fresh budget for more guesses by changing address.
    if !st
        .login_ratelimit
        .check(Uuid::nil(), &crate::ratelimit::network_of(&ip))
    {
        return Err(AppError::RateLimited);
    }

    // Secret key material (§2.3): zeroize on drop rather than leaving it in a plain Vec.
    let auth_key = Zeroizing::new(b64_decode("auth_key", &req.auth_key)?);

    // Login is PRE-tenant: no app.tenant_id context exists yet, so the FORCE-RLS
    // `workspace_members` cannot be read directly under the non-owner serving role.
    // Resolve the (user, workspace) mapping via the SECURITY DEFINER lookup, then read
    // the non-RLS `users` columns. `yapstack_lookup_login` returns a row set (v1: one
    // workspace per user), so `fetch_optional` takes the single expected row.
    let row: Option<AuthRow> = sqlx::query_as(
        "SELECT u.id, l.workspace_id, u.verifier, u.server_salt, u.salt_enc \
         FROM yapstack_lookup_login($1) l JOIN users u ON u.id = l.user_id",
    )
    .bind(&req.email)
    .fetch_optional(&st.pool)
    .await?;

    // Uniform failure for unknown user AND bad verifier (no oracle). We still compute
    // a verifier against a dummy salt on the unknown path to reduce timing skew.
    let Some(row) = row else {
        let _ = st.server_verifier(auth_key, gen_salt().to_vec()).await;
        return Err(AppError::Unauthorized);
    };

    let computed = st
        .server_verifier(auth_key, row.server_salt.clone())
        .await?;
    if !ct_eq(&computed, &row.verifier) {
        return Err(AppError::Unauthorized);
    }

    let pop = take_login_pop(
        &st.pool,
        &req.email,
        req.client_id,
        req.ed25519_pub.as_deref(),
        req.nonce.as_deref(),
        req.proof.as_deref(),
    )
    .await?;

    let mut tx = db::begin_tenant_tx(&st.pool, row.workspace_id).await?;

    // A password change may have committed since the verifier was read. The lock makes one
    // still in progress finish first, or wait and then revoke the tokens issued below. A
    // rotation takes the same lock, so the wrap, the list and the keyring belong to one key.
    let (current_verifier, wrapped_vault_key_password): (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT verifier, wrapped_vault_key_password FROM users WHERE id = $1 FOR SHARE",
    )
    .bind(row.id)
    .fetch_one(&mut *tx)
    .await?;
    if current_verifier != row.verifier {
        return Err(AppError::Unauthorized);
    }
    // Before a device or a sign-in is made.
    capability::require_level(&mut tx, row.workspace_id, &headers).await?;

    // Fetch the signed roster + its signature for bootstrap (§7.5 step 2).
    let list = ServedList::from(fetch_roster(&mut tx, row.workspace_id).await?);

    // Enroll-as-PENDING (§7.5 step 1): a NEW device that presents an Ed25519 pubkey and
    // is not already in the devices table is inserted PENDING — authenticated to the
    // account but NOT yet a signed-roster sync peer. No auto-promotion; ON CONFLICT DO
    // NOTHING never demotes an already-active/pending device. The roster (the crypto
    // source of truth) is untouched here — promotion happens only via PUT /devices/roster.
    // A10: a device identity is honoured ONLY with a valid proof of possession. A request
    // that names a device without one (an older client) is treated as device-less: no
    // enrolment, tokens without `client_id`, refused by every write gate.
    let mut bound_client: Option<Uuid> = None;
    if let Some(pop) = pop {
        let ed_pub = verify_login_pop(&mut tx, row.workspace_id, &req.email, &pop).await?;
        bound_client = Some(pop.client_id);
        // A REVOKED device (removed by another device, §15.D) that signs in again with the
        // password re-enrols PENDING under the same identity and must be approved anew;
        // every other existing row (pending/active) is left exactly as it is. The same goes
        // for a DECLINED device asking again; the database clears `declined_at` (0016).
        add_waiting_device(
            &mut tx,
            (pop.client_id, row.workspace_id, row.id),
            &ed_pub,
            req.label.as_deref(),
            req.platform.as_deref(),
        )
        .await?;
        let touched = sqlx::query(
            "UPDATE devices \
             SET status = CASE WHEN status = 'revoked' THEN 'pending' ELSE status END \
             WHERE client_id = $1 AND workspace_id = $2 AND user_id = $3",
        )
        .bind(pop.client_id)
        .bind(row.workspace_id)
        .bind(row.id)
        .execute(&mut *tx)
        .await?;
        // `client_id` is a global PK: a row under ANOTHER account is refused, never bound.
        if touched.rows_affected() != 1 {
            return Err(AppError::Conflict(
                "client_id is already enrolled under a different account".into(),
            ));
        }
    }

    let tokens = issue_pair(&st, &mut tx, row.id, row.workspace_id, bound_client).await?;
    tx.commit().await?;

    Ok(Json(LoginFinishResponse {
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        tenant_id: row.workspace_id,
        salt_enc: B64.encode(&row.salt_enc),
        wrapped_vault_key_password: B64.encode(&wrapped_vault_key_password),
        device_list: list.device_list,
        signature: list.signature,
        wrapped_keyring: list.wrapped_keyring,
    }))
}

/// Give a device that the relay doesn't know a `pending` row. A row that exists stays as it
/// is, in whichever account. Not `ON CONFLICT DO UPDATE`: where row-level security hides
/// another account's row, that is an error instead of a row that wasn't touched.
async fn add_waiting_device(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    (client_id, workspace_id, user_id): (Uuid, Uuid, Uuid),
    public_key: &[u8],
    label: Option<&str>,
    platform: Option<&str>,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO devices \
         (client_id, workspace_id, user_id, ed25519_pub, label, platform, status) \
         VALUES ($1, $2, $3, $4, $5, $6, 'pending') ON CONFLICT (client_id) DO NOTHING",
    )
    .bind(client_id)
    .bind(workspace_id)
    .bind(user_id)
    .bind(public_key)
    .bind(label.unwrap_or_default())
    .bind(platform.unwrap_or_default())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The stored device list, with what a rotation writes beside it.
#[derive(sqlx::FromRow)]
pub(crate) struct StoredList {
    pub device_list: Value,
    pub signature: Vec<u8>,
    pub vault_key_epoch: i64,
    pub wrapped_keyring: Option<Vec<u8>>,
}

/// The one definition of the roster read. Borrows the CALLER's tenant transaction — login
/// and recover each already open one, so the roster costs no extra pool checkout.
pub(crate) async fn fetch_roster(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
) -> Result<Option<StoredList>, AppError> {
    let list = sqlx::query_as(
        "SELECT device_list, signature, vault_key_epoch, wrapped_keyring \
         FROM device_roster WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(list)
}

/// [`StoredList`] as a sign-in answers it.
#[derive(Default)]
struct ServedList {
    device_list: Option<Value>,
    signature: Option<String>,
    wrapped_keyring: Option<String>,
}

impl From<Option<StoredList>> for ServedList {
    fn from(list: Option<StoredList>) -> Self {
        list.map_or_else(Self::default, |l| Self {
            device_list: Some(l.device_list),
            signature: Some(B64.encode(l.signature)),
            wrapped_keyring: l.wrapped_keyring.map(|k| B64.encode(k)),
        })
    }
}

// --------------------------------------------------------------------- recover

#[derive(sqlx::FromRow)]
struct RecoverRow {
    id: Uuid,
    workspace_id: Uuid,
    recovery_salt: Option<Vec<u8>>,
    recovery_verifier: Option<Vec<u8>>,
    salt_enc: Vec<u8>,
}

/// `POST /auth/recover` — authenticate with the recovery code (§6.2) and serve
/// `wrapped_vault_key_recovery` (the blob the relay stores at signup but NEVER serves on
/// the login path). Recovery auth is the SAME second-hash/constant-time check as the
/// password verifier (§3.1): no recovery/account-existence oracle. Per-IP rate limited.
pub async fn recover(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<RecoverRequest>,
) -> Result<Json<RecoverResponse>, AppError> {
    // Defense-in-depth throttle on recovery attempts (recovery codes are 160-bit and not
    // brute-forceable, but rate-limit anyway). A stable per-network bucket (nil workspace),
    // an IPv6 client counting as its /64.
    if !st
        .anonymous_ratelimit
        .check(Uuid::nil(), &crate::ratelimit::network_of(&ip))
    {
        return Err(AppError::RateLimited);
    }

    let recovery_auth_key =
        Zeroizing::new(b64_decode("recovery_auth_key", &req.recovery_auth_key)?);

    // Same pre-tenant resolution as login/finish: the SECURITY DEFINER lookup bridges
    // the FORCE-RLS `workspace_members` before a tenant context exists (row set; v1
    // single workspace per user), then the non-RLS `users` columns are read.
    let row: Option<RecoverRow> = sqlx::query_as(
        "SELECT u.id, l.workspace_id, u.recovery_salt, u.recovery_verifier, u.salt_enc \
         FROM yapstack_lookup_login($1) l JOIN users u ON u.id = l.user_id",
    )
    .bind(&req.email)
    .fetch_optional(&st.pool)
    .await?;

    // Uniform failure for unknown user AND bad recovery code (no oracle), computing a
    // dummy hash on every reject path to flatten timing.
    let Some(row) = row else {
        let _ = st
            .server_verifier(recovery_auth_key, gen_salt().to_vec())
            .await;
        return Err(AppError::Unauthorized);
    };
    let (Some(rec_salt), Some(rec_verifier)) = (row.recovery_salt, row.recovery_verifier) else {
        let _ = st
            .server_verifier(recovery_auth_key, gen_salt().to_vec())
            .await;
        return Err(AppError::Unauthorized);
    };

    let computed = st.server_verifier(recovery_auth_key, rec_salt).await?;
    if !ct_eq(&computed, &rec_verifier) {
        return Err(AppError::Unauthorized);
    }

    let pop = take_login_pop(
        &st.pool,
        &req.email,
        req.client_id,
        req.ed25519_pub.as_deref(),
        req.nonce.as_deref(),
        req.proof.as_deref(),
    )
    .await?;

    let mut tx = db::begin_tenant_tx(&st.pool, row.workspace_id).await?;
    // First, as at sign-in, and FOR UPDATE: recovery deletes the account's pairing permissions,
    // and an enrolment or a paired sign-in that holds this row FOR SHARE must finish first or
    // see them gone (CRYPTO_SPEC §15.8). Adding the sign-in below needs this row as well, and by
    // then the device row is locked, which a password change on this device may be waiting for.
    //
    // The verifier is checked again under the lock, as at sign-in, and the wrap is read with it:
    // the code may have been replaced since the first read, and then the old one no longer counts
    // (CRYPTO_SPEC §16.7).
    let (current_verifier, wrapped_vault_key_recovery): (Option<Vec<u8>>, Vec<u8>) =
        sqlx::query_as(
            "SELECT recovery_verifier, wrapped_vault_key_recovery FROM users \
             WHERE id = $1 FOR UPDATE",
        )
        .bind(row.id)
        .fetch_one(&mut *tx)
        .await?;
    if current_verifier.as_ref() != Some(&rec_verifier) {
        return Err(AppError::Unauthorized);
    }

    // Before a device, a sign-in or a grant is made.
    capability::require_level(&mut tx, row.workspace_id, &headers).await?;

    // Authenticated. Serve the recovery-wrapped vault key + roster for the client to
    // unwrap locally and re-establish. The relay never unwraps it (no vault key).
    let list = ServedList::from(fetch_roster(&mut tx, row.workspace_id).await?);

    // A7 recovery re-bootstrap: a recovering device that presents its identity is enrolled
    // like a password login (PENDING, never demoting an existing row) AND receives a
    // one-shot, time-boxed `recovery_grant_at` — the recovery code proved it holds the
    // vault key, so it may author the next roster itself even when no active device is
    // left to approve it (`devices::put_roster`). An already-active device keeps its
    // status; a device that was pending (password login, never approved) gains the grant
    // and can self-approve. A REVOKED device (removed by another device, §15.D) is
    // re-enrolled PENDING but gets NO grant: the account demonstrably has an approver,
    // so the lost-only-device rationale does not apply and re-admission goes through
    // approval. A DECLINED device (§15.10) does get the grant: anyone at an unlocked device
    // can decline, and that must not keep out the holder of the code. `client_id` is a
    // GLOBAL primary key, so the conflict arm is scoped to this account (RLS is the second
    // line, not the only one): a `client_id` enrolled under another account is refused
    // rather than armed.
    let mut bound_client: Option<Uuid> = None;
    if let Some(pop) = pop {
        // A10: the recovering device proves it holds its key (against the stored key if
        // it is already enrolled), else it is treated as device-less like an old client.
        let ed_pub = verify_login_pop(&mut tx, row.workspace_id, &req.email, &pop).await?;
        bound_client = Some(pop.client_id);
        add_waiting_device(
            &mut tx,
            (pop.client_id, row.workspace_id, row.id),
            &ed_pub,
            req.label.as_deref(),
            req.platform.as_deref(),
        )
        .await?;
        let armed = sqlx::query(
            "UPDATE devices \
             SET status = CASE WHEN status = 'revoked' THEN 'pending' ELSE status END, \
                 recovery_grant_at = CASE WHEN status = 'revoked' AND declined_at IS NULL \
                                          THEN NULL ELSE now() END, \
                 recovered_at = now() \
             WHERE client_id = $1 AND workspace_id = $2 AND user_id = $3",
        )
        .bind(pop.client_id)
        .bind(row.workspace_id)
        .bind(row.id)
        .execute(&mut *tx)
        .await?;
        if armed.rows_affected() != 1 {
            return Err(AppError::Conflict(
                "client_id is already enrolled under a different account".into(),
            ));
        }
    }

    crate::pair::end_all(&mut tx, row.workspace_id).await?;
    let tokens = issue_pair(&st, &mut tx, row.id, row.workspace_id, bound_client).await?;
    tx.commit().await?;

    Ok(Json(RecoverResponse {
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        tenant_id: row.workspace_id,
        salt_enc: B64.encode(&row.salt_enc),
        wrapped_vault_key_recovery: B64.encode(&wrapped_vault_key_recovery),
        device_list: list.device_list,
        signature: list.signature,
        wrapped_keyring: list.wrapped_keyring,
    }))
}

// ------------------------------------------------------------- change password

/// `PUT /auth/password` — CRYPTO_SPEC §4.3 as amended by A9: the account's `salt_enc` is
/// RETAINED; the relay atomically replaces the password verifier (fresh `server_salt`) and
/// the password wrap of the vault key. Nothing else changes: the recovery wrap, the
/// roster, other devices' sessions. Authorization: an ACTIVE caller device that either
/// re-authenticates with its current `auth_key` or recovered with the recovery code in the
/// last 15 minutes (`devices.recovered_at`). Throttled per (tenant, IP) on the
/// authenticated bucket (it runs Argon2, but the caller already holds a valid token, so
/// the unauthenticated login bucket's tighter budget would only punish legitimate use).
pub async fn change_password(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
    Json(req): Json<ChangePasswordRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    if !st.ratelimit.check(auth.tenant_id, &ip) {
        return Err(AppError::RateLimited);
    }
    let new_auth_key = Zeroizing::new(b64_decode("auth_key", &req.auth_key)?);
    let new_wrap = b64_decode(
        "wrapped_vault_key_password",
        &req.wrapped_vault_key_password,
    )?;
    // Shape checks so a buggy client cannot brick password login with truncated material:
    // `auth_key` is a 32-byte HKDF output (§2.3); the wrap is a committing envelope of a
    // 32-byte key = 1 + 32 + 24 + 32 + 16 bytes (§1.3/§4.2).
    if new_auth_key.len() != 32 {
        return Err(AppError::BadRequest("auth_key: expected 32 bytes".into()));
    }
    if new_wrap.len() != 105 {
        return Err(AppError::BadRequest(
            "wrapped_vault_key_password: expected a 105-byte committing envelope".into(),
        ));
    }
    let current = req
        .current_auth_key
        .as_deref()
        .map(|s| b64_decode("current_auth_key", s).map(Zeroizing::new))
        .transpose()?;

    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    // The user row is looked up by the token's `sub` (server-validated), never by email,
    // and LOCKED so two concurrent changes serialise on the verifier they check against.
    let row: Option<(Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT verifier, server_salt FROM users WHERE id = $1 FOR UPDATE")
            .bind(auth.user_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((verifier, server_salt)) = row else {
        return Err(AppError::Unauthorized);
    };
    // Checked only now, and locked until commit, so a removal either waits for this change or
    // is seen by it. User, device, then the tokens below: the order every sign-in uses.
    crate::devices::require_active_caller_locked(&mut tx, auth.tenant_id, auth.client_id).await?;
    // A token whose sign-in has ended must not end everyone else's, a newer one included.
    // One from an older relay names no sign-in and is let through, as before.
    if auth.sign_in.is_some() {
        require_live_sign_in(&mut tx, &auth).await?;
    }
    // Under the user row lock, which a rotation takes too: a device that is behind must not put
    // its old key back into the wrap (CRYPTO_SPEC §16.6).
    let epoch = crate::rotation::stored_epoch(&mut tx, auth.tenant_id).await?;
    if req.vault_key_epoch != epoch {
        return Err(AppError::KeyEpochStale(epoch));
    }

    match current {
        // Re-authentication: the presented current key must verify (constant time).
        Some(cur) => {
            let computed = st.server_verifier(cur, server_salt).await?;
            if !ct_eq(&computed, &verifier) {
                return Err(AppError::Unauthorized);
            }
        }
        // Forgotten password: only a device that recovered with the code just now may
        // skip re-authentication. The consume IS the check — one UPDATE that clears the
        // stamp only while it is fresh — so the waiver is single-use even under two
        // concurrent keyless calls (the second finds it already cleared).
        None => {
            let consumed = sqlx::query(
                "UPDATE devices SET recovered_at = NULL \
                 WHERE workspace_id = $1 AND client_id = $2 \
                   AND recovered_at IS NOT NULL \
                   AND recovered_at > now() - interval '15 minutes'",
            )
            .bind(auth.tenant_id)
            .bind(auth.client_id)
            .execute(&mut *tx)
            .await?;
            if consumed.rows_affected() != 1 {
                return Err(AppError::Unauthorized);
            }
        }
    }

    // New second hash under a FRESH server salt; the new auth key is discarded after.
    let new_server_salt = gen_salt();
    let new_verifier = st
        .server_verifier(new_auth_key, new_server_salt.to_vec())
        .await?;
    sqlx::query(
        "UPDATE users SET verifier = $2, server_salt = $3, wrapped_vault_key_password = $4 \
         WHERE id = $1",
    )
    .bind(auth.user_id)
    .bind(new_verifier.as_slice())
    .bind(new_server_salt.as_slice())
    .bind(&new_wrap)
    .execute(&mut *tx)
    .await?;
    // A password change is the lever against a device enrolled with the OLD password
    // (removal, SYNC_SPEC §15.D, evicts one known device; a rotation, CRYPTO_SPEC §16.3, leaves
    // the password as it is): revoke
    // every OTHER device's refresh families so they must sign in again — with the new
    // password. Devices that already unwrapped the vault key keep what they hold (E2E
    // cannot take that back); what they lose is continued relay access. Only the sign-in
    // that made the change is kept, so it does not sign this device out; the same device's
    // other sign-ins end too. A token from an older relay names no sign-in, and then all of
    // the calling device's are kept, as before. A re-authenticated caller's own waiver is
    // also cleared (a stale stamp never outlives a change).
    sqlx::query(
        "UPDATE refresh_tokens SET revoked = true \
         WHERE workspace_id = $1 AND NOT revoked \
           AND (client_id IS DISTINCT FROM $2 OR family_id <> COALESCE($3, family_id))",
    )
    .bind(auth.tenant_id)
    .bind(auth.client_id)
    .bind(auth.sign_in)
    .execute(&mut *tx)
    .await?;
    // Every pairing permission of the account ends with them, so an enrolment sent before the
    // change is refused after it. After the tokens, the order sign-out and reuse detection use.
    crate::pair::end_all(&mut tx, auth.tenant_id).await?;
    sqlx::query(
        "UPDATE devices SET recovered_at = NULL \
         WHERE workspace_id = $1 AND client_id = $2 AND recovered_at IS NOT NULL",
    )
    .bind(auth.tenant_id)
    .bind(auth.client_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({ "status": "ok" })))
}

// --------------------------------------------------------------------- refresh

/// `POST /auth/refresh` — rotation + reuse detection, per-device families
/// (SYNC_SPEC §5.8, §9.3). `tenant` comes from the validated token, never the request.
///
/// A renewal whose reply was lost can be asked for again with the same token, until the token
/// it returned is renewed. Every other second use of a token ends the sign-in.
pub async fn refresh(
    State(st): State<AppState>,
    Json(req): Json<RefreshRequest>,
) -> Result<Json<TokenResponse>, AppError> {
    let claims = st
        .jwt
        .verify_refresh(&req.refresh_token)
        .map_err(|_| AppError::Unauthorized)?;

    let mut tx = db::begin_tenant_tx(&st.pool, claims.tenant).await?;

    // A password change locks the user row, and a removal the device row, before revoking
    // tokens. Taking both first means either the revocation is already visible below, or it
    // waits for this rotation and revokes the new token too. Always user, device, token.
    // The user row before the token row also keeps a renewal from deadlocking with a password
    // change, which holds the user row FOR UPDATE and then revokes tokens.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR SHARE")
        .bind(claims.sub)
        .execute(&mut *tx)
        .await?;
    let device: Option<(String, bool)> = sqlx::query_as(
        "SELECT status, declined_at IS NOT NULL FROM devices \
         WHERE workspace_id = $1 AND client_id = $2 FOR SHARE",
    )
    .bind(claims.tenant)
    .bind(claims.client_id)
    .fetch_optional(&mut *tx)
    .await?;
    match device {
        // Say why, for a device that was asleep when its request was declined or it was
        // removed.
        Some((_, true)) => return Err(AppError::SignInDeclined),
        Some((s, _)) if s == "revoked" => return Err(AppError::SignInRemoved),
        _ => {}
    }

    lock_sign_in(&mut tx, claims.family).await?;
    // FOR UPDATE serializes concurrent uses of the SAME token: the row lock is held to commit,
    // so the second one sees what the first did and can't start a second chain.
    #[derive(sqlx::FromRow)]
    struct Presented {
        family_id: Uuid,
        revoked: bool,
        rotated: bool,
        replaced_by: Option<Uuid>,
        reissued: bool,
    }
    let presented: Option<Presented> = sqlx::query_as(
        "SELECT family_id, revoked, rotated_at IS NOT NULL AS rotated, replaced_by, reissued \
         FROM refresh_tokens WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
    )
    .bind(claims.jti)
    .bind(claims.tenant)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(presented) = presented else {
        return Err(AppError::Unauthorized);
    };
    let family_id = presented.family_id;

    let (jti, expires_at) = if presented.revoked || presented.rotated {
        // The reply to this renewal may have been lost, so the token it was exchanged for is
        // handed out again, as long as that one hasn't been renewed itself. It may have two
        // holders from here on: `reissued` takes this second chance away from its own renewal,
        // so the later of the two to renew always ends the sign-in. One statement, because the
        // successor could be renewed at the same moment.
        let again: Option<(Uuid, chrono::DateTime<Utc>)> =
            if !presented.revoked && !presented.reissued {
                sqlx::query_as(
                    "UPDATE refresh_tokens SET reissued = true \
                 WHERE id = $1 AND workspace_id = $2 AND family_id = $3 \
                   AND rotated_at IS NULL AND NOT revoked \
                 RETURNING id, expires_at",
                )
                .bind(presented.replaced_by)
                .bind(claims.tenant)
                .bind(family_id)
                .fetch_optional(&mut *tx)
                .await?
            } else {
                None
            };
        let Some(again) = again else {
            // REUSE DETECTION: any other second use of a token means that someone else may
            // hold this sign-in, so all of it ends.
            sqlx::query("UPDATE refresh_tokens SET revoked = true WHERE family_id = $1")
                .bind(family_id)
                .execute(&mut *tx)
                .await?;
            crate::pair::end_open_of_ended_sign_ins(&mut tx, claims.tenant).await?;
            tx.commit().await?;
            return Err(AppError::Unauthorized);
        };
        again
    } else {
        let new_jti = Uuid::new_v4();
        // Rotate: mark the presented token spent, chained to its replacement.
        sqlx::query("UPDATE refresh_tokens SET rotated_at = now(), replaced_by = $1 WHERE id = $2")
            .bind(new_jti)
            .bind(claims.jti)
            .execute(&mut *tx)
            .await?;
        let expires_at = Utc::now() + Duration::seconds(REFRESH_TTL_SECS);
        sqlx::query(
            "INSERT INTO refresh_tokens \
                 (id, workspace_id, user_id, client_id, family_id, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(new_jti)
        .bind(claims.tenant)
        .bind(claims.sub)
        .bind(claims.client_id)
        .bind(family_id)
        .bind(expires_at)
        .execute(&mut *tx)
        .await?;
        (new_jti, expires_at)
    };

    // Dated from the stored expiry, so a retry gets the very same two tokens, however late. An
    // access token that has run out by then is still not replaced: the app renews once more, and
    // that is what tells two holders apart.
    let issued = expires_at.timestamp() - REFRESH_TTL_SECS;
    let access = st
        .jwt
        .issue_access_at(
            issued,
            claims.sub,
            claims.tenant,
            claims.client_id,
            family_id,
        )
        .map_err(|e| AppError::Internal(format!("jwt: {e}")))?;
    let refresh_token = st
        .jwt
        .issue_refresh_at(
            issued,
            claims.sub,
            claims.tenant,
            claims.client_id,
            family_id,
            jti,
        )
        .map_err(|e| AppError::Internal(format!("jwt: {e}")))?;

    tx.commit().await?;
    Ok(Json(TokenResponse {
        access_token: access,
        refresh_token,
        tenant_id: claims.tenant,
    }))
}

/// One renewal or sign-out of a sign-in at a time. Each first locks the token it was shown and
/// may then change the sign-in's others, so two that were shown different tokens would wait for
/// each other. Taken after the user and device rows, before any token row, until commit.
async fn lock_sign_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    family: Uuid,
) -> Result<(), AppError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))")
        .bind(family)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

// -------------------------------------------------------------------- sign out

/// `POST /auth/sign-out` — a device ends its own sign-ins. The refresh token is enough, so it
/// also works after the access token has run out. The device stays on the account and on the
/// signed list, and can sign in again as itself.
///
/// This ends the sign-in the token belongs to and this device's older ones, not a newer one:
/// a request that was held up until the person had signed in again must not undo that.
///
/// The answer is always the same. A token that means nothing here has nothing to end, and a
/// lost reply can be retried. An access token already issued runs out by itself, within 15
/// minutes.
pub async fn sign_out(
    State(st): State<AppState>,
    Json(req): Json<RefreshRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let done = Json(serde_json::json!({ "status": "ok" }));
    let Ok(claims) = st.jwt.verify_refresh(&req.refresh_token) else {
        return Ok(done);
    };
    let mut tx = db::begin_tenant_tx(&st.pool, claims.tenant).await?;
    // User, device, tokens: the order the other sign-in routes use.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR SHARE")
        .bind(claims.sub)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "SELECT 1 FROM devices WHERE workspace_id = $1 AND client_id = $2 FOR NO KEY UPDATE",
    )
    .bind(claims.tenant)
    .bind(claims.client_id)
    .execute(&mut *tx)
    .await?;
    lock_sign_in(&mut tx, claims.family).await?;
    // Waits for a renewal of this token that is running, so that the update below also sees
    // the token it issued.
    let issued_at: Option<chrono::DateTime<Utc>> = sqlx::query_scalar(
        "SELECT issued_at FROM refresh_tokens WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
    )
    .bind(claims.jti)
    .bind(claims.tenant)
    .fetch_optional(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE refresh_tokens SET revoked = true \
         WHERE workspace_id = $1 AND NOT revoked \
           AND (family_id = $2 OR (client_id = $3 AND issued_at <= $4))",
    )
    .bind(claims.tenant)
    .bind(claims.family)
    .bind(claims.client_id)
    .bind(issued_at)
    .execute(&mut *tx)
    .await?;
    crate::pair::end_open_of_ended_sign_ins(&mut tx, claims.tenant).await?;
    tx.commit().await?;
    Ok(done)
}

/// Refuses an access token whose sign-in has ended: signed out, ended by a password change,
/// or older than 30 days. Until it expires such a token still reads and syncs like any other,
/// so only routes that must not outlast the sign-in call this. A token without a sign-in id
/// (issued by an older relay) is refused here too; the app renews it and tries again.
///
/// # Errors
/// [`AppError::Unauthorized`] when the sign-in isn't live.
pub async fn require_live_sign_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    auth: &AuthTenant,
) -> Result<(), AppError> {
    let sign_in = auth.sign_in.ok_or(AppError::Unauthorized)?;
    let (live,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM refresh_tokens \
                        WHERE workspace_id = $1 AND family_id = $2 AND NOT revoked \
                          AND rotated_at IS NULL AND expires_at > now())",
    )
    .bind(auth.tenant_id)
    .bind(sign_in)
    .fetch_one(&mut **tx)
    .await?;
    if live {
        Ok(())
    } else {
        Err(AppError::Unauthorized)
    }
}

/// Issue an access+refresh pair and persist the refresh row (new family per login).
pub(crate) async fn issue_pair(
    st: &AppState,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
    workspace_id: Uuid,
    client_id: Option<Uuid>,
) -> Result<TokenResponse, AppError> {
    let family_id = Uuid::new_v4();
    let jti = Uuid::new_v4();
    let expires_at = Utc::now() + Duration::seconds(REFRESH_TTL_SECS);

    sqlx::query(
        "INSERT INTO refresh_tokens (id, workspace_id, user_id, client_id, family_id, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(jti)
    .bind(workspace_id)
    .bind(user_id)
    .bind(client_id)
    .bind(family_id)
    .bind(expires_at)
    .execute(&mut **tx)
    .await?;

    let access = st
        .jwt
        .issue_access(user_id, workspace_id, client_id, family_id)
        .map_err(|e| AppError::Internal(format!("jwt: {e}")))?;
    let refresh_token = st
        .jwt
        .issue_refresh(user_id, workspace_id, client_id, family_id, jti)
        .map_err(|e| AppError::Internal(format!("jwt: {e}")))?;

    Ok(TokenResponse {
        access_token: access,
        refresh_token,
        tenant_id: workspace_id,
    })
}

#[cfg(test)]
mod tests {
    use super::ct_eq;

    #[test]
    fn ct_eq_matches_semantics() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
        assert!(ct_eq(b"", b""));
    }
}
