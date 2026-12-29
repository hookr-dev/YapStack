// SPDX-License-Identifier: AGPL-3.0-only
//! The one migration runner. The desktop app and the iPhone library both apply
//! [`crate::migrations`] through [`run_migrations`]; each decides for itself what a
//! migration that fails means.

use std::collections::HashSet;

use rusqlite::Connection;

use crate::{Migration, MigrationKind, SchemaObject};

/// What the caller does to its own rows along with a migration. See [`run_migrations`].
type BeforeRecord<'a> = &'a dyn Fn(&Connection, &Migration) -> rusqlite::Result<()>;

/// The versions `conn` has recorded as applied, creating the bookkeeping table if missing.
pub fn recorded_versions(conn: &Connection) -> rusqlite::Result<HashSet<i64>> {
    conn.execute_batch(crate::SQLX_MIGRATIONS_DDL)?;
    let mut stmt = conn.prepare("SELECT version FROM _sqlx_migrations")?;
    let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
    rows.collect()
}

/// Apply every migration in `migrations` that `conn` hasn't recorded, in order, and return
/// the versions applied by this call (empty when already up to date).
///
/// Preserves continuity with tauri-plugin-sql's sqlx bookkeeping: the plugin recorded each
/// applied migration in the `_sqlx_migrations` table. We ensure that table exists, treat
/// every version already recorded there as applied (regardless of checksum), and run only
/// the missing ones, so an existing library NEVER re-runs an old migration. Newly-applied
/// migrations are recorded in the same table shape so the bookkeeping stays coherent.
///
/// `before_record` runs just before a version is recorded, for a caller that changes its own
/// rows along with a migration. It shares the migration's transaction, except on a CRR
/// database (cr-sqlite's alter commits on its own) and when a migration is recorded because
/// its schema is already there: a run cut short then calls it again, so it must be safe to
/// repeat.
///
/// `on_failure` decides what a migration that didn't apply means: return `Ok` to go on to
/// the next one, or an error to stop there. It isn't called for one that needs nothing more:
/// one another connection has recorded meanwhile, or one whose every declared
/// [`Migration::schema_effects`] object is already present (the renderer's pre-v31 schema
/// patches, or cutover). The latter is recorded, so it isn't retried on every boot.
///
/// ## Note for future migration authors (A3 CRR ownership)
/// After the enable-time cutover the live `yapstack.db` **is** the cr-sqlite CRR
/// database. A schema change to a synced table (see
/// [`yapstack_sync::schema::SYNC_TABLES`]) must NOT be a bare `ALTER TABLE`: that
/// desyncs the per-row clock/pks shadow tables cr-sqlite maintains. This runner
/// detects a CRR-prepared DB and automatically routes a **single-statement
/// `ALTER TABLE <sync_table> …`** migration through
/// [`yapstack_sync::schema::crsql_alter`] (`crsql_begin_alter`/`crsql_commit_alter`),
/// which rebuilds the shadow tables and backfills the new column at
/// `col_version=1`. What you must know:
///   * Keep a sync-table schema migration to ONE `ALTER TABLE` statement so the
///     auto-wrap applies; split multi-step changes across migration versions.
///   * An index on a sync table is a [`MigrationKind::SyncIndex`]
///     migration: only guarded `CREATE INDEX` (and re-created `DROP INDEX`)
///     statements, applied plainly (an index touches no rows or clocks); every
///     UNIQUE index is refused.
///     Any other `Plain` migration that names a sync table is refused, and one
///     touching only NON-sync tables is applied plainly.
///   * A new synced table is a [`MigrationKind::CreateSyncTable`]
///     migration: its guarded CREATE TABLE and indexes, converted to a CRR before it
///     is recorded. The desktop shows one that failed in sync lane status.
///   * The app's own triggers on a sync table, and the local tables they fill, are a
///     [`MigrationKind::SyncTrigger`] migration, applied plainly and
///     refused if it did anything else.
///   * On a non-CRR DB (fresh install before cutover, or the `no-sync` build) every
///     migration is applied plainly, exactly as before.
pub fn run_migrations<E: From<rusqlite::Error>>(
    conn: &Connection,
    migrations: &[Migration],
    before_record: BeforeRecord,
    mut on_failure: impl FnMut(&Migration, rusqlite::Error) -> Result<(), E>,
) -> Result<Vec<i64>, E> {
    let applied = recorded_versions(conn)?;
    let mut newly_applied = Vec::new();
    for m in migrations {
        if applied.contains(&m.version) {
            continue;
        }
        match apply_migration(conn, m, before_record) {
            Ok(()) => newly_applied.push(m.version),
            Err(e) => {
                if recorded_versions(conn).is_ok_and(|v| v.contains(&m.version)) {
                    tracing::info!("migration v{} was applied by another connection", m.version);
                } else if record_if_schema_present(conn, m, before_record) {
                    tracing::info!(
                        "migration v{} ({}) could not apply ({e}), but every object it \
                         creates is already present; recorded it as applied",
                        m.version,
                        m.description
                    );
                } else {
                    on_failure(m, e)?;
                }
            }
        }
    }
    Ok(newly_applied)
}

