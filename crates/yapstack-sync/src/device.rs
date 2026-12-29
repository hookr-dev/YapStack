// SPDX-License-Identifier: AGPL-3.0-only
//! Which device a library is on. A backup restored to a new phone, or a phone copied to one,
//! brings the whole library along, sync identity included. Two devices writing under one
//! identity would hide each other's changes, so the copy becomes a device of its own.
//!
//! The library remembers an id that the app keeps outside it, where a backup doesn't take it.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::{relay_history, schema, snapshot, state, CrsqlDb, SyncError};

const K_DEVICE_ID: &str = "device_id";

/// Open the synced library at `path` on the device `device_id`, before anything else writes
/// to it. If it was last on another device, it gets a new sync identity.
///
/// Without a `device_id` (the app couldn't read it) nothing changes: only a different id says
/// that this is another device. A library that has no id yet takes this one.
pub fn open_on_device(path: &Path, device_id: Option<&str>) -> Result<CrsqlDb, SyncError> {
    let db = CrsqlDb::open(path)?;
    let Some(device_id) = device_id else {
        return Ok(db);
    };
    match recorded(db.conn())? {
        Some(recorded) if recorded == device_id => return Ok(db),
        None => {
            record(db.conn(), device_id)?;
            return Ok(db);
        }
        Some(_) => {}
    }
    tracing::info!("sync: the library is on another device now; giving it an identity of its own");
    snapshot::resite_as_fresh_peer(db.conn())?;
    // cr-sqlite goes on using the old identity until the connection is closed.
    drop(db);
    let db = CrsqlDb::open(path)?;
    let conn = db.conn();
    schema::ensure_local_tables(conn)?;
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    start_over(&tx)?;
    // Last, with the rest: if the app stops before this, the next open does it all again.
    record(&tx, device_id)?;
    tx.commit()?;
    Ok(db)
}

/// Remember that the library is on the device `device_id`.
pub fn record(conn: &Connection, device_id: &str) -> Result<(), SyncError> {
    state::set_meta(conn, K_DEVICE_ID, device_id)
}

/// Unlike [`state::get_meta`], a failed read is an error here: taken for "no id yet", it
/// would leave two devices with one identity.
fn recorded(conn: &Connection) -> Result<Option<String>, SyncError> {
    state::ensure_meta_table(conn)?;
    Ok(conn
        .query_row(
            "SELECT value FROM _yapstack_sync_meta WHERE key = ?1",
            [K_DEVICE_ID],
            |r| r.get(0),
        )
        .optional()?)
}

/// Forget how far the other device had got, but not which account the library belongs to.
/// What it had not sent yet now counts as written by another device, so all that the relay
/// turns out not to have is sent from here.
fn start_over(conn: &Connection) -> Result<(), SyncError> {
    state::forget_client(conn)?;
    state::set_pull_watermark(conn, 0)?;
    state::set_push_watermark(conn, 0)?;
    conn.execute("DELETE FROM _yapstack_outbox", [])?;
    relay_history::send_whole_library(conn)
}
