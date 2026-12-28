// SPDX-License-Identifier: AGPL-3.0-only
use std::cell::RefCell;

use rusqlite::types::Value as SqlValue;

use super::*;
use crate::migrations;

/// A connection opened as the app opens its writer.
struct ManagedConn {
    #[cfg(feature = "sync")]
    inner: yapstack_sync::CrsqlDb,
    #[cfg(not(feature = "sync"))]
    inner: Connection,
}

impl ManagedConn {
    fn conn(&self) -> &Connection {
        #[cfg(feature = "sync")]
        return self.inner.conn();
        #[cfg(not(feature = "sync"))]
        &self.inner
    }
}

fn open_managed(path: &std::path::Path) -> rusqlite::Result<ManagedConn> {
    #[cfg(feature = "sync")]
    let inner = yapstack_sync::CrsqlDb::open(path).unwrap();
    #[cfg(not(feature = "sync"))]
    let inner = Connection::open(path)?;
    let conn = ManagedConn { inner };
    crate::apply_pragmas(conn.conn())?;
    Ok(conn)
}

/// The versions a run went on without.
struct Failures(RefCell<Vec<Migration>>);

impl Failures {
    fn new() -> Self {
        Self(RefCell::new(Vec::new()))
    }

    #[cfg(feature = "sync")]
    fn tables(&self) -> Vec<&'static str> {
        let failed = self.0.borrow();
        failed
            .iter()
            .filter_map(|m| match m.kind {
                MigrationKind::CreateSyncTable { table } => Some(table),
                _ => None,
            })
            .collect()
    }
}

/// Every migration, going on past one that fails, as the desktop does.
fn run_migrations(conn: &Connection) -> rusqlite::Result<Vec<i64>> {
    run_migrations_list(conn, &migrations())
}

fn run_migrations_list(conn: &Connection, list: &[Migration]) -> rusqlite::Result<Vec<i64>> {
    run_migrations_list_with(conn, list, &Failures::new())
}

fn run_migrations_list_with(
    conn: &Connection,
    list: &[Migration],
    failures: &Failures,
) -> rusqlite::Result<Vec<i64>> {
    failures.0.borrow_mut().clear();
    super::run_migrations(conn, list, &|_, _| Ok(()), |m, _| {
        failures.0.borrow_mut().push(*m);
        Ok(())
    })
}

fn apply_migration(conn: &Connection, m: &Migration) -> rusqlite::Result<()> {
    super::apply_migration(conn, m, &|_, _| Ok(()))
}

#[cfg(feature = "sync")]
fn record_if_schema_present(conn: &Connection, m: &Migration) -> bool {
    super::record_if_schema_present(conn, m, &|_, _| Ok(()))
}

fn temp_db() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    (dir, path)
}

/// Every migration version in list order. Read from the list rather than
/// hardcoded so adding a migration needs no test edit.
fn all_versions() -> Vec<i64> {
    migrations().iter().map(|m| m.version).collect()
}

/// What a pre-v31 DB applies on upgrade: every later migration, with v31
/// recorded instead of applied when the column is already there.
fn versions_from_31(column_present: bool) -> Vec<i64> {
    all_versions()
        .into_iter()
        .filter(|&v| v > 31 || (v == 31 && !column_present))
        .collect()
}

#[test]
fn migrations_apply_all_on_fresh_db() {
    let (_dir, path) = temp_db();
    let conn = Connection::open(&path).unwrap();
    let applied = run_migrations(&conn).unwrap();
    assert_eq!(applied, all_versions());
    // Bookkeeping recorded.
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM _sqlx_migrations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, all_versions().len() as i64);
    // Core tables exist.
    for t in ["sessions", "segments", "notes", "chat_messages", "tags"] {
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?",
                [t],
                |_| Ok(()),
            )
            .is_ok();
        assert!(exists, "table {t} should exist after migration");
    }
}

#[test]
fn migrations_are_idempotent_second_run_is_noop() {
    let (_dir, path) = temp_db();
    let conn = Connection::open(&path).unwrap();
    run_migrations(&conn).unwrap();
    let applied2 = run_migrations(&conn).unwrap();
    assert!(applied2.is_empty(), "second run must apply nothing");
}

#[test]
fn migrations_respect_existing_sqlx_bookkeeping() {
    // Simulate a DB migrated by the OLD tauri-plugin-sql path: the sqlx
    // bookkeeping table records every version as applied, but we do NOT
    // create the actual tables. The runner must SKIP all of them (respecting
    // recorded state), proving a user's DB never re-runs old migrations.
    let (_dir, path) = temp_db();
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE _sqlx_migrations (
            version BIGINT PRIMARY KEY,
            description TEXT NOT NULL,
            installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            success BOOLEAN NOT NULL,
            checksum BLOB NOT NULL,
            execution_time BIGINT NOT NULL
        );",
    )
    .unwrap();
    for v in all_versions() {
        conn.execute(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
             VALUES (?, 'preexisting', 1, x'', 0)",
            [v],
        )
        .unwrap();
    }
    let applied = run_migrations(&conn).unwrap();
    assert!(applied.is_empty(), "recorded versions must not re-run");
    // Proof it truly skipped: sessions table was never created.
    let exists: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='sessions'",
            [],
            |_| Ok(()),
        )
        .is_ok();
    assert!(!exists, "skipped migrations must not have created tables");
}

#[test]
fn migrations_apply_only_missing_versions() {
    let (_dir, path) = temp_db();
    let conn = Connection::open(&path).unwrap();
    // First run applies everything.
    run_migrations(&conn).unwrap();
    // Delete the record for v15 to simulate a partially-migrated DB; the
    // table stays (v15 is idempotent) so re-applying is safe.
    conn.execute("DELETE FROM _sqlx_migrations WHERE version = 15", [])
        .unwrap();
    let applied = run_migrations(&conn).unwrap();
    assert_eq!(applied, vec![15], "only the missing version re-runs");
}

/// A3 migration ownership: on a CRR-prepared DB, a single `ALTER TABLE
/// <sync_table>` migration is routed through cr-sqlite's begin/commit_alter, so
/// the alter succeeds, is recorded, AND the CRR clock shadow table survives (a
/// bare ALTER would desync it). A non-sync-table migration is applied plainly.
#[cfg(feature = "sync")]
#[test]
fn crr_prepared_alter_on_sync_table_routes_through_crsql_alter() {
    let (_dir, path) = temp_db();
    // Fresh CRR-capable connection; apply the real schema, then CRRify it.
    let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
    let conn = db.conn();
    run_migrations(conn).unwrap();
    // Mirror the frontend db.ts out-of-band ALTERs (the columns rebuild_body
    // expects), skipping any already present in the migrated schema.
    for (table, col, coldef) in yapstack_sync::schema::OUT_OF_BAND_ALTERS {
        if !yapstack_sync::schema::column_exists(conn, table, col).unwrap() {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {coldef};"))
                .unwrap();
        }
    }
    yapstack_sync::schema::crr_migrate(conn).unwrap();
    assert!(yapstack_sync::schema::is_crr(conn, "segments").unwrap());

    // A synthetic v900 migration: a single ALTER on a synced table.
    let alter = Migration {
        version: 900,
        description: "test: add column to a CRR sync table",
        sql: "ALTER TABLE segments ADD COLUMN a3_test_col TEXT",
        kind: MigrationKind::Plain,
        schema_effects: &[],
    };
    // A synthetic v901 migration: touches a NON-sync table (applied plainly).
    let plain = Migration {
        version: 901,
        description: "test: create a local (non-sync) table",
        sql: "CREATE TABLE a3_local (id TEXT PRIMARY KEY)",
        kind: MigrationKind::Plain,
        schema_effects: &[],
    };
    let applied = run_migrations_list(conn, &[alter, plain]).unwrap();
    assert_eq!(applied, vec![900, 901]);

    // The column landed and the CRR clock shadow table still exists (proof the
    // ALTER went through crsql_alter, not a bare ALTER that would drop the clock).
    assert!(yapstack_sync::schema::column_exists(conn, "segments", "a3_test_col").unwrap());
    assert!(
        yapstack_sync::schema::is_crr(conn, "segments").unwrap(),
        "CRR clock must survive the wrapped ALTER"
    );
    // A write to the altered CRR table still captures to crsql_changes.
    conn.execute(
        "INSERT INTO segments (id, session_id, a3_test_col) VALUES ('x', 's', 'v')",
        [],
    )
    .unwrap();
    let changes: i64 = conn
        .query_row("SELECT count(*) FROM crsql_changes", [], |r| r.get(0))
        .unwrap();
    assert!(changes > 0, "CRR clock must record the post-alter write");
    // The plain migration created the local table.
    let exists: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='a3_local'",
            [],
            |_| Ok(()),
        )
        .is_ok();
    assert!(exists);
}