/// For a migration that couldn't apply: record it when everything it creates
/// ([`recordable_effects`]) is present already (put there out of band), so it isn't
/// retried and failed on every boot. False when it declares none, any is missing, or
/// the probe or bookkeeping insert errors, leaving the migration unrecorded.
fn record_if_schema_present(conn: &Connection, m: &Migration, before_record: BeforeRecord) -> bool {
    schema_is_in_place(conn, m).unwrap_or(false)
        && record_migration(conn, m, 0, before_record).is_ok()
}

/// Whether everything `m` creates ([`recordable_effects`]) is in place in `conn` now. False
/// when it declares nothing.
pub fn schema_is_in_place(conn: &Connection, m: &Migration) -> rusqlite::Result<bool> {
    let effects = recordable_effects(m);
    Ok(!effects.is_empty() && schema_effects_present(conn, &effects)?)
}

/// The objects whose presence lets a failed `m` be recorded: its declared
/// [`Migration::schema_effects`], or for a `CreateSyncTable` its table and every
/// index its SQL creates. On a CRR DB the table must also be a CRR with current triggers
/// ([`schema_effects_present`]), so a table the migration created but couldn't convert
/// keeps it pending.
fn recordable_effects(m: &Migration) -> Vec<SchemaObject> {
    let MigrationKind::CreateSyncTable { table } = m.kind else {
        return m.schema_effects.to_vec();
    };
    let indexes = sql_statements(m.sql)
        .filter_map(parse_index_stmt)
        .filter_map(|s| match s {
            IndexStmt::Create { name, .. } => Some(SchemaObject::Index(name)),
            IndexStmt::Drop { .. } => None,
        });
    std::iter::once(SchemaObject::Table(table))
        .chain(indexes)
        .collect()
}

/// True when every declared object exists by name in `conn`.
///
/// On a CRR-prepared DB, a synced table (or the table of a declared column) must
/// also be a CRR whose crsql triggers match its current columns: a plain table
/// there doesn't sync, and a column added by a bare ALTER leaves the update trigger
/// on the old column list until the boot heal rebuilds it, after which a later
/// boot records the migration. A build without sync can't check the triggers, so
/// it never records on a CRR DB.
fn schema_effects_present(conn: &Connection, effects: &[SchemaObject]) -> rusqlite::Result<bool> {
    // Plain sqlite_master probes rather than yapstack_sync::schema's `table_exists` /
    // `is_crr` / `column_exists`: those exist only with the `sync` feature and
    // return SyncError, and this runs in every build.
    let named = |ty: &str, name: &str| -> rusqlite::Result<bool> {
        conn.prepare("SELECT 1 FROM sqlite_master WHERE type = ?1 AND name = ?2")?
            .exists([ty, name])
    };
    let crr_prepared = named("table", "sessions__crsql_clock")?;
    for effect in effects {
        let (present, table) = match *effect {
            SchemaObject::Table(t) => (named("table", t)?, Some(t)),
            SchemaObject::Column(t, c) => (
                conn.prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?
                    .exists([t, c])?,
                Some(t),
            ),
            SchemaObject::Index(i) => (named("index", i)?, None),
            SchemaObject::Trigger(t) => (named("trigger", t)?, None),
            SchemaObject::VirtualTable(t) => (named("table", t)?, Some(t)),
        };
        if !present {
            return Ok(false);
        }
        let Some(t) = table.filter(|t| crr_prepared && names_sync_table(t)) else {
            continue;
        };
        #[cfg(feature = "sync")]
        if !named("table", &format!("{t}__crsql_clock"))?
            || yapstack_sync::schema::crr_triggers_are_stale(conn, t).unwrap_or(true)
        {
            return Ok(false);
        }
        #[cfg(not(feature = "sync"))]
        {
            let _ = t;
            return Ok(false);
        }
    }
    Ok(true)
}

