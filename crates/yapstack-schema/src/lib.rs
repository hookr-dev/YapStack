// SPDX-License-Identifier: AGPL-3.0-only
//! The local `yapstack.db` schema (ADR 0014): the numbered migration list, and how
//! a connection to the database is opened. The desktop app and the iPhone library apply
//! them with [`run_migrations`]; external readers open the database read-only through [`open_read_only`].

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

mod device_type;
mod migrations;
pub mod paths;
mod runner;
pub mod search_index;
mod setup_failures;

pub use device_type::DeviceType;
pub use migrations::{migrations, Migration, MigrationKind, SchemaObject};
pub use runner::{recorded_versions, run_migrations, schema_is_in_place, sql_preview};
pub use setup_failures::{created_sync_table, SyncTableSetupFailures};

/// SQL that is true for a `segments` row the user should see: not deleted, not hidden
/// by them, and not hidden by the app unless they chose to show it (ADR 0016). Search,
/// AI context and exports all leave out the rest. v37's triggers spell the same out, and
/// the app's TypeScript has `isVisibleSegment`; `vectors/visible_segments.json` is the
/// contract all three are tested against.
pub const VISIBLE_SEGMENT: &str = "(deleted_at IS NULL AND hidden = 0 \
     AND (auto_hidden_by IS NULL OR keep_visible IS 1))";

/// How long a contended connection waits before giving up with `SQLITE_BUSY`.
/// Matches the sync runtime's generous timeout so a brief writer/reader overlap
/// serializes rather than erroring.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// The tauri-plugin-sql (sqlx) bookkeeping table that records each applied
/// migration, created if missing.
pub const SQLX_MIGRATIONS_DDL: &str = "CREATE TABLE IF NOT EXISTS _sqlx_migrations (
    version BIGINT PRIMARY KEY,
    description TEXT NOT NULL,
    installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    success BOOLEAN NOT NULL,
    checksum BLOB NOT NULL,
    execution_time BIGINT NOT NULL
);";

/// Apply the pragmas the plugin's sqlx pool applied implicitly:
/// - WAL journal mode (concurrent readers + a single writer),
/// - `foreign_keys = ON` (sqlx default; the app relies on `ON DELETE CASCADE`),
/// - a generous `busy_timeout`.
pub fn apply_pragmas(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    // journal_mode returns a row, so use execute_batch which ignores it.
    // foreign_keys must be set outside a transaction (no-op inside one).
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
    Ok(())
}

/// The newest migration version this build knows.
pub fn newest_version() -> i64 {
    migrations().last().map_or(0, |m| m.version)
}

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(
        "the database schema is v{found}, newer than v{newest_known}, the newest this \
         build knows; update YapStack to read it"
    )]
    SchemaTooNew { found: i64, newest_known: i64 },
}

/// Open `path` for reading only, for a process other than the app. Every write
/// through the connection fails. Refuses a database migrated past
/// [`newest_version`], whose tables this build may misread.
pub fn open_read_only(path: &Path) -> Result<Connection, OpenError> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.execute_batch("PRAGMA query_only=ON;")?;
    let found: Option<i64> =
        conn.query_row("SELECT MAX(version) FROM _sqlx_migrations", [], |r| {
            r.get(0)
        })?;
    let newest_known = newest_version();
    match found {
        Some(found) if found > newest_known => Err(OpenError::SchemaTooNew {
            found,
            newest_known,
        }),
        _ => Ok(conn),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh on-disk database with every migration applied and recorded, as the
    /// app leaves it.
    fn migrated_db() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        let conn = Connection::open(&path).unwrap();
        apply_pragmas(&conn).unwrap();
        conn.execute_batch(SQLX_MIGRATIONS_DDL).unwrap();
        for m in migrations() {
            conn.execute_batch(m.sql)
                .unwrap_or_else(|e| panic!("migration v{} failed: {e}", m.version));
            record(&conn, m.version);
        }
        (dir, path)
    }

    fn record(conn: &Connection, version: i64) {
        conn.execute(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
             VALUES (?1, '', 1, x'', 0)",
            [version],
        )
        .unwrap();
    }

    #[test]
    fn migrations_create_the_fts_tables() {
        let (_dir, path) = migrated_db();
        let conn = open_read_only(&path).unwrap();
        for table in [
            "segments_fts",
            "notes_fts",
            "sessions_fts",
            "dictations_fts",
        ] {
            let sql: String = conn
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap_or_else(|e| panic!("{table} missing: {e}"));
            assert!(sql.contains("USING fts5"), "{table} is not FTS5: {sql}");
        }
    }

    /// The query and the search index, which v37's triggers fill, for every state of a line.
    #[test]
    fn visible_segments_match_the_shared_vectors() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../vectors/visible_segments.json")).unwrap();
        let (_dir, path) = migrated_db();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "INSERT INTO sessions (id, title, source, status) \
             VALUES ('s', '', 'Mixed', 'completed')",
        )
        .unwrap();
        let mut expected = Vec::new();
        for (i, case) in cases.iter().enumerate() {
            conn.execute(
                "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
                     chunk_duration_seconds, deleted_at, hidden, auto_hidden_by, keep_visible) \
                 SELECT printf('%02d', ?1), 's', 'Mic', 'budget', ?1, 1, ?2 ->> 'deleted_at', \
                     ?2 ->> 'hidden', ?2 ->> 'auto_hidden_by', ?2 ->> 'keep_visible'",
                rusqlite::params![i as i64, case.to_string()],
            )
            .unwrap();
            if case["visible"] == true {
                expected.push(format!("{i:02}"));
            }
        }
        for sql in [
            format!("SELECT id FROM segments WHERE {VISIBLE_SEGMENT} ORDER BY id"),
            "SELECT segment_id FROM segments_fts ORDER BY 1".to_string(),
        ] {
            let found: Vec<String> = conn
                .prepare(&sql)
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(found, expected, "{sql}");
        }
    }

    #[test]
    fn read_only_connection_refuses_writes() {
        let (_dir, path) = migrated_db();
        let conn = open_read_only(&path).unwrap();
        let err = conn
            .execute(
                "INSERT INTO sessions (id, title, source, status) \
                 VALUES ('s', 't', 'MicOnly', 'completed')",
                [],
            )
            .unwrap_err();
        assert_eq!(
            err.sqlite_error_code(),
            Some(rusqlite::ErrorCode::ReadOnly),
            "{err}"
        );
    }

    #[test]
    fn read_only_open_refuses_a_newer_schema() {
        let (_dir, path) = migrated_db();
        let newer = newest_version() + 1;
        record(&Connection::open(&path).unwrap(), newer);
        match open_read_only(&path) {
            Err(OpenError::SchemaTooNew {
                found,
                newest_known,
            }) => assert_eq!((found, newest_known), (newer, newest_version())),
            other => panic!("expected SchemaTooNew, got {other:?}"),
        }
    }
}