/// F3 enforcement: a multi-statement migration that touches a sync table on a
/// CRR-prepared DB must FAIL LOUDLY (not be applied plainly, which would desync
/// the cr-sqlite clock). Nothing from the migration lands.
#[cfg(feature = "sync")]
#[test]
fn crr_multi_statement_sync_table_migration_fails_loudly_and_applies_nothing() {
    let (_dir, path) = temp_db();
    let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
    let conn = db.conn();
    run_migrations(conn).unwrap();
    for (table, col, coldef) in yapstack_sync::schema::OUT_OF_BAND_ALTERS {
        if !yapstack_sync::schema::column_exists(conn, table, col).unwrap() {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {coldef};"))
                .unwrap();
        }
    }
    yapstack_sync::schema::crr_migrate(conn).unwrap();
    assert!(yapstack_sync::schema::is_crr(conn, "sessions").unwrap());

    // A multi-statement migration that touches a sync table: unsafe on a CRR DB.
    let bad = Migration {
        version: 950,
        description: "test: unsafe multi-statement sync-table change",
        sql: "ALTER TABLE sessions ADD COLUMN f3_bad TEXT; CREATE INDEX ix_f3 ON sessions(f3_bad)",
        kind: MigrationKind::Plain,
        schema_effects: &[],
    };
    // apply_migration surfaces the loud, named error.
    let err = apply_migration(conn, &bad).expect_err("must refuse");
    let msg = err.to_string();
    assert!(msg.contains("v950"), "names the migration: {msg}");
    assert!(msg.contains("sessions"), "names the table: {msg}");
    assert!(msg.contains("Refusing to apply"), "loud refusal: {msg}");

    // run_migrations_list swallows the failure (skip-and-log) but applies NOTHING:
    // no column, no bookkeeping row.
    let applied = run_migrations_list(conn, &[bad]).unwrap();
    assert!(applied.is_empty(), "nothing applied");
    assert!(
        !yapstack_sync::schema::column_exists(conn, "sessions", "f3_bad").unwrap(),
        "the unsafe column must not exist"
    );
    let recorded: bool = conn
        .query_row(
            "SELECT 1 FROM _sqlx_migrations WHERE version = 950",
            [],
            |_| Ok(()),
        )
        .is_ok();
    assert!(!recorded, "no bookkeeping row for the refused migration");
    // CRR clock intact (nothing corrupted it).
    assert!(yapstack_sync::schema::is_crr(conn, "sessions").unwrap());
}

/// The failure-log preview keeps the leading verb + target table, collapses the
/// multi-line formatting `db.ts` writes its statements in, and truncates.
#[test]
fn sql_preview_keeps_verb_and_target_and_truncates() {
    let sql = "UPDATE segments\n     SET original_text = CASE WHEN original_text IS NULL \
               THEN text ELSE original_text END,\n         text = $1\n     WHERE id = $2";
    let preview = sql_preview(sql);
    assert!(
        preview.starts_with("UPDATE segments SET original_text"),
        "verb + target must survive: {preview}"
    );
    assert!(
        preview.ends_with('…'),
        "long statement must be marked truncated"
    );
    assert_eq!(
        preview.chars().count(),
        SQL_LOG_PREVIEW_CHARS + 1,
        "budget + the ellipsis marker"
    );
}

/// A short statement is logged whole, with no truncation marker.
#[test]
fn sql_preview_passes_short_statements_through() {
    assert_eq!(sql_preview("SELECT 1"), "SELECT 1");
    assert_eq!(sql_preview("  DELETE FROM   tags\n"), "DELETE FROM tags");
    assert_eq!(sql_preview(""), "");
}

/// PII guard: the preview is derived from statement TEXT only. Bound values are
/// never passed to it, and a `$N` placeholder is all that ever reaches the log —
/// this pins the property that user content cannot leak through this seam.
#[test]
fn sql_preview_carries_placeholders_not_values() {
    let preview = sql_preview("UPDATE segments SET text = $1 WHERE id = $2");
    assert!(preview.contains("$1"), "placeholder is kept: {preview}");
    assert!(
        !preview.contains("secret"),
        "nothing but the statement text is in scope"
    );
}

// ── ADR 0006 §2: synced-table indexes survive cutover (I-NT2) ──────────────

/// Tables whose index set I-NT2 covers. Hardcoded (not `SYNC_TABLES`) so the
/// non-sync build runs the same assertions.
const SYNCED: &[&str] = &[
    "sessions",
    "segments",
    "notes",
    "note_versions",
    "folders",
    "session_folders",
    "chat_messages",
    "dictation_history",
    "tags",
    "session_tags",
    "session_audio_parts",
    "shares",
];

/// Declared indexes on synced tables as `name|table|unique|partial|col:desc:coll,…`,
/// sorted. Shape, not SQL text, so `IF NOT EXISTS` spellings compare equal.
fn synced_index_set(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT m.name, m.tbl_name, il.\"unique\", il.partial, \
                    (SELECT group_concat(x.name || ':' || x.\"desc\" || ':' || x.coll, ',') FROM \
                       (SELECT * FROM pragma_index_xinfo(m.name) WHERE key = 1 \
                        ORDER BY seqno) x) \
             FROM sqlite_master m \
             JOIN pragma_index_list(m.tbl_name) il ON il.name = m.name \
             WHERE m.type = 'index' AND m.sql IS NOT NULL ORDER BY m.name",
        )
        .unwrap();
    stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, Option<String>>(4)?.unwrap_or_default(),
        ))
    })
    .unwrap()
    .map(|x| x.unwrap())
    .filter(|(_, t, ..)| SYNCED.contains(&t.as_str()))
    .map(|(n, t, u, p, c)| format!("{n}|{t}|{u}|{p}|{c}"))
    .collect()
}

/// The fresh, never-synced reference: the whole migration chain on a plain DB.
fn fresh_index_set() -> Vec<String> {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();
    synced_index_set(&conn)
}

fn migrations_below(v: i64) -> Vec<Migration> {
    migrations().into_iter().filter(|m| m.version < v).collect()
}

fn sync_index(version: i64, sql: &'static str) -> Migration {
    Migration {
        version,
        description: "test: sync index",
        sql,
        kind: MigrationKind::SyncIndex,
        schema_effects: &[],
    }
}

/// v18 covers every secondary index the chain declares on a synced table, so
/// it alone can rebuild the set (and the list can't silently fall behind).
#[test]
fn v18_redeclares_every_synced_table_secondary_index() {
    let fresh = fresh_index_set();
    assert_eq!(fresh.len(), 19, "fresh synced-table indexes: {fresh:#?}");
    let conn = Connection::open_in_memory().unwrap();
    run_migrations_list(&conn, &migrations_below(18)).unwrap();
    for name in fresh.iter().map(|r| r.split('|').next().unwrap()) {
        conn.execute_batch(&format!("DROP INDEX {name};")).unwrap();
    }
    assert!(synced_index_set(&conn).is_empty());
    let applied = run_migrations(&conn).unwrap();
    assert!(applied.contains(&18));
    assert_eq!(synced_index_set(&conn), fresh);
}

/// Non-CRR DB unchanged: on a DB that never synced v18 is a no-op that records
/// itself.
#[test]
fn v18_is_a_no_op_on_a_non_crr_db() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations_list(&conn, &migrations_below(18)).unwrap();
    let before = synced_index_set(&conn);
    let applied = run_migrations(&conn).unwrap();
    assert!(applied.contains(&18), "v18 recorded: {applied:?}");
    assert_eq!(synced_index_set(&conn), before);
}