/// Insert the sqlx-compatible bookkeeping row for an applied migration. Empty
/// checksum: the runner never validates it (sqlx is gone) and dev DBs have
/// divergent history we must not re-check.
fn record_migration(
    conn: &Connection,
    m: &Migration,
    elapsed_nanos: i64,
    before_record: BeforeRecord,
) -> rusqlite::Result<()> {
    before_record(conn, m)?;
    let checksum: Vec<u8> = Vec::new();
    conn.execute(
        "INSERT INTO _sqlx_migrations
           (version, description, success, checksum, execution_time)
         VALUES (?, ?, 1, ?, ?)",
        rusqlite::params![m.version, m.description, checksum, elapsed_nanos],
    )?;
    Ok(())
}

/// Apply one migration and record its bookkeeping. On a CRR-prepared DB a single
/// `ALTER TABLE <sync_table>` is routed through cr-sqlite's alter-wrapping; every
/// other migration is applied plainly in a transaction with its bookkeeping row.
fn apply_migration(
    conn: &Connection,
    m: &Migration,
    before_record: BeforeRecord,
) -> rusqlite::Result<()> {
    let start = std::time::Instant::now();

    if m.kind == MigrationKind::SyncIndex {
        // Validated the same way on CRR and non-CRR DBs, so a fresh DB can never
        // gain an index that cutover would then drop (I-NT2).
        validate_sync_index_migration(conn, m)?;
    }

    if let MigrationKind::CreateSyncTable { table } = m.kind {
        // Validated the same way on every DB, so a never-synced DB can't gain a table a
        // CRR DB would refuse. Not CRR-prepared, it is applied plainly below and cutover
        // converts the table.
        let stmts = validate_create_sync_table_migration(conn, m, table)?;
        #[cfg(feature = "sync")]
        if yapstack_sync::schema::is_crr(conn, "sessions").map_err(sync_to_rusqlite)? {
            return apply_create_sync_table_on_crr(conn, m, table, &stmts, start, before_record);
        }
        #[cfg(not(feature = "sync"))]
        let _ = stmts;
    }

    #[cfg(feature = "sync")]
    if m.kind == MigrationKind::Plain {
        // On a CRR-prepared DB, sync-table schema changes MUST route through
        // cr-sqlite's alter wrapping or they silently desync the clock/pks shadow
        // tables. Enforce this (F3), don't merely document it.
        if yapstack_sync::schema::is_crr(conn, "sessions").map_err(sync_to_rusqlite)? {
            match parse_single_alter_table(m.sql) {
                // A clean single `ALTER TABLE <sync_table>`: wrap in
                // crsql_begin_alter/crsql_commit_alter so the clock/pks shadow tables are
                // rebuilt and the new column backfills at col_version=1. crsql_alter runs
                // its own transaction, so the bookkeeping row is recorded immediately
                // after (autocommit). The only non-atomic window — the alter commits but
                // the (local, single-row) bookkeeping insert fails — is vanishingly
                // unlikely; on a re-run the ALTER would fail loudly (duplicate column)
                // rather than corrupt, and the column is already present.
                Some(table) if yapstack_sync::schema::SYNC_TABLES.contains(&table.as_str()) => {
                    yapstack_sync::schema::crsql_alter(conn, &table, m.sql)
                        .map_err(sync_to_rusqlite)?;
                    return record_migration(
                        conn,
                        m,
                        start.elapsed().as_nanos() as i64,
                        before_record,
                    );
                }
                // NOT a clean wrapped single ALTER. If it nonetheless references a sync
                // table (bare ALTER, multi-statement batch, DROP, etc.), applying it
                // plainly would corrupt cr-sqlite's shadow tables — FAIL LOUDLY.
                _ => {
                    if let Some(t) = mentions_sync_table(m.sql) {
                        return Err(crr_unsafe_migration_err(m, &t));
                    }
                }
            }
        }
    }

    // IMMEDIATE waits its turn when another process is migrating. A transaction that starts by
    // reading, as v18's does, would fail at once when it came to write.
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let res = if m.kind == MigrationKind::SyncTrigger {
        apply_sync_trigger_sql(conn, m)
    } else {
        conn.execute_batch(m.sql)
    }
    .and_then(|()| record_migration(conn, m, start.elapsed().as_nanos() as i64, before_record));
    match res {
        Ok(()) => conn.execute_batch("COMMIT;"),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(e)
        }
    }
}

