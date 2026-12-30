// SPDX-License-Identifier: AGPL-3.0-only
//! Which account a library's sync state belongs to, and what changing it does.

use std::path::Path;

use rusqlite::Connection;
use serde::Serialize;
use uuid::Uuid;
use yapstack_sync::{outbox, schema, state, CrsqlDb};

use crate::library::*;

/// Perform the enable-time CRR cutover on the LIVE DB. See the module section above
/// for the full sequence. Idempotent: a no-op (returns `Ok`) if the live DB is
/// already CRR-prepared. On ANY failure the live DB is restored byte-identically and
/// the verbatim error is returned; the app's DB pool is always left reopened.
/// `_yapstack_sync_meta` key recording which TENANT the live DB's sync watermarks + outbox
/// currently belong to (item 1). The watermarks in `state.rs` are tenant-agnostic, so without
/// this a sign-out → sign-in as a DIFFERENT account would keep account A's stale watermark and
/// silently zero-sync account B (and, worse, replay B's pulls against A's outbox). Compared to
/// the signed-in `session.tenant_id` at every enable / boot; a mismatch resets the sync state.
pub const K_BOUND_TENANT: &str = "bound_tenant_id";

/// Reset the DB's sync state to a clean slate for a NEW account binding (item 1): a full
/// re-pull and full re-push from zero plus an emptied outbox (so account A's un-acked
/// ciphertext is never uploaded under account B's tenant AAD). Idempotent; safe to call
/// repeatedly.
fn reset_sync_state_for_new_binding(conn: &Connection) -> Result<(), String> {
    state::set_pull_watermark(conn, 0).map_err(|e| e.to_string())?;
    state::set_push_watermark(conn, 0).map_err(|e| e.to_string())?;
    // The outbox table may not exist yet on a never-drained DB; ensure it, then empty it.
    outbox::ensure_outbox_table(conn).map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM _yapstack_outbox", [])
        .map_err(|e| e.to_string())?;
    yapstack_sync::relay_history::reset(conn).map_err(|e| e.to_string())?;
    Ok(())
}

/// Hand the whole library to another account: what other devices wrote, and the recordings
/// already uploaded to the old one. Rows held for an app update are part of the library and
/// go too; the old account's unreadable changesets are not.
fn send_library_to_new_account(
    conn: &Connection,
    downloaded_audio: &Path,
) -> Result<(), yapstack_sync::SyncError> {
    yapstack_sync::relay_history::send_whole_library(conn)?;
    outbox::clear_crypto_quarantine(conn)?;
    yapstack_sync::audio::upload_everything_again(
        conn,
        &yapstack_sync::audio::downloaded_parts(downloaded_audio),
    )
}

/// Bind the live DB to `session_tenant` and reset its sync state on an account SWITCH (item 1).
/// Compares the DB's recorded [`K_BOUND_TENANT`] to the current session's tenant; on a mismatch
/// (including a first-ever bind, or a DB last synced as a different account) it resets the
/// watermarks + outbox and records the new binding. On a MATCH it is a no-op, so a routine
/// re-enable / boot on the SAME account preserves the watermark (no wasteful full re-sync).
///
/// This is the item-1 reset the SPEC places in `sync_enable` and the boot drain-spawn path,
/// OUTSIDE the `live_is_crr_prepared` idempotency gate — the staging-block reset inside
/// `perform_cutover` is skipped on an already-CRR DB, so the account-switch reset must live
/// here, keyed on the explicit session tenant.
pub fn reconcile_account_binding(live_db: &Path, session_tenant: Uuid) -> Result<(), String> {
    let db = CrsqlDb::open(live_db).map_err(|e| e.to_string())?;
    let conn = db.conn();
    state::ensure_meta_table(conn).map_err(|e| e.to_string())?;
    let bound = state::get_meta(conn, K_BOUND_TENANT).map_err(|e| e.to_string())?;
    if bound.as_deref() != Some(session_tenant.to_string().as_str()) {
        tracing::info!(
            "sync: live DB account binding changed (was {:?}, now {}) — resetting watermarks + outbox",
            bound,
            session_tenant
        );
        reset_sync_state_for_new_binding(conn)?;
        if bound.is_some() {
            send_library_to_new_account(conn, &fetch_cache_dir(live_db))
                .map_err(|e| e.to_string())?;
        }
        state::set_meta(conn, K_BOUND_TENANT, &session_tenant.to_string())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// What turning on sync would leave behind (see [`account_switch`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountSwitchDto {
    /// Recordings in this library whose audio isn't on this device, so they stay with the old
    /// account. `None` when they can't be counted.
    pub recordings_left: Option<u64>,
}

/// The switch that turning on sync for `tenant` would make, or `None` when this library isn't
/// synced with another account. Reads only; [`reconcile_account_binding`] makes the switch.
pub fn account_switch(live_db: &Path, tenant: Uuid) -> Result<Option<AccountSwitchDto>, String> {
    let conn = ad_hoc_conn(live_db)?;
    if !schema::table_exists(&conn, "_yapstack_sync_meta").map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let bound = state::get_meta(&conn, K_BOUND_TENANT).map_err(|e| e.to_string())?;
    if bound.is_none_or(|b| b == tenant.to_string()) {
        return Ok(None);
    }
    let cache_dir = fetch_cache_dir(live_db);
    // `downloaded_parts` reads an unreadable folder as empty, which would count too many.
    let readable = !cache_dir.exists() || std::fs::read_dir(&cache_dir).is_ok();
    let recordings_left = readable
        .then(|| {
            let downloaded = yapstack_sync::audio::downloaded_parts(&cache_dir);
            yapstack_sync::audio::recordings_not_here(&conn, &downloaded)
                .inspect_err(|e| tracing::warn!("sync: counting recordings to leave behind: {e}"))
                .ok()
        })
        .flatten();
    Ok(Some(AccountSwitchDto { recordings_left }))
}