/// Every declared UNIQUE index is refused, even one over exactly the PK: the
/// vendored cr-sqlite rejects any unique index whose origin isn't `pk`
/// (`tableinfo.rs`), so it would break later wrapped ALTERs and trigger heal, and
/// cutover drops UNIQUE indexes anyway. Refused on a plain DB too, so a fresh DB
/// can never hold an index cutover would drop. The validator also refuses
/// anything that isn't a guarded index statement.
#[test]
fn sync_index_refuses_unique_and_non_index_sql() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();
    let bad = [
        // UNIQUE, in every shape (non-PK, PK, PK-as-expression, PK with COLLATE).
        sync_index(960, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON tags(color)"),
        sync_index(961, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON sessions(id)"),
        sync_index(962, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON sessions(id + 0)"),
        sync_index(963, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON sessions(id COLLATE NOCASE)"),
        sync_index(964, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON session_tags(tag_id, session_id)"),
        sync_index(965, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON tags(lower(name))"),
        // Missing IF NOT EXISTS.
        sync_index(966, "CREATE INDEX idx_no_guard ON sessions(title)"),
        // A non-index statement.
        sync_index(967, "ALTER TABLE sessions ADD COLUMN nope TEXT"),
        // Multiple statements, one of them not an index.
        sync_index(968, "CREATE INDEX IF NOT EXISTS idx_ok ON sessions(title); DROP TABLE tags"),
        // Comments hiding a second statement.
        sync_index(969, "CREATE INDEX IF NOT EXISTS idx_ok ON sessions(title); /* x */ DROP TABLE tags"),
        sync_index(970, "CREATE INDEX IF NOT EXISTS idx_ok ON sessions(title) -- ; DROP TABLE tags"),
        sync_index(971, "CREATE INDEX IF NOT EXISTS idx_ok ON sessions(title) /* ; */"),
        // Trailing junk after the key list that isn't a WHERE clause.
        sync_index(972, "CREATE INDEX IF NOT EXISTS idx_ok ON sessions(title) junk"),
        // A DROP that the same migration doesn't re-create.
        sync_index(973, "DROP INDEX IF EXISTS idx_sessions_created"),
        sync_index(974, "DROP INDEX idx_sessions_created; CREATE INDEX IF NOT EXISTS idx_sessions_created ON sessions(created_at DESC)"),
        // Names must be bare `idx_*` identifiers: no quotes, no schema prefix, no
        // cr-sqlite internals.
        sync_index(975, "CREATE INDEX IF NOT EXISTS \"idx_q\" ON sessions(title)"),
        sync_index(976, "CREATE INDEX IF NOT EXISTS main.idx_q ON sessions(title)"),
        sync_index(977, "CREATE INDEX IF NOT EXISTS ix_q ON sessions(title)"),
        sync_index(978, "CREATE INDEX IF NOT EXISTS idx_q ON \"sessions\"(title)"),
        sync_index(979, "CREATE INDEX IF NOT EXISTS idx_q ON main.sessions(title)"),
        sync_index(990, "DROP INDEX IF EXISTS main.idx_sessions_created; CREATE INDEX IF NOT EXISTS \"main.idx_sessions_created\" ON sessions(title)"),
        sync_index(991, "DROP INDEX IF EXISTS sessions__crsql_pks_pks; CREATE INDEX IF NOT EXISTS sessions__crsql_pks_pks ON sessions(id)"),
        sync_index(992, "DROP INDEX IF EXISTS idx__crsql_x; CREATE INDEX IF NOT EXISTS idx__crsql_x ON sessions(id)"),
        // A DROP target on another table than its re-create.
        sync_index(993, "DROP INDEX IF EXISTS idx_sessions_created; CREATE INDEX IF NOT EXISTS idx_sessions_created ON segments(created_at)"),
        // A DROP target that is a UNIQUE index (created below).
        sync_index(994, "DROP INDEX IF EXISTS idx_u_existing; CREATE INDEX IF NOT EXISTS idx_u_existing ON tags(color)"),
        // A name another table's index has: `IF NOT EXISTS` would make it a no-op.
        sync_index(995, "CREATE INDEX IF NOT EXISTS idx_sessions_created ON segments(created_at)"),
    ];
    conn.execute_batch("CREATE UNIQUE INDEX idx_u_existing ON tags(color);")
        .unwrap();
    let before = synced_index_set(&conn);
    for m in &bad {
        let err = apply_migration(&conn, m).expect_err("must refuse");
        assert!(
            err.to_string().contains("Refusing to apply"),
            "v{}: {err}",
            m.version
        );
        // The DROP-target cases are refused by the target check itself.
        if [993, 994].contains(&m.version) {
            assert!(
                err.to_string().contains("may be dropped"),
                "v{}: {err}",
                m.version
            );
        }
    }
    assert!(run_migrations_list(&conn, &bad).unwrap().is_empty());
    assert!(table_exists_for_test(&conn, "tags"));
    assert!(!yapstack_column_exists(&conn, "sessions", "nope"));
    assert_eq!(
        synced_index_set(&conn),
        before,
        "nothing refused touched an index"
    );
    let ok = [
        sync_index(980, "CREATE INDEX IF NOT EXISTS idx_q ON sessions (title COLLATE NOCASE, created_at DESC) WHERE status = 'done'"),
        sync_index(981, "DROP INDEX IF EXISTS idx_q; CREATE INDEX IF NOT EXISTS idx_q ON sessions(title)"),
    ];
    assert_eq!(run_migrations_list(&conn, &ok).unwrap(), vec![980, 981]);
    assert!(synced_index_set(&conn).contains(&"idx_q|sessions|0|0|title:0:BINARY".to_string()));
}

fn yapstack_column_exists(conn: &Connection, t: &str, c: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2",
        [t, c],
        |_| Ok(()),
    )
    .is_ok()
}

/// `IF NOT EXISTS` matches on the name only, so a DB holding an older-shape
/// `idx_chat_messages_session` (v7's `(session_id, created_at)`) would keep it.
/// v18 drops and re-creates the two indexes whose shape has history, so both end
/// in the fresh shape whatever the DB held.
#[test]
fn v18_replaces_a_wrong_shape_index_of_the_same_name() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations_list(&conn, &migrations_below(18)).unwrap();
    conn.execute_batch(
        "DROP INDEX idx_chat_messages_session; \
         CREATE INDEX idx_chat_messages_session ON chat_messages(session_id, created_at ASC); \
         DROP INDEX idx_tags_name; \
         CREATE INDEX idx_tags_name ON tags(name COLLATE BINARY);",
    )
    .unwrap();
    run_migrations(&conn).unwrap();
    assert_eq!(synced_index_set(&conn), fresh_index_set());
}

fn table_exists_for_test(conn: &Connection, t: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
        [t],
        |_| Ok(()),
    )
    .is_ok()
}

/// Prepare a CRR DB the way cutover does: the given migrations, the db.ts
/// out-of-band columns, then `crr_migrate`.
#[cfg(feature = "sync")]
fn cut_over(conn: &Connection, migrations: &[Migration]) {
    run_migrations_list(conn, migrations).unwrap();
    for (table, col, coldef) in yapstack_sync::schema::OUT_OF_BAND_ALTERS {
        if !yapstack_sync::schema::column_exists(conn, table, col).unwrap() {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {coldef};"))
                .unwrap();
        }
    }
    yapstack_sync::schema::crr_migrate(conn).unwrap();
    assert!(yapstack_sync::schema::is_crr(conn, "sessions").unwrap());
}

#[cfg(feature = "sync")]
fn assert_crr_triggers_fresh(conn: &Connection) {
    for t in yapstack_sync::schema::crr_tables(conn).unwrap() {
        assert!(
            !yapstack_sync::schema::crr_triggers_are_stale(conn, &t).unwrap(),
            "{t}: CRR triggers must not go stale"
        );
    }
}

/// I-NT2, the owner's case: a DB cut over by a build that dropped the indexes
/// (simulated by dropping them after cutover) gets the full fresh set back from
/// v18, through the SyncIndex path, without staling any CRR trigger.
#[cfg(feature = "sync")]
#[test]
fn v18_restores_the_fresh_index_set_on_a_db_cut_over_without_indexes() {
    let (_dir, path) = temp_db();
    let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
    let conn = db.conn();
    cut_over(conn, &migrations_below(18));
    let legacy: Vec<String> = synced_index_set(conn)
        .iter()
        .map(|r| r.split('|').next().unwrap().to_string())
        .collect();
    for name in &legacy {
        conn.execute_batch(&format!("DROP INDEX {name};")).unwrap();
    }
    // What the pre-fix cutover left, plus the two db.ts re-creates at boot.
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_chat_messages_send \
           ON chat_messages(context_key, send_id, sequence); \
         CREATE INDEX IF NOT EXISTS idx_audio_parts_session \
           ON session_audio_parts(session_id, part_index);",
    )
    .unwrap();
    assert_eq!(synced_index_set(conn).len(), 2);

    let applied = run_migrations(conn).unwrap();
    assert_eq!(applied.first(), Some(&18), "v18 is pending, and it applies");
    assert!(
        applied[1..].iter().all(|&v| v > 31),
        "v19–v31 apply nothing here; only later migrations follow: {applied:?}"
    );
    assert_eq!(synced_index_set(conn), fresh_index_set());
    assert_crr_triggers_fresh(conn);
    // Writes still capture after the index restore.
    conn.execute(
        "INSERT INTO sessions (id, source) VALUES ('s18', 'Mic')",
        [],
    )
    .unwrap();
    let n: i64 = conn
        .query_row(
            "SELECT count(*) FROM crsql_changes WHERE \"table\" = 'sessions'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(n > 0);
    assert_hot_queries_use_indexes(conn);
}

/// The planner uses the restored indexes for the app's hot lookups, including
/// `getTagByName` (`lib/db.ts`), whose explicit `COLLATE NOCASE` needs a NOCASE
/// index even after cutover left the `tags.name` column BINARY.
#[cfg(feature = "sync")]
fn assert_hot_queries_use_indexes(conn: &Connection) {
    for (q, want) in [
        (
            "SELECT * FROM segments WHERE session_id = 's18'",
            "idx_segments_",
        ),
        (
            "SELECT * FROM sessions ORDER BY created_at DESC",
            "idx_sessions_created",
        ),
        (
            "SELECT * FROM tags WHERE name = 'Work' COLLATE NOCASE LIMIT 1",
            "idx_tags_name",
        ),
    ] {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {q}")).unwrap();
        let plan: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        assert!(
            plan.iter().any(|d| d.contains("INDEX") && d.contains(want)),
            "{q} must use {want}: {plan:?}"
        );
    }
}

/// I-NT2, the forward case: every DB cut over from here on (before or after
/// v18) keeps the fresh index set through cutover itself.
#[cfg(feature = "sync")]
#[test]
fn cutover_keeps_the_fresh_index_set() {
    for upto in [18, i64::MAX] {
        let (_dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        cut_over(conn, &migrations_below(upto));
        run_migrations(conn).unwrap();
        assert_eq!(
            synced_index_set(conn),
            fresh_index_set(),
            "cut over below v{upto}"
        );
        assert_crr_triggers_fresh(conn);
        assert_hot_queries_use_indexes(conn);
    }
}

/// On a CRR DB a SyncIndex migration bypasses the "names a sync table" refusal
/// (a Plain one with the same SQL is refused), and a UNIQUE index (even over the
/// PK) is refused before it can reach a CRR table.
#[cfg(feature = "sync")]
#[test]
fn sync_index_on_a_crr_db_applies_plainly_and_refuses_unique() {
    let (_dir, path) = temp_db();
    let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
    let conn = db.conn();
    cut_over(conn, &migrations());
    let sql = "CREATE INDEX IF NOT EXISTS idx_title ON sessions(title)";
    let plain = Migration {
        version: 980,
        description: "test: plain index on a sync table",
        sql,
        kind: MigrationKind::Plain,
        schema_effects: &[],
    };
    assert!(
        apply_migration(conn, &plain).is_err(),
        "Plain is refused on a CRR table"
    );
    assert_eq!(
        run_migrations_list(conn, &[sync_index(981, sql)]).unwrap(),
        vec![981]
    );
    assert!(synced_index_set(conn)
        .iter()
        .any(|r| r.starts_with("idx_title|")));
    let unique = sync_index(
        982,
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON notes(session_id)",
    );
    assert!(apply_migration(conn, &unique).is_err());
    let pk_unique = sync_index(
        984,
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_pk ON sessions(id)",
    );
    assert!(
        apply_migration(conn, &pk_unique).is_err(),
        "cr-sqlite rejects a non-pk-origin UNIQUE"
    );
    let local = sync_index(
        983,
        "CREATE INDEX IF NOT EXISTS idx_l ON _sqlx_migrations(description)",
    );
    assert!(
        apply_migration(conn, &local).is_err(),
        "SyncIndex is for sync tables"
    );
    assert_crr_triggers_fresh(conn);
}

// ── Bookkeeping for migrations whose schema was put in place out of band ──

fn recorded_versions(conn: &Connection) -> Vec<i64> {
    let mut stmt = conn
        .prepare("SELECT version FROM _sqlx_migrations ORDER BY version")
        .unwrap();
    stmt.query_map([], |r| r.get::<_, i64>(0))
        .unwrap()
        .map(|x| x.unwrap())
        .collect()
}

fn forget_versions(conn: &Connection, versions: &[i64]) {
    for v in versions {
        conn.execute("DELETE FROM _sqlx_migrations WHERE version = ?1", [v])
            .unwrap();
    }
}

/// A dev DB whose `_sqlx_migrations` history skipped v11–v14 while their schema
/// landed anyway (the misaligned-history case the pre-v31 renderer patches
/// covered). None
/// of the four can re-run cleanly (`tags` exists, `tool_calls` is a duplicate
/// column…), so each one used to fail and stay unrecorded on every boot. Every
/// object they create is present, so the runner records them.
#[test]
fn migrations_record_failed_versions_whose_schema_is_already_present() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();
    forget_versions(&conn, &[11, 12, 13, 14]);

    let applied = run_migrations(&conn).unwrap();
    assert!(applied.is_empty(), "nothing was applied: {applied:?}");
    assert_eq!(recorded_versions(&conn), all_versions());
    assert!(run_migrations(&conn).unwrap().is_empty());
}

/// A migration that fails while any object it creates is missing stays
/// unrecorded, so a DB really missing that schema keeps the loud error.
#[test]
fn failed_migration_with_missing_schema_stays_unrecorded() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();
    forget_versions(&conn, &[12]);
    // v12 fails on `segments_fts` (already exists) while `sessions_fts` is gone.
    conn.execute_batch("DROP TABLE sessions_fts;").unwrap();

    run_migrations(&conn).unwrap();
    assert!(!recorded_versions(&conn).contains(&12));
    assert!(!table_exists_for_test(&conn, "sessions_fts"));

    // A failing migration that declares no schema effects is never recorded,
    // even when what it would create exists.
    let undeclared = Migration {
        version: 940,
        description: "test: fails, declares nothing",
        sql: "CREATE TABLE tags (id TEXT PRIMARY KEY)",
        kind: MigrationKind::Plain,
        schema_effects: &[],
    };
    assert!(run_migrations_list(&conn, &[undeclared])
        .unwrap()
        .is_empty());
    assert!(!recorded_versions(&conn).contains(&940));
}

/// A failed migration with any one declared column, index or trigger missing
/// stays unrecorded.
#[test]
fn failed_migration_with_a_missing_object_stays_unrecorded() {
    let cases: &[(i64, &str)] = &[
        (11, "ALTER TABLE tags DROP COLUMN color;"),
        (11, "ALTER TABLE session_tags DROP COLUMN confidence;"),
        (11, "DROP INDEX idx_session_tags_tag;"),
        (12, "DROP TRIGGER notes_au;"),
        (14, "ALTER TABLE chat_messages DROP COLUMN status;"),
        (14, "DROP INDEX idx_chat_messages_send;"),
    ];
    let mut wrongly_recorded = Vec::new();
    for (v, damage) in cases {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        forget_versions(&conn, &[*v]);
        conn.execute_batch(damage).unwrap();
        run_migrations(&conn).unwrap();
        if recorded_versions(&conn).contains(v) {
            wrongly_recorded.push(format!("v{v} after `{damage}`"));
        }
    }
    assert!(wrongly_recorded.is_empty(), "{wrongly_recorded:#?}");
}

/// Every object in a sqlite_master/table_info snapshot, keyed the way
/// [`render_effect`] keys a declaration. FTS shadow tables (and the bookkeeping
/// table) are left out: they're the virtual table's internals.
fn schema_snapshot(conn: &Connection) -> std::collections::BTreeSet<String> {
    let rows: Vec<(String, String, Option<String>)> = conn
        .prepare(
            "SELECT type, name, sql FROM sqlite_master \
             WHERE name NOT LIKE 'sqlite_%' AND name <> '_sqlx_migrations'",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(|x| x.unwrap())
        .collect();
    let is_virtual = |sql: &Option<String>| {
        sql.as_deref()
            .is_some_and(|s| s.starts_with("CREATE VIRTUAL"))
    };
    let virtuals: Vec<&str> = rows
        .iter()
        .filter(|(_, _, sql)| is_virtual(sql))
        .map(|(_, n, _)| n.as_str())
        .collect();
    let mut out = std::collections::BTreeSet::new();
    for (ty, name, sql) in &rows {
        if virtuals.iter().any(|v| name.starts_with(&format!("{v}_"))) {
            continue;
        }
        match ty.as_str() {
            "table" if is_virtual(sql) => {
                out.insert(format!("virtual:{name}"));
            }
            "table" => {
                out.insert(format!("table:{name}"));
                let cols: Vec<String> = conn
                    .prepare("SELECT name FROM pragma_table_info(?1)")
                    .unwrap()
                    .query_map([name], |r| r.get(0))
                    .unwrap()
                    .map(|x| x.unwrap())
                    .collect();
                for col in cols {
                    out.insert(format!("column:{name}.{col}"));
                }
            }
            "index" if sql.is_some() => {
                out.insert(format!("index:{name}"));
            }
            "trigger" => {
                out.insert(format!("trigger:{name}"));
            }
            _ => {}
        }
    }
    out
}

fn render_effect(e: &SchemaObject) -> String {
    match *e {
        SchemaObject::Table(t) => format!("table:{t}"),
        SchemaObject::Column(t, c) => format!("column:{t}.{c}"),
        SchemaObject::Index(i) => format!("index:{i}"),
        SchemaObject::Trigger(t) => format!("trigger:{t}"),
        SchemaObject::VirtualTable(t) => format!("virtual:{t}"),
    }
}

/// The declared effects are exactly what the migration creates, found
/// independently of the declaration: snapshot the schema's object names before
/// and after applying it to a DB at the previous version. The new objects must
/// equal the declared set, and no existing object may be removed.
#[test]
fn declared_schema_effects_equal_what_each_migration_creates() {
    let mut checked = 0;
    for m in migrations() {
        if m.schema_effects.is_empty() {
            continue;
        }
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_list(&conn, &migrations_below(m.version)).unwrap();
        let before = schema_snapshot(&conn);
        let v = m.version;
        let declared: std::collections::BTreeSet<String> =
            m.schema_effects.iter().map(render_effect).collect();
        assert_eq!(run_migrations_list(&conn, &[m]).unwrap(), vec![v]);
        let after = schema_snapshot(&conn);
        let removed: Vec<&String> = before.difference(&after).collect();
        assert!(removed.is_empty(), "v{v} removed {removed:?}");
        let created: std::collections::BTreeSet<String> =
            after.difference(&before).cloned().collect();
        assert_eq!(
            created, declared,
            "v{v}: declared effects vs what it creates"
        );
        checked += 1;
    }
    assert!(checked >= 4, "v11–v14 declare effects");
}

/// The owner's dev DB: CRR-prepared, `_sqlx_migrations` holds 1–10 and 15–18,
/// and the runtime patches already gave it everything v11–v14 create (`tags`
/// and `session_tags` as CRRs, the FTS tables, the chat_messages columns). v11,
/// v12 and v14 are refused by the CRR guard and v13 hits a duplicate column, on
/// every boot. They are recorded once, after which a boot has nothing to retry.
#[cfg(feature = "sync")]
#[test]
fn crr_db_records_refused_versions_whose_schema_is_already_present() {
    let (_dir, path) = temp_db();
    let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
    let conn = db.conn();
    cut_over(conn, &migrations());
    forget_versions(conn, &[11, 12, 13, 14]);
    for v in [11, 12, 14] {
        let m = migrations().into_iter().find(|m| m.version == v).unwrap();
        let err = apply_migration(conn, &m).expect_err("refused on a CRR DB");
        assert!(err.to_string().contains("Refusing to apply"), "v{v}: {err}");
    }

    let applied = run_migrations(conn).unwrap();
    assert!(applied.is_empty(), "nothing was applied: {applied:?}");
    assert_eq!(recorded_versions(conn), all_versions());
    assert!(run_migrations(conn).unwrap().is_empty());
    assert_crr_triggers_fresh(conn);
}

/// On a CRR DB a refused migration stays unrecorded unless its schema is
/// present AND its synced tables are CRRs: a plain, never-converted `tags`
/// doesn't sync, so it doesn't count.
#[cfg(feature = "sync")]
#[test]
fn crr_db_refused_version_with_missing_or_unconverted_schema_stays_unrecorded() {
    let (_dir, path) = temp_db();
    let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
    let conn = db.conn();
    cut_over(conn, &migrations_below(11));

    run_migrations(conn).unwrap();
    let recorded = recorded_versions(conn);
    assert!(!recorded.contains(&11), "tags absent: {recorded:?}");
    assert!(!recorded.contains(&12), "FTS tables absent: {recorded:?}");
    assert!(!table_exists_for_test(conn, "tags"));

    // Every v11 object, but as plain tables.
    conn.execute_batch(
        "CREATE TABLE tags (id TEXT PRIMARY KEY, name TEXT NOT NULL, color TEXT, \
           created_at TEXT NOT NULL DEFAULT (datetime('now'))); \
         CREATE INDEX idx_tags_name ON tags(name); \
         CREATE TABLE session_tags (session_id TEXT NOT NULL, tag_id TEXT NOT NULL, \
           source TEXT NOT NULL DEFAULT 'manual', confidence REAL, \
           created_at TEXT NOT NULL DEFAULT (datetime('now')), \
           PRIMARY KEY (session_id, tag_id)); \
         CREATE INDEX idx_session_tags_tag ON session_tags(tag_id); \
         CREATE INDEX idx_session_tags_session ON session_tags(session_id);",
    )
    .unwrap();
    run_migrations(conn).unwrap();
    assert!(!recorded_versions(conn).contains(&11), "tags is not a CRR");
}

/// A build that predates the db.ts CRR gate bare-ALTERed the chat_messages
/// columns onto the CRR table: the columns and the clock table exist, but the
/// crsql update trigger still has the old column list. v13/v14 stay unrecorded
/// until the boot heal rebuilds the triggers, then the next run records them.
#[cfg(feature = "sync")]
#[test]
fn crr_db_with_stale_triggers_records_only_after_the_heal() {
    let (_dir, path) = temp_db();
    let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
    let conn = db.conn();
    run_migrations_list(conn, &migrations_below(13)).unwrap();
    yapstack_sync::schema::crr_migrate(conn).unwrap();
    conn.execute_batch(
        "ALTER TABLE chat_messages ADD COLUMN tool_calls TEXT; \
         ALTER TABLE chat_messages ADD COLUMN send_id TEXT; \
         ALTER TABLE chat_messages ADD COLUMN sequence INTEGER; \
         ALTER TABLE chat_messages ADD COLUMN tool_call_id TEXT; \
         ALTER TABLE chat_messages ADD COLUMN observation TEXT; \
         ALTER TABLE chat_messages ADD COLUMN status TEXT; \
         CREATE INDEX idx_chat_messages_send ON chat_messages(context_key, send_id, sequence);",
    )
    .unwrap();
    assert!(yapstack_sync::schema::crr_triggers_are_stale(conn, "chat_messages").unwrap());

    run_migrations(conn).unwrap();
    let recorded = recorded_versions(conn);
    assert!(!recorded.contains(&13), "stale triggers: {recorded:?}");
    assert!(!recorded.contains(&14), "stale triggers: {recorded:?}");

    yapstack_sync::schema::heal_stale_crr_triggers(conn).unwrap();
    run_migrations(conn).unwrap();
    let recorded = recorded_versions(conn);
    assert!(
        recorded.contains(&13) && recorded.contains(&14),
        "{recorded:?}"
    );
}

// ── v31: the last renderer-owned schema moves into the migration list ──

/// What the renderer's schema pass changed on a DB at v18 before v31: its
/// `IF NOT EXISTS` creates were no-ops there, and it added this column.
const PRE_V31_RENDERER_ALTER: &str = "ALTER TABLE segments ADD COLUMN speaker_id INTEGER;";

/// Every schema object with its SQL, and every table's columns in order with
/// their type, nullability, default and key position.
fn full_schema(conn: &Connection) -> Vec<String> {
    let mut out: Vec<String> = conn
        .prepare(
            "SELECT type || ' ' || name || ': ' || COALESCE(sql, '') FROM sqlite_master \
             WHERE name <> '_sqlx_migrations' ORDER BY type, name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|x| x.unwrap())
        .collect();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|x| x.unwrap())
        .collect();
    for t in tables {
        let mut stmt = conn
            .prepare(
                "SELECT cid || ' ' || name || ' ' || type || ' ' || \"notnull\" || ' ' || \
                 COALESCE(dflt_value, '-') || ' ' || pk FROM pragma_table_info(?1)",
            )
            .unwrap();
        let cols = stmt
            .query_map([&t], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|x| format!("{t}.{}", x.unwrap()));
        out.extend(cols);
    }
    out
}

fn insert_segment(conn: &Connection, id: &str, text: &str, speaker: i64) {
    conn.execute(
        "INSERT OR IGNORE INTO sessions (id, title, source) VALUES ('s31', 'standup', 'Mic')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO segments \
           (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds, speaker_id) \
         VALUES (?1, 's31', 'Mic', ?2, 0, 1, ?3)",
        rusqlite::params![id, text, speaker],
    )
    .unwrap();
}

fn segment_search(conn: &Connection, term: &str) -> Vec<String> {
    conn.prepare(
        "SELECT segment_id FROM segments_fts WHERE segments_fts MATCH ?1 ORDER BY segment_id",
    )
    .unwrap()
    .query_map([term], |r| r.get(0))
    .unwrap()
    .map(|x| x.unwrap())
    .collect()
}

/// A fresh install gets `speaker_id` with the type the renderer used to add, and
/// search indexes a segment written with it.
#[test]
fn v31_fresh_install_has_speaker_id_and_search_works() {
    let conn = Connection::open_in_memory().unwrap();
    assert_eq!(run_migrations(&conn).unwrap(), all_versions());
    let kind: String = conn
        .query_row(
            "SELECT type FROM pragma_table_info('segments') WHERE name = 'speaker_id'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kind, "INTEGER");

    insert_segment(&conn, "g1", "quarterly revenue review", 2);
    assert_eq!(segment_search(&conn, "revenue"), vec!["g1"]);
}

/// An install from before v31, whether or not the renderer's patch already
/// added the column, upgrades to exactly the fresh schema with v31 recorded,
/// and search keeps finding rows written before and after the upgrade.
#[test]
fn v31_upgrades_an_existing_install_to_the_fresh_schema() {
    let fresh = Connection::open_in_memory().unwrap();
    run_migrations(&fresh).unwrap();

    for renderer_patched in [true, false] {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_list(&conn, &migrations_below(31)).unwrap();
        conn.execute(
            "INSERT INTO sessions (id, title, source) VALUES ('s31', 'standup', 'Mic')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO segments \
               (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds) \
             VALUES ('g1', 's31', 'Mic', 'before the upgrade', 0, 1)",
            [],
        )
        .unwrap();
        if renderer_patched {
            conn.execute_batch(PRE_V31_RENDERER_ALTER).unwrap();
        }

        let applied = run_migrations(&conn).unwrap();
        let expected = versions_from_31(renderer_patched);
        assert_eq!(applied, expected, "renderer_patched={renderer_patched}");
        assert_eq!(recorded_versions(&conn), all_versions());
        assert_eq!(full_schema(&conn), full_schema(&fresh));

        insert_segment(&conn, "g2", "after the upgrade", 1);
        conn.execute("UPDATE segments SET speaker_id = 3 WHERE id = 'g1'", [])
            .unwrap();
        assert_eq!(segment_search(&conn, "upgrade"), vec!["g1", "g2"]);
    }
}

/// On a synced (CRR) DB from before v31, v31 is recorded when cutover already
/// gave `segments` the column, and taken through the crsql alter dance when it
/// didn't. Either way the crsql triggers match the columns, a `speaker_id` edit
/// is captured for sync, and the FTS triggers still index the rows.
#[cfg(feature = "sync")]
#[test]
fn v31_on_a_crr_db_keeps_crr_triggers_and_search() {
    for renderer_patched in [true, false] {
        let (_dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        run_migrations_list(conn, &migrations_below(31)).unwrap();
        if renderer_patched {
            conn.execute_batch(PRE_V31_RENDERER_ALTER).unwrap();
        }
        yapstack_sync::schema::crr_migrate(conn).unwrap();

        let applied = run_migrations(conn).unwrap();
        let expected = versions_from_31(renderer_patched);
        assert_eq!(applied, expected, "renderer_patched={renderer_patched}");
        assert_eq!(recorded_versions(conn), all_versions());
        assert_crr_triggers_fresh(conn);

        insert_segment(conn, "g1", "before the edit", 1);
        insert_segment(conn, "g2", "another edit", 2);
        conn.execute("UPDATE segments SET speaker_id = 3 WHERE id = 'g1'", [])
            .unwrap();
        assert_eq!(segment_search(conn, "edit"), vec!["g1", "g2"]);
        let captured: i64 = conn
            .query_row(
                "SELECT count(*) FROM crsql_changes WHERE \"table\" = 'segments' AND cid = 'speaker_id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(captured > 0, "the speaker_id edit is captured for sync");
    }
}

// ── SyncTrigger (ADR 0015) ──

fn sync_trigger(sql: &'static str) -> Migration {
    Migration {
        version: 901,
        description: "test: sync trigger",
        sql,
        kind: MigrationKind::SyncTrigger,
        schema_effects: &[],
    }
}

#[test]
fn sync_trigger_that_writes_rows_is_refused_and_rolled_back() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();
    insert_segment(&conn, "g1", "kept", 1);
    let m = sync_trigger("CREATE TABLE t (x); DELETE FROM segments;");
    assert!(run_migrations_list(&conn, &[m]).unwrap().is_empty());
    assert_eq!(segment_search(&conn, "kept"), vec!["g1"]);
    assert!(!recorded_versions(&conn).contains(&901));
    conn.prepare("SELECT x FROM t").expect_err("rolled back");
}

/// On a synced DB, v33 replaces the app's triggers and nothing else: no change is
/// captured for sync, cr-sqlite's triggers stay current, and the index follows local
/// edits and rows merged from another device, hidden ones excepted.
#[cfg(feature = "sync")]
#[test]
fn v33_on_a_crr_db_indexes_local_and_merged_segments() {
    let open = |below: i64| {
        let (dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        cut_over(db.conn(), &migrations_below(below));
        (dir, db)
    };
    let version = |conn: &Connection| -> i64 {
        conn.query_row("SELECT crsql_db_version()", [], |r| r.get(0))
            .unwrap()
    };
    let renumber = |conn: &Connection| {
        while crate::search_index::renumber_step(conn, 1).unwrap() {}
    };
    let (_a, a) = open(33);
    let a = a.conn();
    insert_segment(a, "g1", "before the upgrade", 1);
    insert_segment(a, "g2", "hidden before the upgrade", 1);
    a.execute("UPDATE segments SET hidden = 1 WHERE id = 'g2'", [])
        .unwrap();
    let before = version(a);
    assert_eq!(run_migrations(a).unwrap(), vec![33, 34, 35, 36, 37, 38]);
    renumber(a);
    assert_eq!(version(a), before, "nothing to sync");
    assert_crr_triggers_fresh(a);
    assert_eq!(segment_search(a, "upgrade"), vec!["g1"]);
    insert_segment(a, "g3", "after the upgrade", 1);

    let (_b, b) = open(i64::MAX);
    let b = b.conn();
    let pull = || {
        let mut rows = a
            .prepare(
                "SELECT \"table\", pk, cid, val, col_version, db_version, site_id, cl, seq \
                 FROM crsql_changes ORDER BY db_version, seq",
            )
            .unwrap();
        let mut insert = b
            .prepare(
                "INSERT INTO crsql_changes (\"table\", pk, cid, val, col_version, \
                 db_version, site_id, cl, seq) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .unwrap();
        let mut rows = rows.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            let values: Vec<SqlValue> = (0..9).map(|i| r.get(i).unwrap()).collect();
            insert.execute(rusqlite::params_from_iter(values)).unwrap();
        }
    };
    pull();
    assert_eq!(segment_search(b, "upgrade"), vec!["g1", "g3"]);
    a.execute_batch(
        "UPDATE segments SET hidden = 1 - hidden WHERE id IN ('g1', 'g2'); \
         DELETE FROM segments WHERE id = 'g3';",
    )
    .unwrap();
    pull();
    assert_eq!(segment_search(b, "upgrade"), vec!["g2"]);
    let blocks: Vec<(String, i64)> = b
        .prepare(
            "SELECT b.session_id, count(f.rowid) FROM segments_fts_blocks b \
             LEFT JOIN segments_fts f ON f.rowid / 16777216 = b.block GROUP BY 1",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(blocks, vec![("s31".to_string(), 1)]);
}

/// Every row of every table, the search index's own included.
fn every_row(conn: &Connection) -> Vec<String> {
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' \
             AND name NOT IN ('_sqlx_migrations', 'sqlite_sequence') ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let mut out = Vec::new();
    for t in tables {
        let mut stmt = conn.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
        let n = stmt.column_count();
        let mut rows = stmt.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            let values: Vec<SqlValue> = (0..n).map(|i| r.get(i).unwrap()).collect();
            out.push(format!("{t} {values:?}"));
        }
    }
    out.sort();
    out
}

fn fill_for_v34(conn: &Connection) {
    conn.execute_batch(
        "INSERT INTO sessions (id, title, source) VALUES ('s1', 'Budget review', 'Mic');
         INSERT INTO notes (id, session_id, content) VALUES ('n1', 's1', '<p>budget notes</p>');
         INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text,
             output_action) VALUES ('d1', 'one', 'One', 'um budget', 'Budget.', 'paste');",
    )
    .unwrap();
    insert_segment(conn, "g1", "the budget", 1);
}

fn found(conn: &Connection, fts: &str, word: &str) -> Vec<String> {
    conn.prepare(&format!(
        "SELECT * FROM {fts} WHERE {fts} MATCH ?1 ORDER BY 1"
    ))
    .unwrap()
    .query_map([word], |r| r.get(0))
    .unwrap()
    .map(|r| r.unwrap())
    .collect()
}

fn check_rows_from_before_v38(conn: &Connection) {
    let known: Option<String> = conn
        .query_row(
            "SELECT recording_device_type FROM dictation_history WHERE id = 'd1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(known, None, "a computer doesn't label the rows it has");
    assert_eq!(found(conn, "dictations_fts", "budget"), ["d1"]);
    conn.execute_batch("UPDATE dictation_history SET output_text = 'Penguin.' WHERE id = 'd1'")
        .unwrap();
    assert_eq!(found(conn, "dictations_fts", "penguin"), ["d1"]);
}

#[test]
fn v38_leaves_existing_rows_unknown() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations_list(&conn, &migrations_below(38)).unwrap();
    fill_for_v34(&conn);
    assert_eq!(run_migrations(&conn).unwrap(), vec![38]);
    check_rows_from_before_v38(&conn);
}

/// On a synced library it goes through cr-sqlite and gives other devices nothing to download.
#[cfg(feature = "sync")]
#[test]
fn v38_on_a_crr_db_captures_nothing() {
    let (_dir, path) = temp_db();
    let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
    let conn = db.conn();
    cut_over(conn, &migrations_below(38));
    fill_for_v34(conn);
    let version = || -> i64 {
        conn.query_row("SELECT crsql_db_version()", [], |r| r.get(0))
            .unwrap()
    };
    let before = version();
    assert_eq!(run_migrations(conn).unwrap(), vec![38]);
    assert_eq!(version(), before);
    assert_crr_triggers_fresh(conn);
    check_rows_from_before_v38(conn);
}

/// v34 changes no row, captures nothing for sync and leaves cr-sqlite's triggers current,
/// and the index then follows edits to notes, titles and dictations.
#[cfg(feature = "sync")]
#[test]
fn v34_on_a_crr_db_keeps_every_row_and_indexes_edits() {
    let (_dir, path) = temp_db();
    let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
    let conn = db.conn();
    cut_over(conn, &migrations_below(34));
    fill_for_v34(conn);
    let rows = every_row(conn);
    let version = conn
        .query_row("SELECT crsql_db_version()", [], |r| r.get::<_, i64>(0))
        .unwrap();
    assert_eq!(
        run_migrations_list(conn, &migrations_below(35)).unwrap(),
        vec![34]
    );
    assert_eq!(every_row(conn), rows);
    assert_eq!(
        conn.query_row("SELECT crsql_db_version()", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        version
    );
    assert_crr_triggers_fresh(conn);
    conn.execute_batch(
        "UPDATE notes SET content = '<p>penguin</p>' WHERE id = 'n1';
         UPDATE sessions SET title = 'Penguin review' WHERE id = 's1';
         UPDATE dictation_history SET output_text = 'Penguin.' WHERE id = 'd1';",
    )
    .unwrap();
    for fts in ["notes_fts", "sessions_fts", "dictations_fts"] {
        assert_eq!(
            found(conn, fts, "budget").len(),
            usize::from(fts == "dictations_fts")
        );
        assert_eq!(found(conn, fts, "penguin").len(), 1, "{fts}");
    }
}

/// v34 commits with its bookkeeping row or not at all: a quit part way through leaves the
/// v33 triggers, and the next launch applies it.
#[test]
fn v34_cut_short_applies_at_the_next_launch() {
    let (_dir, path) = temp_db();
    let v34 = migrations().into_iter().find(|m| m.version == 34).unwrap();
    {
        let conn = open_managed(&path).unwrap();
        run_migrations_list(conn.conn(), &migrations_below(34)).unwrap();
        fill_for_v34(conn.conn());
        conn.conn().execute_batch("BEGIN").unwrap();
        conn.conn().execute_batch(v34.sql).unwrap();
    }
    let conn = open_managed(&path).unwrap();
    let conn = conn.conn();
    let index: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'notes_fts_by_id'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(index, 0);
    let rows = every_row(conn);
    assert_eq!(
        run_migrations_list(conn, &migrations_below(35)).unwrap(),
        vec![34]
    );
    assert_eq!(every_row(conn), rows);
    conn.execute_batch("UPDATE notes SET content = 'penguin' WHERE id = 'n1'")
        .unwrap();
    assert_eq!(found(conn, "notes_fts", "penguin"), vec!["n1"]);
    assert!(found(conn, "notes_fts", "budget").is_empty());
}

#[cfg(feature = "sync")]
#[test]
fn sync_trigger_that_touches_a_synced_table_is_refused() {
    let (_dir, path) = temp_db();
    let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
    let conn = db.conn();
    cut_over(conn, &migrations());
    for sql in [
        "ALTER TABLE segments ADD COLUMN extra TEXT;",
        "DROP TRIGGER segments__crsql_utrig;",
        "CREATE INDEX idx_segments_text ON segments(text);",
        "DROP INDEX idx_segments_session_id;",
        "DROP TABLE tags;",
        "CREATE TRIGGER segments_count AFTER INSERT ON segments BEGIN \
             UPDATE sessions SET total_segments = total_segments + 1 WHERE id = new.session_id; END;",
        "CREATE TABLE seen (id TEXT); CREATE TRIGGER seen_ai AFTER INSERT ON seen BEGIN \
             DELETE FROM notes WHERE id = new.id; END;",
    ] {
        let before = full_schema(conn);
        assert!(
            run_migrations_list(conn, &[sync_trigger(sql)])
                .unwrap()
                .is_empty(),
            "{sql}"
        );
        assert_eq!(full_schema(conn), before, "{sql}");
    }
}

// ── CreateSyncTable (ADR 0006 §1) ──
//
// No synced table has been added since cutover, so these drop `shares` (a leaf: nothing
// references it, and `cascade` tolerates its absence) and re-create it through a
// test-local migration. `creatable_sync_table` lets tests create it.

/// `shares` as v6 creates it, with its index, as a CreateSyncTable migration would.
const SHARES_SQL: &str = "
    CREATE TABLE IF NOT EXISTS shares (
        id TEXT PRIMARY KEY,
        folder_id TEXT NOT NULL,
        shared_with_email TEXT,
        permission TEXT NOT NULL DEFAULT 'viewer',
        created_at TEXT NOT NULL DEFAULT (datetime('now')),
        expires_at TEXT,
        FOREIGN KEY (folder_id) REFERENCES folders(id) ON DELETE CASCADE
    );
    CREATE INDEX IF NOT EXISTS idx_shares_folder ON shares(folder_id);";

fn create_sync_table(version: i64, table: &'static str, sql: &'static str) -> Migration {
    Migration {
        version,
        description: "test: create sync table",
        sql,
        kind: MigrationKind::CreateSyncTable { table },
        schema_effects: &[],
    }
}

#[cfg(feature = "sync")]
fn foreign_keys_on(conn: &Connection) -> bool {
    conn.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))
        .unwrap()
        == 1
}

#[cfg(feature = "sync")]
fn changes_for(conn: &Connection, table: &str) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM crsql_changes WHERE \"table\" = ?1",
        [table],
        |r| r.get(0),
    )
    .unwrap()
}

/// A CRR DB cut over without `shares`, on a connection opened like the app's writer
/// (`foreign_keys` on).
#[cfg(feature = "sync")]
fn crr_db_without_shares() -> (tempfile::TempDir, ManagedConn) {
    let (dir, path) = temp_db();
    let conn = open_managed(&path).unwrap();
    run_migrations(conn.conn()).unwrap();
    conn.conn().execute_batch("DROP TABLE shares;").unwrap();
    cut_over(conn.conn(), &migrations());
    assert!(!table_exists_for_test(conn.conn(), "shares"));
    assert!(foreign_keys_on(conn.conn()));
    (dir, conn)
}

/// What every `CreateSyncTable` must do on a CRR DB cut over just before it: apply,
/// convert its table with current triggers, record, report nothing and leave
/// `foreign_keys` as it was.
#[cfg(feature = "sync")]
fn assert_creates_a_crr(conn: &Connection, m: Migration) {
    let MigrationKind::CreateSyncTable { table } = m.kind else {
        panic!("v{} is not a CreateSyncTable", m.version);
    };
    let v = m.version;
    let fk = foreign_keys_on(conn);
    let failures = Failures::new();
    assert_eq!(
        run_migrations_list_with(conn, &[m], &failures).unwrap(),
        vec![v]
    );
    assert!(yapstack_sync::schema::is_crr(conn, table).unwrap(), "v{v}");
    assert_crr_triggers_fresh(conn);
    assert!(recorded_versions(conn).contains(&v));
    assert!(failures.tables().is_empty());
    assert_eq!(foreign_keys_on(conn), fk, "v{v} restored foreign_keys");
}

/// Every real `CreateSyncTable` creates a table the CRR rebuild accepts (a UUID TEXT
/// primary key, ADR 0006 §1) and names a table added after cutover. None exists yet.
#[cfg(feature = "sync")]
#[test]
fn every_create_sync_table_migration_is_crr_compatible() {
    for m in migrations() {
        let MigrationKind::CreateSyncTable { table } = m.kind else {
            continue;
        };
        assert!(
            yapstack_sync::schema::SYNC_TABLES[yapstack_sync::schema::CUTOVER_SYNC_TABLE_COUNT..]
                .contains(&table),
            "v{}: `{table}` must be a SYNC_TABLES entry after the cutover set",
            m.version
        );
        assert!(m.schema_effects.is_empty(), "v{}", m.version);
        let (_dir, path) = temp_db();
        let conn = open_managed(&path).unwrap();
        cut_over(conn.conn(), &migrations_below(m.version));
        assert_creates_a_crr(conn.conn(), m);
    }
}

/// (a) On a CRR DB the table is created, converted and indexed, and only then recorded;
/// `foreign_keys` is on again afterwards, and writes to the table are captured.
#[cfg(feature = "sync")]
#[test]
fn create_sync_table_on_a_crr_db_converts_records_and_keeps_fks_on() {
    let (_dir, conn) = crr_db_without_shares();
    let conn = conn.conn();
    assert_creates_a_crr(conn, create_sync_table(990, "shares", SHARES_SQL));
    assert_eq!(synced_index_set(conn), fresh_index_set());
    conn.execute(
        "INSERT INTO shares (id, folder_id) VALUES ('sh1', 'f1')",
        [],
    )
    .unwrap();
    assert!(changes_for(conn, "shares") > 0);
    assert_hot_queries_use_indexes(conn);
}

/// (b) A run cut short after the CREATE committed (or after the conversion, before the
/// indexes and the bookkeeping) left the migration unrecorded. The next run finishes it,
/// and rows written in between are captured.
#[cfg(feature = "sync")]
#[test]
fn create_sync_table_rerun_after_a_crash_before_crrify_converts_and_records() {
    let create = SHARES_SQL.split(';').next().unwrap();
    for converted in [false, true] {
        let (_dir, conn) = crr_db_without_shares();
        let conn = conn.conn();
        conn.execute_batch(create).unwrap();
        // The plain table still has its FOREIGN KEY, so the folder must exist.
        conn.execute_batch(
            "INSERT INTO folders (id, name) VALUES ('f1', 'Work'); \
             INSERT INTO shares (id, folder_id) VALUES ('early', 'f1');",
        )
        .unwrap();
        if converted {
            yapstack_sync::schema::ensure_crr(conn, "shares").unwrap();
        }
        assert!(!recorded_versions(conn).contains(&990));

        assert_creates_a_crr(conn, create_sync_table(990, "shares", SHARES_SQL));
        assert_eq!(
            synced_index_set(conn),
            fresh_index_set(),
            "converted: {converted}"
        );
        assert!(
            changes_for(conn, "shares") > 0,
            "the row written before the conversion is a change"
        );
    }
}

/// (d) On a DB that never synced it is applied plainly (no CRR), and cutover converts
/// the table later because it is a `SYNC_TABLES` member, keeping its index.
#[cfg(feature = "sync")]
#[test]
fn create_sync_table_on_a_non_crr_db_applies_plainly_then_cutover_converts_it() {
    let (_dir, path) = temp_db();
    let conn = open_managed(&path).unwrap();
    let conn = conn.conn();
    run_migrations(conn).unwrap();
    conn.execute_batch("DROP TABLE shares;").unwrap();
    let failures = Failures::new();
    let m = create_sync_table(990, "shares", SHARES_SQL);
    assert_eq!(
        run_migrations_list_with(conn, &[m], &failures).unwrap(),
        vec![990]
    );
    assert!(failures.tables().is_empty());
    assert!(table_exists_for_test(conn, "shares"));
    assert!(!yapstack_sync::schema::is_crr(conn, "sessions").unwrap());
    assert!(!yapstack_sync::schema::is_crr(conn, "shares").unwrap());
    assert_eq!(synced_index_set(conn), fresh_index_set());

    cut_over(conn, &migrations());
    assert!(yapstack_sync::schema::is_crr(conn, "shares").unwrap());
    assert_crr_triggers_fresh(conn);
    assert_eq!(synced_index_set(conn), fresh_index_set());
}

/// (e) Refused before any DDL, on a never-synced DB and on a CRR DB alike: a table that
/// isn't a post-cutover sync table, and SQL that isn't exactly one guarded CREATE TABLE
/// of that table followed by guarded, non-UNIQUE indexes on it.
#[cfg(feature = "sync")]
#[test]
fn create_sync_table_refuses_a_non_sync_table_and_non_conforming_sql() {
    let bad = [
        // Not a sync table, and a cutover table.
        create_sync_table(990, "t_new", "CREATE TABLE IF NOT EXISTS t_new (id TEXT PRIMARY KEY)"),
        create_sync_table(990, "sessions", "CREATE TABLE IF NOT EXISTS sessions (id TEXT PRIMARY KEY)"),
        // The CREATE TABLE itself.
        create_sync_table(990, "shares", "CREATE TABLE shares (id TEXT PRIMARY KEY)"),
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS tags_copy (id TEXT PRIMARY KEY)"),
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS \"shares\" (id TEXT PRIMARY KEY)"),
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS main.shares (id TEXT PRIMARY KEY)"),
        create_sync_table(990, "shares", "CREATE TEMP TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY)"),
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares AS SELECT * FROM tags"),
        create_sync_table(990, "shares", "CREATE INDEX IF NOT EXISTS idx_shares_folder ON shares(folder_id)"),
        create_sync_table(990, "shares", ""),
        // UNIQUE, as a column constraint and a table constraint.
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, folder_id TEXT UNIQUE)"),
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, folder_id TEXT, UNIQUE (folder_id))"),
        // Comments, and a `;` inside quotes (the statements are split on `;`).
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY) -- ; DROP TABLE tags"),
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY) /* x */"),
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, v TEXT DEFAULT 'a;b')"),
        // Split on `;`, this reads as two indexes; SQLite creates one.
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, v TEXT); CREATE INDEX IF NOT EXISTS idx_a ON shares(v) WHERE v <> ';CREATE INDEX IF NOT EXISTS idx_b ON shares(v) WHERE v = '"),
        // What may follow: only guarded, non-UNIQUE indexes on the same table.
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY); DROP TABLE tags"),
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, folder_id TEXT); CREATE INDEX IF NOT EXISTS idx_x ON tags(name)"),
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, folder_id TEXT); CREATE UNIQUE INDEX IF NOT EXISTS idx_x ON shares(folder_id)"),
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, folder_id TEXT); CREATE INDEX idx_x ON shares(folder_id)"),
        create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY); CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY)"),
    ];
    let plain = {
        let (dir, path) = temp_db();
        let conn = open_managed(&path).unwrap();
        run_migrations(conn.conn()).unwrap();
        conn.conn().execute_batch("DROP TABLE shares;").unwrap();
        (dir, conn)
    };
    let crr = crr_db_without_shares();
    for (_dir, conn) in [&plain, &crr] {
        let conn = conn.conn();
        let before = schema_snapshot(conn);
        for m in &bad {
            let err = apply_migration(conn, m).expect_err(m.sql);
            assert!(
                err.to_string().contains("Refusing to apply"),
                "{}: {err}",
                m.sql
            );
            assert_eq!(
                schema_snapshot(conn),
                before,
                "{} changed the schema",
                m.sql
            );
        }
        // The guarded forms of the same statements are accepted.
        let ok = create_sync_table(
            991,
            "shares",
            "create table if not exists shares(id TEXT PRIMARY KEY, folder_id TEXT, v TEXT DEFAULT 'a b'); \
             CREATE INDEX IF NOT EXISTS idx_x ON shares (folder_id) WHERE v IS NOT NULL",
        );
        apply_migration(conn, &ok).expect(ok.sql);
    }
}