/// Run a [`MigrationKind::SyncTrigger`] migration inside the caller's
/// transaction, and refuse it (the caller rolls back) when it did more than its kind may:
/// wrote a row, changed anything on a synced table except the app's own triggers, or left a
/// trigger whose body names a synced table. The effect is checked rather than the SQL,
/// because a trigger's body holds statements of its own. The same on every DB, so a
/// never-synced one can't take what a CRR one would refuse.
fn apply_sync_trigger_sql(conn: &Connection, m: &Migration) -> rusqlite::Result<()> {
    let rows_before = conn.total_changes();
    let schema_before = sync_table_schema(conn)?;
    let triggers_before = app_triggers(conn)?;
    conn.execute_batch(m.sql)?;
    if conn.total_changes() != rows_before {
        return Err(migration_refusal(m, "it writes rows"));
    }
    if sync_table_schema(conn)? != schema_before {
        return Err(migration_refusal(
            m,
            "it changes a synced table beyond the app's own triggers",
        ));
    }
    for (name, sql) in app_triggers(conn)? {
        if triggers_before.get(&name) == Some(&sql) {
            continue;
        }
        if let Some(table) = trigger_body_names_sync_table(&sql) {
            return Err(migration_refusal(
                m,
                &format!("trigger `{name}` names the synced table `{table}` in its body"),
            ));
        }
    }
    Ok(())
}

/// Every trigger but cr-sqlite's, with its SQL.
fn app_triggers(conn: &Connection) -> rusqlite::Result<std::collections::HashMap<String, String>> {
    conn.prepare(
        "SELECT name, sql FROM sqlite_master \
         WHERE type = 'trigger' AND name NOT LIKE '%\\_\\_crsql\\_%' ESCAPE '\\'",
    )?
    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect()
}

/// The synced table a trigger's body reads or writes, if any. A trigger that writes one
/// would make every device publish its own copy of a change, and cutover can't rename a
/// table that a trigger's body names.
fn trigger_body_names_sync_table(sql: &str) -> Option<String> {
    #[cfg(feature = "sync")]
    {
        let upper = sql.to_ascii_uppercase();
        let begin = upper.match_indices("BEGIN").map(|(i, _)| i).find(|&i| {
            let around =
                |c: Option<char>| c.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
            around(upper[..i].chars().next_back()) && around(upper[i + 5..].chars().next())
        })?;
        mentions_sync_table(&sql[begin..])
    }
    #[cfg(not(feature = "sync"))]
    {
        let _ = sql;
        None
    }
}

/// The SQL of every table, index and cr-sqlite trigger of the synced tables. A build
/// without sync doesn't know which tables those are, nor has any CRR to protect.
fn sync_table_schema(conn: &Connection) -> rusqlite::Result<Vec<(String, Option<String>)>> {
    #[cfg(feature = "sync")]
    {
        conn.prepare(
            "SELECT name, sql, tbl_name FROM sqlite_master \
             WHERE type <> 'trigger' OR name LIKE '%\\_\\_crsql\\_%' ESCAPE '\\' ORDER BY name",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))?
        .filter(|row| !matches!(row, Ok((_, _, table)) if !names_sync_table(table)))
        .map(|row| row.map(|(name, sql, _)| (name, sql)))
        .collect()
    }
    #[cfg(not(feature = "sync"))]
    {
        let _ = conn;
        Ok(Vec::new())
    }
}

/// Apply a validated `CreateSyncTable` migration on a CRR DB: the CREATE, then the
/// conversion ([`yapstack_sync::schema::ensure_crr`], which puts `foreign_keys` back as
/// it found it), then the indexes and the bookkeeping row in one transaction. The
/// migration is recorded last and every step is idempotent, so a run cut short anywhere
/// leaves it unrecorded and the next run finishes it.
#[cfg(feature = "sync")]
fn apply_create_sync_table_on_crr(
    conn: &Connection,
    m: &Migration,
    table: &str,
    stmts: &[&str],
    start: std::time::Instant,
    before_record: BeforeRecord,
) -> rusqlite::Result<()> {
    let Some((create, indexes)) = stmts.split_first() else {
        return Err(migration_refusal(m, "no CREATE TABLE statement"));
    };
    conn.execute_batch(create)?;
    yapstack_sync::schema::ensure_crr(conn, table).map_err(sync_to_rusqlite)?;
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let res = indexes
        .iter()
        .try_for_each(|i| conn.execute_batch(i))
        .and_then(|()| record_migration(conn, m, start.elapsed().as_nanos() as i64, before_record));
    match res {
        Ok(()) => conn.execute_batch("COMMIT;"),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(e)
        }
    }
}

