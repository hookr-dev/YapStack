// SPDX-License-Identifier: AGPL-3.0-only
//! Audio E2E blobs (SYNC_SPEC §7, CRYPTO_SPEC §1.5; audio round-trip tranche D6/D8). The relay presigns
//! direct-to-object-storage uploads/downloads and tracks a dedup REFCOUNT; it never sees
//! plaintext, never re-hashes, and no blob bytes flow through it. Presigned URLs are bearer
//! capabilities and are NEVER logged.
//!
//! Dedup is WITHIN a tenant on the CIPHERTEXT hash. Blobs are addressed by the
//! `session_audio_parts` row UUID (`part_id`, D6), because the CRR rebuild strips
//! `UNIQUE(session_id, part_index)` — so `(session_id, part_index)` can collide across
//! devices, but a CSPRNG UUIDv4 row id cannot. `session_id` is kept as blob metadata.
//!
//! ## Replacing a part's recording
//! The client seals afresh on every attempt, so a retried upload arrives under a new hash and
//! there is no call to say its PUT finished. A part that already has a blob therefore keeps
//! serving it (`audio_objects.ciphertext_sha256`) while the new one waits in
//! `pending_sha256`. Whoever next looks at the part (a GET, another presign, or the GC
//! sweep) checks storage and, once the object is there, switches over and releases the old
//! blob ([`settle_pending`]).
//!
//! ## Refcount invariant (D8, MAPPING-COUNT)
//! `refcount` = the number of `audio_objects` references to a hash, served or pending. Every
//! change happens under the part's row lock, so racing requests for one part each see the
//! mapping the other left. It is INDEPENDENT of whether the object bytes exist in storage. A
//! same-part idempotent retry never double-counts.
//!
//! ## Existence-checked presign (D8)
//! The presign row + choke metering are committed BEFORE any bytes land. If the direct PUT
//! then dies, a naive retry would dedup-hit and report `already_exists` with no
//! `upload_url` — the client marks the upload done and the object never exists (silent
//! loss). We therefore add a **metadata-only HEAD** against object storage: it gates ONLY
//! the `already_exists` vs. fresh-`upload_url` decision. Object present → `already_exists`;
//! object absent (row committed but PUT died) → a fresh `upload_url`. Uncertainty (a HEAD
//! error) errs toward re-upload — never a phantom `done`. The HEAD is metadata-only; the
//! relay still never sees blob bytes or plaintext. Choke metering stays FIRST-PRESIGN-ONLY:
//! a D8 re-presign never re-meters (the bytes were reserved when the blob row was created).

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;
use yapstack_common::sync::PresignResponse;

use crate::choke;
use crate::config::StorageConfig;
use crate::db;
use crate::error::AppError;
use crate::extract::AuthTenant;
use crate::state::{storage_cfg, AppState};
use crate::storage;

#[derive(Debug, Deserialize)]
pub struct PresignQuery {
    /// SHA-256 of the CIPHERTEXT (the whole `audio_blob`), 64 lowercase hex chars.
    pub sha256: String,
    /// Client-declared ciphertext length. PINNED in the presigned policy, so a mismatched
    /// upload is rejected by object storage — the relay never trusts it.
    pub size: u64,
    /// The `session_audio_parts` row UUID this blob belongs to (blob ADDRESS, D6).
    /// Simple-format (32-hex, no dashes) is accepted.
    pub part_id: Uuid,
    /// The session this part belongs to — stored as metadata for future per-session
    /// listing; NOT part of the address.
    pub session_id: Uuid,
}

/// Add one mapping reference to a blob (D8 MAPPING-COUNT). The single definition of the
/// increment: refcount goes UP → `released_at` is cleared, so a blob that had dipped to
/// <= 0 is no longer GC-eligible.
async fn add_ref(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    hash: &[u8],
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE audio_blobs SET refcount = refcount + 1, released_at = NULL \
         WHERE workspace_id = $1 AND ciphertext_sha256 = $2",
    )
    .bind(tenant)
    .bind(hash)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Drop one mapping reference. `released_at` (GC) is stamped exactly on the TRANSITION to
