// SPDX-License-Identifier: AGPL-3.0-only
//! Turning a library into a synced database (SYNC_SPEC §6.1): copy it, convert the copy, and
//! compare the two. Putting the copy in the library's place is up to each app.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use rusqlite::Connection;

use crate::crsqlite::BUSY_TIMEOUT;
use crate::{cascade, relay_history, schema, state, uniqueness, SYNC_SCHEMA_VERSION};

/// Copy the library at `live` to `staging` and hash the copied rows. The library is only read.
pub fn copy_library(live: &Path, staging: &Path) -> Result<RowHashes, String> {
    let live = Connection::open(live).map_err(|e| e.to_string())?;
    let target = staging
        .to_str()
        .ok_or_else(|| "non-UTF8 staging path".to_string())?;
    live.execute("VACUUM INTO ?1", [target]).map_err(|e| {
        remove_db_files(staging); // a full disk leaves part of the copy
        format!("VACUUM INTO staging: {e}")
    })?;
    Connection::open(staging)
        .and_then(|copy| row_hashes(&copy, "main"))
        .map_err(|e| format!("reading the copied rows: {e}"))
}

/// Convert the copy open on `conn` and reset its sync state.
pub fn convert_library(conn: &Connection) -> Result<(), String> {
    schema::crr_migrate(conn).map_err(|e| format!("crr_migrate: {e}"))?;
    // (Bug fix) crr_migrate CRRifies whatever column shape the live copy currently
    // has — on a device whose ledger skipped the column migrations (v13, v14, v31)
    // that is the base-migration shape (13-col segments, 6-col chat_messages). Apply the
    // codified out-of-band ALTERs through the crsql alter dance NOW, while the table
    // is CRR but before it becomes live, so those columns are CRR-tracked instead of
    // being added later by a bare (and swallowed) frontend ALTER that desyncs the
    // clock and quarantines every incoming change for them forever. Idempotent: a
    // long-lived DB that already carries the columns is skipped (schema.rs:329,332).
    schema::apply_out_of_band_alters(conn).map_err(|e| format!("apply_out_of_band_alters: {e}"))?;
    // Trigger-arity self-heal (see `schema::heal_stale_crr_triggers`). The
    // staging copy was just CRRified at its current shape so nothing should be
    // stale here; run it anyway so the cutover can never HAND OFF a broken table.
    heal_crr_trigger_arity(conn);
    cascade::cascade_gc(conn).map_err(|e| format!("cascade_gc: {e}"))?;
    uniqueness::enforce_uniqueness(conn).map_err(|e| format!("enforce_uniqueness: {e}"))?;
    mark_prepared(conn).map_err(|e| e.to_string())?;
    // Uniform state reset: full re-capture/re-push (0) + full re-pull (0). cr-sqlite
    // merge is idempotent/convergent so re-applying pulled changes is safe.
    state::ensure_meta_table(conn).map_err(|e| e.to_string())?;
    state::set_push_watermark(conn, 0).map_err(|e| e.to_string())?;
    state::set_pull_watermark(conn, 0).map_err(|e| e.to_string())?;
    relay_history::reset(conn).map_err(|e| e.to_string())?;
    Ok(())
}

/// Repair any CRR table whose cr-sqlite triggers drifted out of arity with its column
/// list, logging the outcome. Detect-then-heal: on a healthy DB this is a couple of
/// catalog reads per table and heals nothing.
///
/// NON-FATAL by construction. A failure here leaves exactly the pre-existing behaviour
/// (direct UPDATEs on the affected table keep failing) rather than blocking sync
/// startup or aborting a cutover — but it is logged at `error` so it is never silent.
/// Every caller passes a connection with the crsql extension loaded and holding no
/// other open transaction, which is what the begin/commit_alter dance requires.
pub fn heal_crr_trigger_arity(conn: &Connection) {
    match schema::heal_stale_crr_triggers(conn) {
        Ok(healed) if healed.is_empty() => {}
        Ok(healed) => tracing::warn!(
            "sync: rebuilt stale cr-sqlite trigger machinery for {} table(s): {} \
             (direct UPDATEs on them were failing with an arity error)",
            healed.len(),
            healed.join(", ")
        ),
        Err(e) => tracing::error!("sync: crsql trigger-arity self-heal failed: {e}"),
    }
}