/// A never-synced DB and a CRR DB without `shares`, each opened like the app's writer.
#[cfg(feature = "sync")]
fn plain_and_crr_dbs_without_shares() -> [(tempfile::TempDir, ManagedConn); 2] {
    let (dir, path) = temp_db();
    let plain = open_managed(&path).unwrap();
    run_migrations(plain.conn()).unwrap();
    plain.conn().execute_batch("DROP TABLE shares;").unwrap();
    [(dir, plain), crr_db_without_shares()]
}

/// `IF NOT EXISTS` matches on the name alone: an index of the same name on another table
/// would turn the migration's CREATE INDEX into a no-op and leave its table without the
/// index, recorded as done. The name is refused instead, before any DDL.
#[cfg(feature = "sync")]
#[test]
fn create_sync_table_refuses_an_index_name_another_table_has() {
    for (_dir, conn) in &plain_and_crr_dbs_without_shares() {
        let conn = conn.conn();
        conn.execute_batch("CREATE INDEX idx_shares_folder ON folders(name);")
            .unwrap();
        let failures = Failures::new();
        let m = create_sync_table(990, "shares", SHARES_SQL);
        let err = apply_migration(conn, &m).expect_err("a name another table has");
        assert!(err.to_string().contains("Refusing to apply"), "{err}");
        assert!(
            !table_exists_for_test(conn, "shares"),
            "refused before any DDL"
        );
        assert!(run_migrations_list_with(conn, &[m], &failures)
            .unwrap()
            .is_empty());
        assert!(!recorded_versions(conn).contains(&990));
        assert_eq!(failures.tables(), vec!["shares"]);
    }
}

