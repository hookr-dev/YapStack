// SPDX-License-Identifier: AGPL-3.0-only
//! `GET /sync/pull?since=&limit=` — the SOURCE OF TRUTH for cursor advancement
//! (SYNC_SPEC §6.4, §9.1). Returns opaque ciphertext blobs after the cursor in dense
//! commit order. NEVER gated by entitlements (a read must never be locked out). It IS
//! limited to active devices (CRYPTO_SPEC §7.5 step 3; anyone else gets a 403) and gated by
//! sync capability (ADR 0006 §5): a client below the workspace floor would wedge on rows for
//! tables it doesn't have, so it is refused with 426 "update required".

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Deserialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;
use yapstack_common::sync::{PullResponse, PulledChange, MAX_PULL_BYTES};

use crate::error::AppError;
use crate::extract::AuthTenant;
use crate::state::AppState;
use crate::sync::capability;

const DEFAULT_LIMIT: i64 = 500;
const MAX_LIMIT: i64 = 2000;

#[derive(Debug, Deserialize)]
pub struct PullQuery {
    /// Exclusive cursor: return changesets with `changeset_seq > since`. Default 0.
    #[serde(default)]
    pub since: i64,
    #[serde(default)]
    pub limit: Option<i64>,
}

/// One stored changeset: `(changeset_seq, client_id, client_seq, ciphertext,
/// schema_version, engine_version)`.
pub type ChangesetRow = (i64, Uuid, i64, Vec<u8>, i32, i32);

/// Ciphertext sizes of up to `limit` changesets after `since`, in commit order. Postgres
/// keeps the length beside the value, so this reads no ciphertext.
async fn read_sizes(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    since: i64,
    limit: i64,
) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT octet_length(ciphertext) FROM changesets \
         WHERE workspace_id = $1 AND changeset_seq > $2 \
         ORDER BY changeset_seq ASC \
         LIMIT $3",
    )
    .bind(tenant)
    .bind(since)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
}

/// How many of the leading rows fit in one page: at most `max_rows` and `max_bytes`, but
/// always one when there is one, so a large change can't stall the cursor.
fn page_len(sizes: &[i32], max_rows: usize, max_bytes: usize) -> usize {
    let mut total = 0usize;
    sizes
        .iter()
        .take(max_rows)
        .enumerate()
        .take_while(|(i, size)| {
            total += usize::try_from(**size).unwrap_or(0);
            *i == 0 || total <= max_bytes
        })
        .count()
}

/// Read up to `limit` changesets after `since`, in commit order, inside the caller's
/// gated transaction.
///
/// # Errors
/// A DB error.
pub async fn read_changes(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    since: i64,
    limit: i64,
) -> Result<Vec<ChangesetRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT changeset_seq, client_id, client_seq, ciphertext, schema_version, engine_version \
         FROM changesets \
         WHERE workspace_id = $1 AND changeset_seq > $2 \
         ORDER BY changeset_seq ASC \
         LIMIT $3",
    )
    .bind(tenant)
    .bind(since)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
}

pub async fn pull(
    State(st): State<AppState>,
    auth: AuthTenant,
    headers: HeaderMap,
    Query(q): Query<PullQuery>,
) -> Result<Json<PullResponse>, AppError> {
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);

    // The floor row and the caller's device row stay locked until commit, so
    // neither a raise nor a removal can land between the checks and the read below.
    let (mut tx, levels) = capability::begin_gated_read(&st.pool, &auth, &headers).await?;
    // Size the page first, so the ciphertext of a row that won't be sent is never loaded.
    // One size past `limit` tells has_more without a second COUNT query.
    let sizes = read_sizes(&mut tx, auth.tenant_id, q.since, limit + 1).await?;
    let count = page_len(&sizes, limit as usize, MAX_PULL_BYTES);
    let has_more = sizes.len() > count;
    let rows = read_changes(&mut tx, auth.tenant_id, q.since, count as i64).await?;
    let vault_key_epoch = crate::rotation::stored_epoch(&mut tx, auth.tenant_id).await?;
    tx.commit().await?;

    let changes: Vec<PulledChange> = rows
        .into_iter()
        .map(|(seq, cid, cseq, ct, sv, ev)| PulledChange {
            changeset_seq: seq,
            client_id: cid,
            client_seq: cseq,
            ciphertext: B64.encode(ct),
            schema_version: sv,
            engine_version: ev,
        })
        .collect();

    // next_seq is the last returned seq (dense), or the caller's cursor when empty.
    let next_seq = changes.last().map_or(q.since, |c| c.changeset_seq);

    Ok(Json(PullResponse {
        changes,
        next_seq,
        has_more,
        required_sync_capability: levels.required_sync_capability,
        requested_sync_capability: levels.requested_sync_capability,
        vault_key_epoch,
    }))
}

#[cfg(test)]
mod tests {
    use super::page_len;

    #[test]
    fn page_is_bounded_by_rows_and_bytes_but_never_empty() {
        assert_eq!(page_len(&[], 500, 10), 0);
        assert_eq!(page_len(&[1, 1, 1], 2, 10), 2, "row limit");
        assert_eq!(page_len(&[4, 6, 1], 500, 10), 2, "exactly full");
        assert_eq!(
            page_len(&[4, 7, 1], 500, 10),
            1,
            "the next row would overflow"
        );
        assert_eq!(
            page_len(&[11, 1], 500, 10),
            1,
            "one oversized row still goes"
        );
    }
}