fn ensure_prep_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _yapstack_sync_prep(schema_version INTEGER NOT NULL);",
    )
}

fn mark_prepared(conn: &Connection) -> rusqlite::Result<()> {
    ensure_prep_table(conn)?;
    conn.execute("DELETE FROM _yapstack_sync_prep", [])?;
    conn.execute(
        "INSERT INTO _yapstack_sync_prep(schema_version) VALUES (?1)",
        [SYNC_SCHEMA_VERSION as i64],
    )?;
    Ok(())
}

/// `Ok(true)` once the live DB is itself CRR-prepared at the current schema version (the
/// idempotency gate); `Ok(false)` when the probe POSITIVELY establishes it is not.
/// Inspected via a read-only connection — extension-less reads on a CRR DB are safe (A1
/// spike) and never create/mutate anything.
///
/// `Err(cause)` means the probe could not answer at all (metadata error, open failure,
/// busy timeout, unreadable file). That is NOT `false`: answering `false` there would run
/// a full cutover — swapping the file and zeroing the sync watermarks — on a DB that may
/// already be prepared and is merely locked. Every caller must refuse to act on `Err`.
pub fn live_is_crr_prepared(live_db: &Path) -> Result<bool, String> {
    match live_db.try_exists() {
        Ok(true) => {}
        Ok(false) => return Ok(false),
        Err(e) => return Err(format!("cannot stat {}: {e}", live_db.display())),
    }
    let conn = Connection::open_with_flags(
        live_db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(|e| format!("cannot open {} read-only: {e}", live_db.display()))?;
    let _ = conn.busy_timeout(BUSY_TIMEOUT);
    // A missing table is the answer "not prepared" (QueryReturnedNoRows); ANY other
    // sqlite error (busy, not-a-database, I/O) leaves the question open.
    let has_table = |name: &str| -> Result<bool, String> {
        match conn.query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
            [name],
            |_| Ok(()),
        ) {
            Ok(()) => Ok(true),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(e) => Err(format!("probing {} for `{name}`: {e}", live_db.display())),
        }
    };
    if !has_table("sessions__crsql_clock")? || !has_table("_yapstack_sync_prep")? {
        return Ok(false);
    }
    let ver: i64 = match conn.query_row(
        "SELECT schema_version FROM _yapstack_sync_prep LIMIT 1",
        [],
        |r| r.get(0),
    ) {
        Ok(v) => v,
        Err(rusqlite::Error::QueryReturnedNoRows) => 0,
        Err(e) => return Err(format!("reading the sync-prep schema version: {e}")),
    };
    Ok(ver == SYNC_SCHEMA_VERSION as i64)
}

/// The tables a cutover must carry over unchanged: EVERY table in `sqlite_master` except
/// SQLite internals (`sqlite_%`), our own underscore-prefixed bookkeeping
/// (`_sqlx_migrations`, `_yapstack_sync_%`), cr-sqlite's bookkeeping/shadow tables
/// (`crsql_%`, `%__crsql_%`), and the storage behind a search index (`%_fts_%`). Triggers
/// fill that storage, and how many rows it takes depends on the order of the writes, so
/// only the index itself (`%_fts`, one row per indexed item) can be compared.
const USER_TABLES: &str = "type='table' \
    AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
    AND name NOT LIKE '\\_%' ESCAPE '\\' \
    AND name NOT LIKE 'crsql\\_%' ESCAPE '\\' \
    AND name NOT LIKE '%\\_\\_crsql\\_%' ESCAPE '\\' \
    AND name NOT LIKE '%\\_fts\\_%' ESCAPE '\\'";

