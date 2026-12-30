// SPDX-License-Identifier: AGPL-3.0-only
//! `POST /sync/push` — accept a drained outbox batch (SYNC_SPEC §6.3, §9.1).
//!
//! ## The commit-ordered sequence primitive (LOAD-BEARING, §7a)
//!
//! `changeset_seq` is assigned from a PER-TENANT COUNTER ROW (`tenant_seq`), NEVER a
//! bigserial. Bigserial (or any sequence) assigns numbers at statement time and leaves
//! HOLES when a transaction rolls back — a reader using a snapshot cursor then silently
//! skips a hole that later fills, losing data. The counter row fixes this:
//!
//! 0. Lock the tenant's sync capability floor row `FOR SHARE` and refuse a batch whose
//!    declared level (`X-YapStack-Batch-Capability`) is above it (ADR 0006 §5.4). Always
//!    taken BEFORE `tenant_seq`, the one lock order shared with the floor raise.
//! 1. Bootstrap the tenant's `tenant_seq` row (idempotent).
//! 2. `SELECT next_seq ... FOR UPDATE` — this ROW LOCK is the per-tenant push
//!    serialization point; it is held until COMMIT, so concurrent pushers for the same
//!    tenant are ordered and the idempotency check below is race-free.
//! 3. Resolve idempotency `(client_id, client_seq)` → existing seq, under the lock.
//! 4. Choke point (bytes) — atomic check-and-reserve.
//! 5. Assign the NEW changes contiguous seqs `[next .. next+m-1]` and INSERT them.
//! 6. `UPDATE tenant_seq SET next_seq = next_seq + m` — the counter is only ADVANCED
//!    (numbers consumed) right before commit; a rollback un-reserves them. Dense,
//!    gap-free, and monotonic with COMMIT order.
//!
//! Because the seqs are dense (start at 1, no holes), a client's gap detection is pure
//! arithmetic and its cursor is loss-free.

use std::collections::HashMap;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use yapstack_common::sync::{
    PushAck, PushRequest, PushResponse, BATCH_CAPABILITY_HEADER, MAX_PUSH_BYTES, MAX_PUSH_CHANGES,
};

use crate::choke;
use crate::db;
use crate::error::AppError;
use crate::extract::{AuthTenant, ClientIp};
use crate::state::AppState;
use crate::sync::capability;