/// The loud error for a SyncIndex or CreateSyncTable migration that breaks its kind's
/// rules.
fn migration_refusal(m: &Migration, why: &str) -> rusqlite::Error {
    let kind = match m.kind {
        MigrationKind::Plain => "Plain",
        MigrationKind::SyncIndex => "SyncIndex",
        MigrationKind::CreateSyncTable { .. } => "CreateSyncTable",
        MigrationKind::SyncTrigger => "SyncTrigger",
    };
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(format!(
            "{kind} migration v{} ({}): {why}. Refusing to apply.",
            m.version, m.description
        )),
    )
}

/// The non-empty, trimmed `;`-separated statements of `sql`. Only a split: callers that
/// check statement by statement refuse what could hide one first ([`checked_statements`]).
fn sql_statements(sql: &str) -> impl Iterator<Item = &str> {
    sql.split(';').map(str::trim).filter(|s| !s.is_empty())
}

/// The statements of a migration that is checked statement by statement. SQL comments
/// are refused outright, so no statement can hide from the check, and so is a `;` inside
/// quotes, which the split would cut a statement at.
fn checked_statements(m: &Migration) -> rusqlite::Result<Vec<&'static str>> {
    if m.sql.contains("--") || m.sql.contains("/*") {
        return Err(migration_refusal(m, "SQL comments are not allowed"));
    }
    let mut close: Option<char> = None;
    for c in m.sql.chars() {
        match close {
            Some(q) if c == q => close = None,
            Some(_) if c == ';' => {
                return Err(migration_refusal(
                    m,
                    "a `;` inside quotes (statements are split on `;`)",
                ));
            }
            Some(_) => {}
            None => {
                close = match c {
                    '\'' | '"' | '`' => Some(c),
                    '[' => Some(']'),
                    _ => None,
                }
            }
        }
    }
    Ok(sql_statements(m.sql).collect())
}

/// Check a [`MigrationKind::SyncIndex`] migration before it runs (ADR
/// 0006 §1). It restricts rather than parses. Each statement must be one of:
///   * `CREATE INDEX IF NOT EXISTS <name> ON <table>(…) [WHERE …]`;
///   * `DROP INDEX IF EXISTS <name>`, only when a later statement of the same
///     migration re-creates `<name>` (the way to replace an index whose shape
///     changed, since `IF NOT EXISTS` matches on the name alone).
///
/// `<table>` is a bare sync-table name; the rest is [`validate_index_statements`].
fn validate_sync_index_migration(conn: &Connection, m: &Migration) -> rusqlite::Result<()> {
    let stmts = checked_statements(m)?;
    validate_index_statements(conn, m, &stmts, |table| {
        if names_sync_table(table) {
            Ok(())
        } else {
            Err(format!("`{table}` is not a sync table"))
        }
    })
}

/// Check a [`MigrationKind::CreateSyncTable`] migration of `table` before it
/// runs (ADR 0006 §1), returning its statements. Like [`validate_sync_index_migration`]
/// it restricts rather than parses:
///   * `table` is a sync table added after cutover ([`creatable_sync_table`]);
///   * the first statement is `CREATE TABLE IF NOT EXISTS <table>(…)` with `<table>`
///     bare (no quotes, no schema prefix), so it creates exactly that table;
///   * it has no `UNIQUE`: the CRR rebuild strips every non-PK UNIQUE, so a never-synced
///     DB would enforce what a synced one doesn't, and uniqueness on a synced table is
///     app-layer (`uniqueness`). A string that merely contains the word is refused too;
///   * every later statement is a `CREATE INDEX IF NOT EXISTS … ON <table>(…)` (or a
///     re-created `DROP INDEX`), checked as [`validate_index_statements`] does.
fn validate_create_sync_table_migration(
    conn: &Connection,
    m: &Migration,
    table: &str,
) -> rusqlite::Result<Vec<&'static str>> {
    if !creatable_sync_table(table) {
        return Err(migration_refusal(
            m,
            &format!("`{table}` is not a sync table added after cutover"),
        ));
    }
    let stmts = checked_statements(m)?;
    let Some((create, rest)) = stmts.split_first() else {
        return Err(migration_refusal(m, "no CREATE TABLE statement"));
    };
    let head: Vec<&str> = create
        .find('(')
        .map(|open| create[..open].split_whitespace().collect())
        .unwrap_or_default();
    let keywords = ["CREATE", "TABLE", "IF", "NOT", "EXISTS"];
    let creates_table = head.len() == keywords.len() + 1
        && head
            .iter()
            .zip(keywords)
            .all(|(w, k)| w.eq_ignore_ascii_case(k))
        && head[keywords.len()] == table
        && is_bare_ident(table);
    if !creates_table {
        return Err(migration_refusal(
            m,
            &format!(
                "the first statement is not `CREATE TABLE IF NOT EXISTS {table}(…)`: {}",
                sql_preview(create)
            ),
        ));
    }
    let unique = stmts.iter().any(|s| {
        s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|w| w.eq_ignore_ascii_case("UNIQUE"))
    });
    if unique {
        return Err(migration_refusal(
            m,
            &format!(
                "UNIQUE in a synced table: the CRR rebuild drops it, so `{table}` would \
                 enforce it only until cutover (enforce it in the app layer)"
            ),
        ));
    }
    validate_index_statements(conn, m, rest, |t| {
        if t == table {
            Ok(())
        } else {
            Err(format!("an index on `{t}`, not on `{table}`"))
        }
    })?;
    Ok(stmts)
}

