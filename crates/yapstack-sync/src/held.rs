// SPDX-License-Identifier: AGPL-3.0-only
//! Rows too big to push. A row with a value that can't fit in one push stays on this device
//! as a whole, so peers keep its last version that did fit, and everything else syncs. Only
//! the row's key is kept: once no value of it is too big, its current state is sent.

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension};

use crate::change::{read_own_row, ChangeRow};
use crate::state;
use crate::SyncError;
use yapstack_common::sync::MAX_PUSH_BYTES;
use yapstack_common::write_turnstile::WriteTurnstile;

/// The most one row may take in a push, leaving room for the encryption envelope.
pub(crate) const MAX_ROW_BYTES: usize = MAX_PUSH_BYTES - 4096;

/// The `db_version` the held rows were last looked at.
const K_CHECKED: &str = "held_rows_checked";

pub(crate) struct HeldRow {
    table: String,
    pk: Vec<u8>,
}

pub(crate) fn ensure_table(conn: &Connection) -> Result<(), SyncError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _yapstack_held_rows (\
            tbl TEXT NOT NULL, pk BLOB NOT NULL, PRIMARY KEY (tbl, pk)) WITHOUT ROWID;",
    )?;
    Ok(())
}

fn too_big(r: &ChangeRow) -> bool {
    crate::outbox::row_encoded_size(r) > MAX_ROW_BYTES
}

pub(crate) fn hold(conn: &Connection, table: &str, pk: &[u8]) -> Result<(), SyncError> {
    conn.execute(
        "INSERT OR IGNORE INTO _yapstack_held_rows (tbl, pk) VALUES (?1, ?2)",
        rusqlite::params![table, pk],
    )?;
    state::delete_meta(conn, K_CHECKED)
}

/// Hold every row that may be too big, for a capture that reads its changes in pieces: a row's
/// columns can be in several, so it must know before it sends the first. A row held needlessly
/// is released at the end of the same capture ([`rows_to_check`]).
pub(crate) fn hold_ahead(conn: &Connection, turnstile: &WriteTurnstile) -> Result<(), SyncError> {
    ensure_table(conn)?;
    let rows = crate::schema::rows_with_value_over(conn, MAX_ROW_BYTES - 4096)?;
    let _turn = turnstile.acquire();
    for (table, pk) in rows {
        hold(conn, &table, &pk)?;
    }
    Ok(())
}

/// Record which rows are too big and return the changes that can go now. The hold is stored
/// before the caller moves its watermark past the changes left out.
pub(crate) fn hold_back(
    conn: &Connection,
    mut rows: Vec<ChangeRow>,
) -> Result<Vec<ChangeRow>, SyncError> {
    ensure_table(conn)?;
    for r in rows.iter().filter(|r| too_big(r)) {
        hold(conn, &r.table, &r.pk)?;
    }
    if rows_held(conn)?.is_empty() {
        return Ok(rows);
    }
    let me: Option<Vec<u8>> = conn.query_row("SELECT crsql_site_id()", [], |r| r.get(0))?;
    let mut held = conn.prepare("SELECT 1 FROM _yapstack_held_rows WHERE tbl = ?1 AND pk = ?2")?;
    let mut going = Vec::with_capacity(rows.len());
    for r in rows.drain(..) {
        // Another device's part of a held row fitted once, and the hold covers only ours.
        if r.site_id != me || !held.exists(rusqlite::params![r.table, r.pk])? {
            going.push(r);
        }
    }
    Ok(going)
}

fn rows_held(conn: &Connection) -> Result<Vec<HeldRow>, SyncError> {
    Ok(conn
        .prepare("SELECT tbl, pk FROM _yapstack_held_rows ORDER BY tbl, pk")?
        .query_map([], |r| {
            Ok(HeldRow {
                table: r.get(0)?,
                pk: r.get(1)?,
            })
        })?
        .collect::<Result<_, _>>()?)
}

/// The held rows worth looking at: none while the library hasn't changed since last time.
pub(crate) fn rows_to_check(conn: &Connection) -> Result<(i64, Vec<HeldRow>), SyncError> {
    ensure_table(conn)?;
    let version: i64 = conn.query_row("SELECT crsql_db_version()", [], |r| r.get(0))?;
    let checked = state::get_meta(conn, K_CHECKED)?.and_then(|v| v.parse().ok());
    if checked == Some(version) {
        return Ok((version, Vec::new()));
    }
    Ok((version, rows_held(conn)?))
}

pub(crate) fn mark_checked(conn: &Connection, version: i64) -> Result<(), SyncError> {
    state::set_meta(conn, K_CHECKED, &version.to_string())
}

/// Drop the hold and return the row's current changes, or `None` while it is still too big.
pub(crate) fn release(
    conn: &Connection,
    held: &HeldRow,
) -> Result<Option<Vec<ChangeRow>>, SyncError> {
    let rows = read_own_row(conn, &held.table, &held.pk)?;
    if rows.iter().any(too_big) {
        return Ok(None);
    }
    conn.execute(
        "DELETE FROM _yapstack_held_rows WHERE tbl = ?1 AND pk = ?2",
        rusqlite::params![held.table, held.pk],
    )?;
    Ok(Some(rows))
}

/// The rows held back, as `(table, id)`, so the app can name them.
pub fn held_rows(conn: &Connection) -> Result<Vec<(String, String)>, SyncError> {
    ensure_table(conn)?;
    let mut id = conn.prepare("SELECT cell FROM crsql_unpack_columns WHERE package = ?1")?;
    rows_held(conn)?
        .into_iter()
        .map(|h| {
            let id = match id.query_row([&h.pk], |r| r.get(0)).optional()? {
                Some(Value::Text(id)) => id,
                _ => String::new(),
            };
            Ok((h.table, id))
        })
        .collect()
}