/// A run that can't finish a `CreateSyncTable` (here the rebuild refuses a non-TEXT
/// primary key) reports its table for lane status and leaves it unrecorded, so the next
/// launch tries again; the presence check doesn't record it, since the table isn't a CRR.
#[cfg(feature = "sync")]
#[test]
fn a_failed_create_sync_table_is_reported_and_not_recorded() {
    let (_dir, conn) = crr_db_without_shares();
    let conn = conn.conn();
    let m = || {
        create_sync_table(
            990,
            "shares",
            "CREATE TABLE IF NOT EXISTS shares (id INTEGER PRIMARY KEY, folder_id TEXT)",
        )
    };
    let failures = Failures::new();
    for _ in 0..2 {
        assert!(run_migrations_list_with(conn, &[m()], &failures)
            .unwrap()
            .is_empty());
        assert_eq!(failures.tables(), vec!["shares"]);
        assert!(!recorded_versions(conn).contains(&990));
        assert!(table_exists_for_test(conn, "shares"));
        assert!(!yapstack_sync::schema::is_crr(conn, "shares").unwrap());
        assert!(foreign_keys_on(conn));
    }
    // A later run that has nothing left to finish reports nothing.
    assert!(run_migrations_list_with(conn, &[], &failures)
        .unwrap()
        .is_empty());
    assert!(failures.tables().is_empty());
}