/// Check guarded index statements (see [`validate_sync_index_migration`]) whose
/// `CREATE`s name a table `on_table` accepts.
///
/// `<name>` is a bare `idx_[a-z0-9_]+` identifier, never a cr-sqlite internal
/// (`__crsql`), and `<table>` is bare too. No quotes, no schema prefix, so what is
/// checked is exactly what SQLite resolves. A DROP target must be absent or a declared,
/// non-UNIQUE index on the same table its re-create names, so a DROP can never remove a
/// constraint's autoindex, a UNIQUE index or another table's index. A CREATE's name must
/// be absent or already an index on the table it names, so `IF NOT EXISTS` can't turn it
/// into a no-op because another table holds the name.
///
/// Every declared UNIQUE index is refused, even one over exactly the PK: the
/// vendored cr-sqlite rejects any unique index whose origin isn't `pk`
/// (`vendor/cr-sqlite/core/rs/core/src/tableinfo.rs`), which would break later
/// wrapped ALTERs and trigger heal, and cutover drops UNIQUE indexes anyway.
/// Uniqueness on a synced table is app-layer (`uniqueness`).
fn validate_index_statements(
    conn: &Connection,
    m: &Migration,
    statements: &[&str],
    on_table: impl Fn(&str) -> Result<(), String>,
) -> rusqlite::Result<()> {
    let refuse = |why: String| migration_refusal(m, &why);
    let mut stmts = Vec::new();
    for stmt in statements {
        let parsed = parse_index_stmt(stmt).ok_or_else(|| {
            refuse(format!(
                "not a `CREATE INDEX IF NOT EXISTS idx_… ON <sync_table>(…)` or a re-created \
                 `DROP INDEX IF EXISTS idx_…` statement: {}",
                sql_preview(stmt)
            ))
        })?;
        match &parsed {
            IndexStmt::Create {
                unique: true,
                table,
                ..
            } => {
                return Err(refuse(format!(
                    "UNIQUE index on `{table}`: cr-sqlite refuses any UNIQUE index a \
                     CRR table doesn't get from its PRIMARY KEY (enforce it in the app layer)"
                )));
            }
            IndexStmt::Create { table, .. } => on_table(table).map_err(refuse)?,
            IndexStmt::Drop { .. } => {}
        }
        stmts.push(parsed);
    }
    for (i, st) in stmts.iter().enumerate() {
        let IndexStmt::Drop { name } = st else {
            continue;
        };
        let Some(table) = stmts[i + 1..].iter().find_map(|later| match later {
            IndexStmt::Create { name: n, table, .. } if n == name => Some(table),
            _ => None,
        }) else {
            return Err(refuse(format!(
                "`DROP INDEX IF EXISTS {name}` is not followed by a CREATE of the same index"
            )));
        };
        let target: Option<(String, String, bool, i64)> = conn
            .query_row(
                "SELECT m.type, m.tbl_name, m.sql IS NOT NULL, \
                        coalesce((SELECT il.\"unique\" FROM pragma_index_list(m.tbl_name) il \
                                  WHERE il.name = m.name), 1) \
                 FROM sqlite_master m WHERE m.name = ?1",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        if let Some((ty, tbl, declared, unique)) = target {
            if ty != "index" || tbl != *table || !declared || unique != 0 {
                return Err(refuse(format!(
                    "`DROP INDEX IF EXISTS {name}` targets a {} on `{tbl}`; only a declared, \
                     non-UNIQUE index on `{table}` (the table its re-create names) may be dropped",
                    if ty != "index" {
                        ty.as_str()
                    } else if !declared {
                        "constraint's autoindex"
                    } else if unique != 0 {
                        "UNIQUE index"
                    } else {
                        "index"
                    }
                )));
            }
        }
    }
    // After the DROP checks, so a re-created index's DROP is judged first. `IF NOT
    // EXISTS` matches on the name alone, so a same-named object on another table would
    // make a CREATE a silent no-op.
    for st in &stmts {
        let IndexStmt::Create { name, table, .. } = st else {
            continue;
        };
        let owner: Option<(String, String)> = conn
            .query_row(
                "SELECT type, tbl_name FROM sqlite_master WHERE name = ?1",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        if let Some((ty, tbl)) = owner.filter(|(ty, tbl)| ty != "index" || tbl != table) {
            return Err(refuse(format!(
                "`{name}` already names a {ty} on `{tbl}`, so `CREATE INDEX IF NOT EXISTS \
                 {name} ON {table}` would create nothing"
            )));
        }
    }
    Ok(())
}

/// Whether `table` is a CRR sync table. A build without sync can't tell, and has no
/// CRR tables for the distinction to protect, so it accepts any bare table name.
fn names_sync_table(table: &str) -> bool {
    #[cfg(feature = "sync")]
    return yapstack_sync::schema::SYNC_TABLES.contains(&table);
    #[cfg(not(feature = "sync"))]
    {
        let _ = table;
        true
    }
}

/// Whether a `CreateSyncTable` migration may create `table`: a `SYNC_TABLES` entry after
/// the cutover set, so it is gated at a level above 0. A build without sync can't tell and
/// accepts any name, as [`names_sync_table`] does. Tests may also create `shares`: no table
/// has been added since cutover, so they drop that leaf table and re-create it instead.
fn creatable_sync_table(table: &str) -> bool {
    #[cfg(all(feature = "sync", test))]
    if table == "shares" {
        return true;
    }
    #[cfg(feature = "sync")]
    return yapstack_sync::schema::SYNC_TABLES[yapstack_sync::schema::CUTOVER_SYNC_TABLE_COUNT..]
        .contains(&table);
    #[cfg(not(feature = "sync"))]
    {
        let _ = table;
        true
    }
}

/// One guarded index statement (see [`validate_index_statements`]), borrowing its names
/// from the statement.
enum IndexStmt<'a> {
    Create {
        unique: bool,
        name: &'a str,
        table: &'a str,
    },
    Drop {
        name: &'a str,
    },
}

/// A bare lower-case identifier (`[a-z_][a-z0-9_]*`): no quotes, no schema prefix.
fn is_bare_ident(t: &str) -> bool {
    t.bytes()
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b == b'_')
        && t.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A name a SyncIndex migration may create or drop: bare `idx_[a-z0-9_]+`, never a
/// cr-sqlite internal.
fn is_sync_index_name(t: &str) -> bool {
    t.len() > 4 && t.starts_with("idx_") && is_bare_ident(t) && !t.contains("__crsql")
}

/// Parse a `CREATE [UNIQUE] INDEX IF NOT EXISTS <name> ON <table>(…) [WHERE …]` or a
/// `DROP INDEX IF EXISTS <name>` statement with bare names (see
/// [`validate_index_statements`]), or `None` for anything else (including a
/// guard-less `CREATE INDEX`, which fails on a DB that already has the index).
fn parse_index_stmt(stmt: &str) -> Option<IndexStmt<'_>> {
    let words: Vec<&str> = stmt.split_whitespace().collect();
    let is = |ws: &[&str], i: usize, w: &str| ws.get(i).is_some_and(|t| t.eq_ignore_ascii_case(w));
    if is(&words, 0, "DROP") {
        let ok = words.len() == 5
            && is(&words, 1, "INDEX")
            && is(&words, 2, "IF")
            && is(&words, 3, "EXISTS")
            && is_sync_index_name(words[4]);
        return ok.then(|| IndexStmt::Drop { name: words[4] });
    }
    let open = stmt.find('(')?;
    let head: Vec<&str> = stmt[..open].split_whitespace().collect();
    let unique = is(&head, 1, "UNIQUE");
    let o = usize::from(unique);
    if !(is(&head, 0, "CREATE")
        && is(&head, 1 + o, "INDEX")
        && is(&head, 2 + o, "IF")
        && is(&head, 3 + o, "NOT")
        && is(&head, 4 + o, "EXISTS")
        && is(&head, 6 + o, "ON")
        && head.len() == 8 + o)
    {
        return None;
    }
    let (name, table) = (head[5 + o], head[7 + o]);
    if !is_sync_index_name(name) || !is_bare_ident(table) {
        return None;
    }
    // The key list ends at the paren matching `open`; after it only a partial-index
    // WHERE clause may follow.
    let mut depth = 0usize;
    let close = stmt
        .char_indices()
        .skip_while(|(i, _)| *i < open)
        .find_map(|(i, c)| {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
            None
        })?;
    let rest = stmt[close + 1..].trim_start();
    let where_ok = rest.is_empty()
        || rest
            .split_whitespace()
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("WHERE"));
    if !where_ok || close == open + 1 {
        return None;
    }
    Some(IndexStmt::Create {
        unique,
        name,
        table,
    })
}