pub async fn push(
    State(st): State<AppState>,
    auth: AuthTenant,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<PushRequest>,
) -> Result<Json<PushResponse>, AppError> {
    // Guardrail: per-(tenant, ip) rate limit (SYNC_SPEC §9.4).
    if !st.ratelimit.check(auth.tenant_id, &ip) {
        return Err(AppError::RateLimited);
    }

    // Guardrail: max batch (SYNC_SPEC §9.1, §16).
    if req.changes.len() > MAX_PUSH_CHANGES {
        return Err(AppError::BadRequest(format!(
            "batch exceeds {MAX_PUSH_CHANGES} changes"
        )));
    }
    if req.changes.is_empty() {
        return Ok(Json(PushResponse::default()));
    }
    let batch_level = capability::header_level(&headers, BATCH_CAPABILITY_HEADER)?;

    // Decode ciphertext up front (opaque bytea; never inspected). Enforce the byte cap.
    let mut decoded: Vec<Vec<u8>> = Vec::with_capacity(req.changes.len());
    let mut total_bytes: usize = 0;
    for (i, c) in req.changes.iter().enumerate() {
        let bytes = B64
            .decode(&c.ciphertext)
            .map_err(|_| AppError::BadRequest(format!("change[{i}].ciphertext: invalid base64")))?;
        total_bytes = total_bytes.saturating_add(bytes.len());
        decoded.push(bytes);
    }
    if total_bytes > MAX_PUSH_BYTES {
        return Err(AppError::BadRequest(format!(
            "batch exceeds {MAX_PUSH_BYTES} bytes"
        )));
    }

    let limits = st.limits.limits(auth.tenant_id).await;
    let help_url = st.config.help_url();

    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;

    // Write gate (§7.5, SYNC_SPEC §15.B): only an ACTIVE device may push. A pending
    // (unapproved) device's token — or a token with no device identity — is refused, so a
    // password alone can no longer write ciphertext into the tenant's stream.
    crate::devices::require_active_caller(&mut tx, auth.tenant_id, auth.client_id).await?;
    crate::rotation::require_epoch(&mut tx, auth.tenant_id, &headers).await?;
    // NOTE (SYNC_SPEC §15.L, follow-on): per-change `client_id` is NOT yet bound to the
    // caller — an active device can push changes attributed to another in-tenant device.

    // (0) The capability floor, FOR SHARE, before tenant_seq. The client's persisted copy of
    // the floor never authorizes a push: a restored relay can sit below it.
    let levels =
        capability::lock_floor(&mut tx, auth.tenant_id, capability::FloorLock::Share).await?;
    capability::admit_publication(levels, batch_level)?;

    // (1) Bootstrap + (2) acquire the per-tenant push lock (held until commit).
    sqlx::query("INSERT INTO tenant_seq (workspace_id) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(auth.tenant_id)
        .execute(&mut *tx)
        .await?;
    let (mut next_seq,): (i64,) =
        sqlx::query_as("SELECT next_seq FROM tenant_seq WHERE workspace_id = $1 FOR UPDATE")
            .bind(auth.tenant_id)
            .fetch_one(&mut *tx)
            .await?;

    // (3) Idempotency: which changes already exist, and is the stored ciphertext the same?
    // Race-free under the lock. Postgres does the comparison (and only reads a stored value
    // of the same length), so a retry never loads stored ciphertext here. The dedup branch
    // needs the answer to tell a benign retry (identical bytes) from a counter REGRESSION (a
    // DB restore re-mints a reused seq with DIFFERENT content — G3): the latter must be
    // rejected loudly, never silently deduplicated.
    let client_ids: Vec<Uuid> = req.changes.iter().map(|c| c.client_id).collect();
    let client_seqs: Vec<i64> = req.changes.iter().map(|c| c.client_seq).collect();
    let lengths: Vec<i64> = decoded.iter().map(|b| b.len() as i64).collect();
    let hashes: Vec<Vec<u8>> = decoded.iter().map(|b| Sha256::digest(b).to_vec()).collect();
    let stored_rows: Vec<(i64, i64, bool)> = sqlx::query_as(
        "SELECT i.ord, c.changeset_seq, \
                CASE WHEN octet_length(c.ciphertext) = i.len \
                     THEN sha256(c.ciphertext) = i.hash ELSE false END \
         FROM unnest($2::uuid[], $3::bigint[], $4::bigint[], $5::bytea[]) \
              WITH ORDINALITY AS i(client_id, client_seq, len, hash, ord) \
         JOIN changesets c ON c.workspace_id = $1 \
              AND c.client_id = i.client_id AND c.client_seq = i.client_seq",
    )
    .bind(auth.tenant_id)
    .bind(&client_ids)
    .bind(&client_seqs)
    .bind(&lengths)
    .bind(&hashes)
    .fetch_all(&mut *tx)
    .await?;
    // Position in the batch (from 1) → the stored seq, and whether the content matches.
    let stored: HashMap<i64, (i64, bool)> = stored_rows
        .into_iter()
        .map(|(ord, seq, same)| (ord, (seq, same)))
        .collect();

    // (5-prep) Walk the batch in order, assigning seqs to genuinely-new pairs. Also
    // dedup WITHIN the batch (a repeated pair gets the same ack).
    let mut acks: Vec<PushAck> = Vec::with_capacity(req.changes.len());
    let mut new_rows: Vec<(i64, usize)> = Vec::new();
    let mut new_pairs: HashMap<(Uuid, i64), (i64, usize)> = HashMap::new();
    let mut added_bytes: u64 = 0;
    for (i, c) in req.changes.iter().enumerate() {
        let key = (c.client_id, c.client_seq);
        let existing = stored.get(&(i as i64 + 1)).copied().or_else(|| {
            let (seq, first) = new_pairs.get(&key)?;
            Some((*seq, decoded[*first] == decoded[i]))
        });
        if let Some((seq, same_content)) = existing {
            // G3 — the pair already exists. IDENTICAL ciphertext is a benign idempotent retry
            // (dedup ack, unchanged behavior). DIFFERENT ciphertext can NEVER be a retry: the
            // same (client_id, client_seq) is carrying new content, which only happens when a
            // client's counter REGRESSED (a DB restore) and re-minted a reused seq over fresh
            // data. Silently deduplicating it would swallow that write (the confirmed bug), so
            // reject the whole batch with a 409 and let the client fail loudly and reseed.
            // Never log or echo ciphertext.
            if !same_content {
                return Err(AppError::Conflict(format!(
                    "client_seq regression: (client_id, client_seq)=({}, {}) already stored \
                     with different content; the client counter regressed and must reseed",
                    c.client_id, c.client_seq
                )));
            }
            acks.push(PushAck {
                client_id: c.client_id,
                client_seq: c.client_seq,
                changeset_seq: seq,
                deduplicated: true,
            });
            continue;
        }
        let seq = next_seq;
        next_seq += 1;
        added_bytes = added_bytes.saturating_add(decoded[i].len() as u64);
        new_rows.push((seq, i));
        new_pairs.insert(key, (seq, i)); // catch intra-batch repeats (with content)
        acks.push(PushAck {
            client_id: c.client_id,
            client_seq: c.client_seq,
            changeset_seq: seq,
            deduplicated: false,
        });
    }

    let m = new_rows.len() as i64;

    // (4) THE CHOKE POINT — meter only genuinely-new bytes. On breach this errors and
    // the whole transaction (including the seq reservation) rolls back: no gap.
    if m > 0 {
        choke::admit(&mut tx, auth.tenant_id, &limits, added_bytes, &help_url).await?;
    }

    // (5) Insert the new changesets with their assigned dense seqs.
    for (seq, i) in &new_rows {
        let c = &req.changes[*i];
        sqlx::query(
            "INSERT INTO changesets \
             (workspace_id, changeset_seq, client_id, client_seq, ciphertext, schema_version, engine_version) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(auth.tenant_id)
        .bind(seq)
        .bind(c.client_id)
        .bind(c.client_seq)
        .bind(&decoded[*i])
        .bind(c.schema_version)
        .bind(c.engine_version)
        .execute(&mut *tx)
        .await?;
    }

    // (6) Advance the counter LAST (numbers consumed at commit).
    if m > 0 {
        sqlx::query("UPDATE tenant_seq SET next_seq = next_seq + $2 WHERE workspace_id = $1")
            .bind(auth.tenant_id)
            .bind(m)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;

    // next_seq now points one past the last assigned seq.
    let max_changeset_seq = next_seq - 1;
    if m > 0 {
        st.sse.wake(auth.tenant_id, max_changeset_seq);
    }

    Ok(Json(PushResponse {
        acks,
        max_changeset_seq,
    }))
}