/// #133's presence check for a failed `CreateSyncTable`: its table and every index its
/// SQL declares, and on a CRR DB the table must be a CRR with
/// current triggers. Anything less keeps it pending.
#[cfg(feature = "sync")]
#[test]
fn a_failed_create_sync_table_counts_as_landed_only_as_a_crr_with_its_indexes() {
    let present = |conn: &Connection| {
        let m = create_sync_table(990, "shares", SHARES_SQL);
        let ok = record_if_schema_present(conn, &m);
        forget_versions(conn, &[990]);
        ok
    };
    let (create, index) = SHARES_SQL.split_once(';').unwrap();

    let (_dir, conn) = crr_db_without_shares();
    let conn = conn.conn();
    assert!(!present(conn), "absent");
    conn.execute_batch(create).unwrap();
    conn.execute_batch(index).unwrap();
    assert!(!present(conn), "a plain table on a CRR DB doesn't sync");
    conn.execute_batch("DROP INDEX idx_shares_folder;").unwrap();
    yapstack_sync::schema::ensure_crr(conn, "shares").unwrap();
    assert!(!present(conn), "its index is missing");
    conn.execute_batch(index).unwrap();
    assert!(present(conn), "a CRR with its index");
    conn.execute_batch("ALTER TABLE shares ADD COLUMN extra TEXT;")
        .unwrap();
    assert!(!present(conn), "a bare ALTER leaves its triggers stale");

    // On a DB that never synced, the plain table with its index is what it creates.
    let (_dir, path) = temp_db();
    let plain = open_managed(&path).unwrap();
    let plain = plain.conn();
    run_migrations(plain).unwrap();
    assert!(present(plain));
    plain
        .execute_batch("DROP INDEX idx_shares_folder;")
        .unwrap();
    assert!(!present(plain), "its index is missing");
}

/// The objects that decide whether a failed `CreateSyncTable` landed are exactly what
/// it creates: its table and its indexes.
#[test]
fn create_sync_table_effects_are_its_table_and_indexes() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();
    conn.execute_batch("DROP TABLE shares;").unwrap();
    let before = schema_snapshot(&conn);
    let m = create_sync_table(990, "shares", SHARES_SQL);
    apply_migration(&conn, &m).unwrap();
    let created: std::collections::BTreeSet<String> = schema_snapshot(&conn)
        .into_iter()
        .filter(|k| !before.contains(k) && !k.starts_with("column:"))
        .collect();
    let effects: std::collections::BTreeSet<String> =
        recordable_effects(&m).iter().map(render_effect).collect();
    assert_eq!(effects, created);
}