/// If `sql` references any CRR sync table as a whole identifier token, return the
/// first such table. Conservative word-boundary scan (F3): the SQL is tokenized on
/// non-identifier characters, so `sessions` matches but `my_sessions_backup` does
/// not. A comment or string literal that merely mentions a table name is a tolerable
/// false positive (it fails a migration loudly); silent clock corruption is not.
#[cfg(feature = "sync")]
fn mentions_sync_table(sql: &str) -> Option<String> {
    let tokens: std::collections::HashSet<String> = sql
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_lowercase())
        .collect();
    yapstack_sync::schema::SYNC_TABLES
        .iter()
        .find(|t| tokens.contains(&t.to_ascii_lowercase()))
        .map(|t| (*t).to_string())
}

/// The loud error for an unsafe sync-table migration on a CRR DB (F3): names the
/// offending migration, the table, and the one-ALTER-per-version rule.
#[cfg(feature = "sync")]
fn crr_unsafe_migration_err(m: &Migration, table: &str) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(format!(
            "migration v{} ({}) references CRR sync table `{table}` on a cr-sqlite database \
             but is not a single wrapped `ALTER TABLE {table} …` statement. Applying it \
             plainly would desync cr-sqlite's clock/pks shadow tables and corrupt sync. Rule: \
             a sync-table schema change must be exactly ONE `ALTER TABLE <sync_table> …` per \
             migration version (auto-routed through crsql_begin_alter/commit_alter); split \
             multi-step changes across versions. Refusing to apply.",
            m.version, m.description
        )),
    )
}