/// refcount <= 0 (`refcount - 1 <= 0` against the OLD value, only when not already released).
/// A blob that stays referenced keeps `released_at` NULL and is never GC-eligible.
async fn drop_ref(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    hash: &[u8],
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE audio_blobs \
         SET refcount = GREATEST(0, refcount - 1), \
             released_at = CASE WHEN refcount - 1 <= 0 AND released_at IS NULL \
                                THEN now() ELSE released_at END \
         WHERE workspace_id = $1 AND ciphertext_sha256 = $2",
    )
    .bind(tenant)
    .bind(hash)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Check whether a part's `pending` replacement has been uploaded and, if so, serve it from
/// now on and release the blob it replaces. `Ok(false)` means storage says it isn't there.
/// Opens its own transaction only after the network check.
///
/// # Errors
/// Storage could not be asked (nothing changes), or a DB error.
pub(crate) async fn settle_pending(
    pool: &PgPool,
    cfg: &StorageConfig,
    tenant: Uuid,
    part_id: Uuid,
    pending: &[u8],
) -> Result<bool, AppError> {
    let key = storage::object_key(tenant, &hex::encode(pending));
    if !storage::object_exists(cfg, &key).await? {
        return Ok(false);
    }
    let mut tx = db::begin_tenant_tx(pool, tenant).await?;
    // Only if it is still the pending one: a racing request may have settled it already.
    let replaced: Option<(Vec<u8>,)> = sqlx::query_as(
        "SELECT ciphertext_sha256 FROM audio_objects \
         WHERE workspace_id = $1 AND part_id = $2 AND pending_sha256 = $3 FOR UPDATE",
    )
    .bind(tenant)
    .bind(part_id)
    .bind(pending)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((replaced,)) = replaced {
        sqlx::query(
            "UPDATE audio_objects \
             SET ciphertext_sha256 = pending_sha256, pending_sha256 = NULL, pending_at = NULL \
             WHERE workspace_id = $1 AND part_id = $2",
        )
        .bind(tenant)
        .bind(part_id)
        .execute(&mut *tx)
        .await?;
        drop_ref(&mut tx, tenant, &replaced).await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// Forget a replacement that never arrived, so its reserved bytes can be reclaimed.
pub(crate) async fn abandon_pending(
    pool: &PgPool,
    tenant: Uuid,
    part_id: Uuid,
    pending: &[u8],
) -> Result<(), AppError> {
    let mut tx = db::begin_tenant_tx(pool, tenant).await?;
    let cleared = sqlx::query(
        "UPDATE audio_objects SET pending_sha256 = NULL, pending_at = NULL \
         WHERE workspace_id = $1 AND part_id = $2 AND pending_sha256 = $3",
    )
    .bind(tenant)
    .bind(part_id)
    .bind(pending)
    .execute(&mut *tx)
    .await?;
    if cleared.rows_affected() > 0 {
        drop_ref(&mut tx, tenant, pending).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Serve `earlier`, a released blob, in place of `missing`, whose upload never arrived. The
/// missing one waits as the pending replacement unless a newer one already does.
pub(crate) async fn restore_earlier(
    pool: &PgPool,
    tenant: Uuid,
    part_id: Uuid,
    missing: &[u8],
    earlier: &[u8],
) -> Result<(), AppError> {
    let mut tx = db::begin_tenant_tx(pool, tenant).await?;
    let part: Option<(Option<Vec<u8>>,)> = sqlx::query_as(
        "SELECT pending_sha256 FROM audio_objects \
         WHERE workspace_id = $1 AND part_id = $2 AND ciphertext_sha256 = $3 FOR UPDATE",
    )
    .bind(tenant)
    .bind(part_id)
    .bind(missing)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((pending,)) = part {
        sqlx::query(
            "UPDATE audio_objects \
             SET ciphertext_sha256 = $3, \
                 pending_at = CASE WHEN pending_sha256 IS NULL THEN now() ELSE pending_at END, \
                 pending_sha256 = COALESCE(pending_sha256, ciphertext_sha256) \
             WHERE workspace_id = $1 AND part_id = $2",
        )
        .bind(tenant)
        .bind(part_id)
        .bind(earlier)
        .execute(&mut *tx)
        .await?;
        add_ref(&mut tx, tenant, earlier).await?;
        if pending.is_some() {
            drop_ref(&mut tx, tenant, missing).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Point a part at `hash`, adjusting refcounts to match. A part with no blob yet takes it
/// directly; otherwise the served blob stays and `hash` becomes the pending replacement.
/// Returns whether `hash` is pending. The blob row must already exist.
async fn map_part(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    q: &PresignQuery,
    hash: &[u8],
) -> Result<bool, AppError> {
    // Insert first: a racing first upload of the same part waits here, then takes the
    // existing-row path below.
    let inserted = sqlx::query(
        "INSERT INTO audio_objects (workspace_id, part_id, session_id, ciphertext_sha256) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (workspace_id, part_id) DO NOTHING",
    )
    .bind(tenant)
    .bind(q.part_id)
    .bind(q.session_id)
    .bind(hash)
    .execute(&mut **tx)
    .await?;
    if inserted.rows_affected() == 1 {
        add_ref(tx, tenant, hash).await?;
        return Ok(false);
    }

    let (served, pending): (Vec<u8>, Option<Vec<u8>>) = sqlx::query_as(
        "SELECT ciphertext_sha256, pending_sha256 FROM audio_objects \
         WHERE workspace_id = $1 AND part_id = $2 FOR UPDATE",
    )
    .bind(tenant)
    .bind(q.part_id)
    .fetch_one(&mut **tx)
    .await?;
    if pending.as_deref() == Some(hash) {
        return Ok(true);
    }
    let is_pending = served != hash;
    sqlx::query(
        "UPDATE audio_objects \
         SET pending_sha256 = $3, pending_at = CASE WHEN $3::bytea IS NULL THEN NULL ELSE now() END \
         WHERE workspace_id = $1 AND part_id = $2",
    )
    .bind(tenant)
    .bind(q.part_id)
    .bind(is_pending.then_some(hash))
    .execute(&mut **tx)
    .await?;
    if is_pending {
        add_ref(tx, tenant, hash).await?;
    }
    if let Some(superseded) = pending {
        drop_ref(tx, tenant, &superseded).await?;
    }
    Ok(is_pending)
}

fn upload_response(key: String, url: String, content_length: u64) -> Json<PresignResponse> {
    Json(PresignResponse {
        already_exists: false,
        upload_url: Some(url),
        object_key: key,
        content_length,
    })
}

/// `POST /audio/presign?sha256=&size=&part_id=&session_id=` — content-addressed dedup with
/// the D8 mapping-count refcount and existence-checked `already_exists`. New bytes pass THE
/// choke point exactly once (on first creation of the blob row); a dedup hit or a D8
/// re-presign reserves nothing.
pub async fn presign(
    State(st): State<AppState>,
    auth: AuthTenant,
    headers: HeaderMap,
    Query(q): Query<PresignQuery>,
) -> Result<Json<PresignResponse>, AppError> {
    let limits = st.limits.limits(auth.tenant_id).await;
    let help_url = st.config.help_url();

    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    // Write gate (§7.5, SYNC_SPEC §15.B): only an ACTIVE device may reserve upload bytes.
    // Checked before storage/limits so an unapproved device is refused for that reason,
    // not for a deployment's missing object store.
    crate::devices::require_active_caller(&mut tx, auth.tenant_id, auth.client_id).await?;
    crate::rotation::require_epoch(&mut tx, auth.tenant_id, &headers).await?;

    let cfg = storage_cfg(&st)?;
    let (hash, hash_hex) = storage::parse_sha256(&q.sha256)?;
    let key = storage::object_key(auth.tenant_id, &hash_hex);

    // An earlier replacement may have arrived without anyone looking since. Settle it before
    // this one takes its place. If storage can't be asked, carry on: the blob being served
    // is kept either way.
    let earlier: Option<(Vec<u8>,)> = sqlx::query_as(
        "SELECT pending_sha256 FROM audio_objects \
         WHERE workspace_id = $1 AND part_id = $2 AND pending_sha256 <> $3",
    )
    .bind(auth.tenant_id)
    .bind(q.part_id)
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((earlier,)) = earlier {
        tx.commit().await?;
        let _ = settle_pending(&st.pool, cfg, auth.tenant_id, q.part_id, &earlier).await;
        // A new transaction, so the device may have been removed in between.
        tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
        crate::devices::require_active_caller(&mut tx, auth.tenant_id, auth.client_id).await?;
    }

    // Create the blob row, or find the existing one. Two concurrent presigns of one new blob
    // serialize on the PK: exactly one INSERT wins, the other is a dedup hit.
    let created = sqlx::query(
        "INSERT INTO audio_blobs (workspace_id, ciphertext_sha256, size_bytes, refcount) \
         VALUES ($1, $2, $3, 0) ON CONFLICT (workspace_id, ciphertext_sha256) DO NOTHING",
    )
    .bind(auth.tenant_id)
    .bind(&hash)
    .bind(i64::try_from(q.size).unwrap_or(i64::MAX))
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    // The authoritative pinned length for any (re-)upload is the size that was metered.
    let stored_size = if created {
        // Meter the declared size once at the choke point. If it rejects, the whole tx (incl.
        // the INSERT) rolls back — no phantom blob, no leak.
        choke::admit(&mut tx, auth.tenant_id, &limits, q.size, &help_url).await?;
        q.size
    } else {
        let (size,): (i64,) = sqlx::query_as(
            "SELECT size_bytes FROM audio_blobs \
             WHERE workspace_id = $1 AND ciphertext_sha256 = $2",
        )
        .bind(auth.tenant_id)
        .bind(&hash)
        .fetch_one(&mut *tx)
        .await?;
        size.max(0) as u64
    };
    let is_pending = map_part(&mut tx, auth.tenant_id, &q, &hash).await?;
    tx.commit().await?;

    // Dedup / idempotent / lost-race: the blob ROW existed, but the OBJECT may not (a prior
    // PUT could have died — D8). HEAD object storage to decide. Absent → fresh upload_url
    // (no re-meter); present → already_exists, which the client takes as done, so a pending
    // replacement takes over now. A HEAD error is treated as absent so we never report a
    // phantom `done`. A blob created just now can't have an object yet.
    let present = if created {
        false
    } else if is_pending {
        settle_pending(&st.pool, cfg, auth.tenant_id, q.part_id, &hash)
            .await
            .unwrap_or_default()
    } else {
        storage::object_exists(cfg, &key).await.unwrap_or_default()
    };
    if present {
        Ok(Json(PresignResponse {
            already_exists: true,
            upload_url: None,
            object_key: key,
            content_length: stored_size,
        }))
    } else {
        let signed = storage::presign(cfg, "PUT", &key, Some(stored_size), chrono::Utc::now());
        Ok(upload_response(key, signed.url, stored_size))
    }
}

/// `GET /audio/part/{part_id}` → 302 to a presigned GET (D6). A READ: never gated
/// by entitlements, but only for an active device, before it can learn whether the part
/// exists. A link handed out before a removal works until it expires. The `part_id` is the
/// `session_audio_parts` row UUID; simple-format (32-hex) is accepted. A pending replacement
/// is served once its object is in storage, and the existing recording until then.
pub async fn get_by_part(
    State(st): State<AppState>,
    auth: AuthTenant,
    Path(part_id): Path<Uuid>,
) -> Result<Response, AppError> {
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    crate::devices::require_active_caller_locked(&mut tx, auth.tenant_id, auth.client_id).await?;
    let cfg = storage_cfg(&st)?;
    let row: Option<(Vec<u8>, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT ciphertext_sha256, pending_sha256 FROM audio_objects \
         WHERE workspace_id = $1 AND part_id = $2",
    )
    .bind(auth.tenant_id)
    .bind(part_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;

    let Some((mut hash, pending)) = row else {
        return Err(AppError::NotFound);
    };
    if let Some(pending) = pending {
        if settle_pending(&st.pool, cfg, auth.tenant_id, part_id, &pending)
            .await
            .unwrap_or_default()
        {
            hash = pending;
        }
        // Storage can take a while to answer, and the device may have been removed in between.
        let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
        crate::devices::require_active_caller_locked(&mut tx, auth.tenant_id, auth.client_id)
            .await?;
        tx.commit().await?;
    }
    let key = storage::object_key(auth.tenant_id, &hex::encode(hash));
    let signed = storage::presign(cfg, "GET", &key, None, chrono::Utc::now());

    // 302 redirect. The Location is a bearer capability — do NOT log it.
    Ok((StatusCode::FOUND, [(header::LOCATION, signed.url)], "").into_response())
}