/// Per-user-table row counts (F5) over [`USER_TABLES`]. This is the swap's data-preservation
/// oracle — identical before and after the cutover — and is broader than
/// a count of the CRR tables alone, so a dropped/renamed local
/// table is caught too. Sorted for a stable comparison. [`row_hashes`] covers what a count
/// can't: an edit that only reached the old file.
pub fn all_user_table_row_counts(db: &Path) -> rusqlite::Result<Vec<(String, i64)>> {
    let conn = Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )?;
    let _ = conn.busy_timeout(BUSY_TIMEOUT);
    let names: Vec<String> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT name FROM sqlite_master WHERE {USER_TABLES}"
        ))?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut out = Vec::new();
    for t in names {
        let n: i64 = conn.query_row(&format!("SELECT count(*) FROM \"{t}\""), [], |r| r.get(0))?;
        out.push((t, n));
    }
    out.sort();
    Ok(out)
}

/// A hash of every row in the [`USER_TABLES`], by table and rowid. The search indexes are
/// left out: they follow their tables through triggers.
pub type RowHashes = BTreeMap<String, BTreeMap<i64, u64>>;

/// Read [`RowHashes`] from the attached database `db`. Each table is read once from start to
/// end, so even a very large library takes about a second.
pub fn row_hashes(conn: &Connection, db: &str) -> rusqlite::Result<RowHashes> {
    let names = conn
        .prepare(&format!(
            "SELECT name FROM {db}.sqlite_master \
             WHERE {USER_TABLES} AND sql NOT LIKE 'CREATE VIRTUAL%'"
        ))?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut tables = RowHashes::new();
    for name in names {
        let mut stmt = conn.prepare(&format!("SELECT rowid, * FROM {db}.\"{name}\""))?;
        let columns = stmt.column_count();
        let mut rows = stmt.query([])?;
        let mut hashes = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let mut hasher = DefaultHasher::new();
            for i in 1..columns {
                match row.get_ref(i)? {
                    ValueRef::Null => 0u8.hash(&mut hasher),
                    ValueRef::Integer(v) => (1u8, v).hash(&mut hasher),
                    ValueRef::Real(v) => (2u8, v.to_bits()).hash(&mut hasher),
                    ValueRef::Text(v) => (3u8, v).hash(&mut hasher),
                    ValueRef::Blob(v) => (4u8, v).hash(&mut hasher),
                }
            }
            hashes.insert(row.get(0)?, hasher.finish());
        }
        tables.insert(name, hashes);
    }
    Ok(tables)
}

/// Remove a DB file plus its `-wal`, `-shm` and `-journal` (best-effort).
pub fn remove_db_files(db: &Path) {
    let _ = std::fs::remove_file(db);
    remove_sidecars(db);
    let mut journal = db.as_os_str().to_owned();
    journal.push("-journal");
    let _ = std::fs::remove_file(PathBuf::from(journal));
}

/// Remove only the `-wal`/`-shm` sidecars for `db` (best-effort). Not the `-journal`: `db`
/// stays, and may need one to be readable.
pub fn remove_sidecars(db: &Path) {
    for ext in ["-wal", "-shm"] {
        let mut s = db.as_os_str().to_owned();
        s.push(ext);
        let _ = std::fs::remove_file(PathBuf::from(s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CrsqlDb;

    /// A library can carry how far a sync got, as one restored from a backup does. Kept, it
    /// would skip everything the relay already has.
    #[test]
    fn a_converted_library_starts_over_with_the_relay() {
        let db = CrsqlDb::open_in_memory().unwrap();
        let conn = db.conn();
        state::ensure_meta_table(conn).unwrap();
        state::set_pull_watermark(conn, 7).unwrap();
        state::set_push_watermark(conn, 9).unwrap();
        state::set_meta(conn, "pull_anchor", "somewhere").unwrap();

        convert_library(conn).unwrap();
        assert_eq!(state::pull_watermark(conn).unwrap(), 0);
        assert_eq!(state::push_watermark(conn).unwrap(), 0);
        assert_eq!(state::get_meta(conn, "pull_anchor").unwrap(), None);
    }
}