/// Extract the table name from a single `ALTER TABLE <name> …` statement, or
/// `None` if `sql` is not exactly one ALTER TABLE statement.
#[cfg(feature = "sync")]
fn parse_single_alter_table(sql: &str) -> Option<String> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.contains(';') {
        return None; // multi-statement batch: apply plainly
    }
    let mut it = trimmed.split_whitespace();
    if !it.next()?.eq_ignore_ascii_case("ALTER") {
        return None;
    }
    if !it.next()?.eq_ignore_ascii_case("TABLE") {
        return None;
    }
    let name = it
        .next()?
        .trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']' || c == '\'');
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Convert a `yapstack_sync::SyncError` into a `rusqlite::Error` so the CRR-wrapped
/// migration path fits the runner's `rusqlite::Result`.
#[cfg(feature = "sync")]
fn sync_to_rusqlite(e: yapstack_sync::SyncError) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(e.to_string()),
    )
}

/// How many characters of statement text a failure message carries.
/// Enough for the verb + target table (`UPDATE segments SET deleted_at = …`),
/// which is all a bug hunt needs to identify the failing call site.
const SQL_LOG_PREVIEW_CHARS: usize = 40;

/// Whitespace-collapsed leading slice of a statement, for failure logs.
///
/// **SQL TEXT ONLY.** Bound parameter values are NEVER logged: they carry user
/// content (transcript text, note titles, folder names) and the subscriber's PII
/// contract forbids it (see `logging.rs`). Every statement this backend serves is
/// a literal in `db.ts` with `$N` placeholders, so the text itself is static.
pub fn sql_preview(sql: &str) -> String {
    // Collapse runs of whitespace, stopping one word PAST the budget so the
    // truncation marker below is only added when there really was more. Bounded
    // by the budget, so this stays O(budget) rather than O(statement).
    let mut collapsed = String::with_capacity(SQL_LOG_PREVIEW_CHARS + 8);
    for word in sql.split_whitespace() {
        if collapsed.chars().count() > SQL_LOG_PREVIEW_CHARS {
            break;
        }
        if !collapsed.is_empty() {
            collapsed.push(' ');
        }
        collapsed.push_str(word);
    }
    if let Some((cut, _)) = collapsed.char_indices().nth(SQL_LOG_PREVIEW_CHARS) {
        collapsed.truncate(cut);
        collapsed.push('…');
    }
    collapsed
}

#[cfg(test)]
mod tests;
