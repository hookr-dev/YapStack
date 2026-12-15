// SPDX-License-Identifier: AGPL-3.0-only
//! `GET /sync/stream` — SSE WAKEUP stream (SYNC_SPEC §6.2, §9.1).
//!
//! Each event is `event: wakeup\ndata: <changeset_seq>` and carries ONLY the latest
//! seq — never ciphertext. It is a hint to call `GET /sync/pull`; the SSE value is NOT
//! authoritative and MUST NOT be used to advance the client's cursor. A dropped or
//! lagged stream can only fail to wake a client (covered by periodic pull +
//! completeness), never corrupt state. Single-process only (see `sse::SseHub`).
//!
//! Active devices only (CRYPTO_SPEC §7.5 step 3): checked when the stream opens, and a stream ends
//! when its device is removed, also when nothing else is happening.

use std::convert::Infallible;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::stream::Stream;

use crate::db;
use crate::error::AppError;
use crate::extract::AuthTenant;
use crate::sse::StreamEvent;
use crate::state::AppState;

pub async fn stream(
    State(st): State<AppState>,
    auth: AuthTenant,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, AppError> {
    // Subscribe before the check, so a removal right after it is heard.
    let rx = st.sse.subscribe(auth.tenant_id);
    let mut tx = db::begin_tenant_tx(&st.pool, auth.tenant_id).await?;
    crate::devices::require_active_caller_locked(&mut tx, auth.tenant_id, auth.client_id).await?;
    tx.commit().await?;

    let s = futures_util::stream::unfold(rx, move |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(StreamEvent::Changeset(seq)) => {
                    // Wakeup hint only. The client MUST pull to learn the real state.
                    let ev = Event::default().event("wakeup").data(seq.to_string());
                    return Some((Ok(ev), rx));
                }
                Ok(StreamEvent::Removed(ids)) => {
                    if auth.client_id.is_some_and(|me| ids.contains(&me)) {
                        return None;
                    }
                }
                // Closed, or so far behind that a removal may have been missed: the client
                // reconnects and is checked again.
                Err(_) => return None,
            }
        }
    });
    Ok(Sse::new(s).keep_alive(KeepAlive::default()))
}
