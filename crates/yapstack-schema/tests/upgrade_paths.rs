// SPDX-License-Identifier: AGPL-3.0-only
//! Libraries every released version left behind, upgraded by the runner: the same result
//! as applying each migration by hand, whatever interrupts it and whoever else has the
//! library open. With the `sync` feature, the same for a library set up for sync.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

use rusqlite::types::Value;
use rusqlite::Connection;
use yapstack_schema::{migrations, newest_version, recorded_versions, run_migrations, Migration};

/// What releases up to alpha.12 stored as a migration's checksum: 48 bytes. Later ones
/// store none.
const OLD_CHECKSUM: [u8; 48] = [0xab; 48];

#[cfg(feature = "sync")]
type Opened = yapstack_sync::CrsqlDb;
#[cfg(not(feature = "sync"))]
struct Opened(Connection);
#[cfg(not(feature = "sync"))]
impl Opened {
    fn conn(&self) -> &Connection {
        &self.0
    }
}

/// Opened as the app opens its writer.
fn open(path: &Path) -> Opened {
    #[cfg(feature = "sync")]
    let db = yapstack_sync::CrsqlDb::open(path).unwrap();
    #[cfg(not(feature = "sync"))]
    let db = Opened(Connection::open(path).unwrap());
    yapstack_schema::apply_pragmas(db.conn()).unwrap();
    db
}

/// Applies the migrations up to `to` by hand: each one's SQL and its bookkeeping row in a
/// transaction, which is all a migration is on a library without sync.
fn apply_by_hand(conn: &Connection, to: i64, checksum: &[u8]) {
    let recorded = recorded_versions(conn).unwrap();
    for m in migrations() {
        if m.version > to || recorded.contains(&m.version) {
            continue;
        }
        conn.execute_batch("BEGIN").unwrap();
        conn.execute_batch(m.sql).unwrap();
        conn.execute(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
             VALUES (?1, ?2, 1, ?3, 7)",
            rusqlite::params![m.version, m.description, checksum],
        )
        .unwrap();
        conn.execute_batch("COMMIT").unwrap();
    }
}

/// The runner, where any failure is an error.
fn upgrade(conn: &Connection) -> Vec<i64> {
    run_migrations(conn, &migrations(), &|_, _| Ok(()), |m, e| {
        eprintln!("v{} failed", m.version);
        Err::<(), rusqlite::Error>(e)
    })
    .unwrap()
}

/// Rows in every table a library at `version` has that a later migration reads or changes.
fn fill(conn: &Connection, version: i64) {
    let at = "'2026-01-02 03:04:05'";
    let mut rows = vec![
        (1, format!("INSERT INTO sessions (id, title, created_at, updated_at) VALUES ('s1', 'Budget review', {at}, {at}), ('s2', 'Standup', {at}, {at})")),
        (1, format!("INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds, created_at) VALUES ('g1', 's1', 'Mic', 'the quarterly budget', 0, 5, {at}), ('g2', 's1', 'System', 'was lower', 5, 5, {at})")),
        (2, format!("INSERT INTO folders (id, name, created_at, updated_at) VALUES ('f1', 'Work', {at}, {at})")),
        (2, "UPDATE sessions SET folder_id = 'f1', is_pinned = 1 WHERE id = 's1'".into()),
        (3, "UPDATE segments SET hidden = 1 WHERE id = 'g2'".into()),
        (4, format!("INSERT INTO notes (id, session_id, content, updated_at) VALUES ('n1', 's1', '<p>budget notes</p>', {at})")),
        (4, format!("INSERT INTO note_versions (id, note_id, content, created_at) VALUES ('nv1', 'n1', '<p>first</p>', {at})")),
        (5, "UPDATE sessions SET wav_file_path = '/tmp/one.mp3', wav_duration_seconds = 10 WHERE id = 's1'".into()),
        (6, format!("INSERT INTO shares (id, folder_id, created_at) VALUES ('sh1', 'f1', {at})")),
        (10, format!("INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, output_action, created_at) VALUES ('d1', 'one', 'One', 'um budget', 'Budget.', 'paste', {at})")),
        (11, format!("INSERT INTO tags (id, name, created_at) VALUES ('t1', 'Money', {at})")),
        (11, format!("INSERT INTO session_tags (session_id, tag_id, created_at) VALUES ('s1', 't1', {at})")),
        (17, format!("INSERT INTO chat_context_settings (context_key, profile_id, updated_at) VALUES ('s1', 'p1', {at})")),
    ];
    rows.push(match version {
        7 => (7, format!("INSERT INTO chat_messages (id, session_id, role, content, created_at) VALUES ('c1', 's1', 'user', 'how much?', {at})")),
        _ => (8, format!("INSERT INTO chat_messages (id, context_key, session_id, role, content, created_at) VALUES ('c1', 's1', 's1', 'user', 'how much?', {at})")),
    });
    for (since, sql) in rows {
        if version >= since {
            conn.execute_batch(&sql)
                .unwrap_or_else(|e| panic!("v{version}: {sql}: {e}"));
        }
    }
}

/// A library as the release at `version` left it, closed.
fn library_at(dir: &Path, version: i64, checksum: &[u8]) -> PathBuf {
    let path = dir.join(format!("v{version}.db"));
    let db = open(&path);
    apply_by_hand(db.conn(), version, checksum);
    fill(db.conn(), version);
    path
}

fn copy_of(path: &Path, name: &str) -> PathBuf {
    let copy = path.with_file_name(name);
    std::fs::copy(path, &copy).unwrap();
    copy
}

fn query(conn: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut stmt = conn.prepare(sql).unwrap();
    let n = stmt.column_count();
    stmt.query_map([], |r| (0..n).map(|i| r.get(i)).collect())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn schema(conn: &Connection) -> Vec<Vec<Value>> {
    query(
        conn,
        "SELECT type, name, tbl_name, rootpage, sql FROM sqlite_master ORDER BY rowid",
    )
}

/// The bookkeeping but for when each migration ran and how long it took.
fn bookkeeping(conn: &Connection) -> Vec<Vec<Value>> {
    query(
        conn,
        "SELECT rowid, version, description, success, typeof(checksum), checksum \
         FROM _sqlx_migrations ORDER BY rowid",
    )
}

/// The tables of a library, without the ones cr-sqlite keeps for itself.
fn tables(conn: &Connection) -> Vec<(String, Vec<String>)> {
    let names = query(
        conn,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '%crsql%' \
         AND name NOT IN ('_sqlx_migrations', 'sqlite_sequence') ORDER BY name",
    );
    let text = |row: &Vec<Value>| match &row[0] {
        Value::Text(t) => t.clone(),
        other => panic!("{other:?}"),
    };
    names
        .iter()
        .map(|row| {
            let table = text(row);
            let columns = query(
                conn,
                &format!("SELECT name FROM pragma_table_info('{table}')"),
            );
            (table, columns.iter().map(text).collect())
        })
        .collect()
}

/// Every row of `tables`, sorted. Leaves out the two values migrations v9 and v15 make up as
/// they run: a time and a random id.
fn rows(conn: &Connection, tables: &[(String, Vec<String>)]) -> Vec<String> {
    let made_up = [
        ("session_folders", "created_at"),
        ("session_audio_parts", "id"),
    ];
    let mut out = Vec::new();
    for (table, columns) in tables {
        let columns: Vec<String> = columns
            .iter()
            .filter(|c| !made_up.contains(&(table.as_str(), c.as_str())))
            .map(|c| format!("\"{c}\""))
            .collect();
        let sql = format!("SELECT {} FROM \"{table}\"", columns.join(", "));
        out.extend(query(conn, &sql).iter().map(|r| format!("{table} {r:?}")));
    }
    out.sort();
    out
}

fn all_rows(conn: &Connection) -> Vec<String> {
    rows(conn, &tables(conn))
}

/// The tables a person's own data is in: not the search indexes, which migrations rebuild.
fn own_tables(conn: &Connection) -> Vec<(String, Vec<String>)> {
    let mut tables = tables(conn);
    tables.retain(|(name, _)| !name.contains("_fts"));
    tables
}

#[test]
fn a_fresh_library_is_the_one_the_migrations_make_by_hand() {
    let dir = tempfile::tempdir().unwrap();
    let by_hand = open(&dir.path().join("by-hand.db"));
    apply_by_hand(by_hand.conn(), i64::MAX, &[]);
    let by_runner = open(&dir.path().join("by-runner.db"));
    let all: Vec<i64> = migrations().iter().map(|m| m.version).collect();
    assert_eq!(upgrade(by_runner.conn()), all);
    assert_eq!(schema(by_runner.conn()), schema(by_hand.conn()));
    assert_eq!(bookkeeping(by_runner.conn()), bookkeeping(by_hand.conn()));
}

/// From every version, the released ones (v15, v18, v34) included.
#[test]
fn every_older_library_upgrades_as_by_hand_and_keeps_its_rows() {
    for from in migrations().iter().map(|m| m.version) {
        let dir = tempfile::tempdir().unwrap();
        let path = library_at(dir.path(), from, &OLD_CHECKSUM);
        let by_hand = open(&copy_of(&path, "by-hand.db"));
        apply_by_hand(by_hand.conn(), i64::MAX, &[]);

        let db = open(&path);
        let conn = db.conn();
        let own = own_tables(conn);
        let rows_before = rows(conn, &own);
        let ledger = format!("SELECT * FROM _sqlx_migrations WHERE version <= {from}");
        let ledger_before = query(conn, &ledger);
        let newer: Vec<i64> = migrations()
            .iter()
            .map(|m| m.version)
            .filter(|v| *v > from)
            .collect();
        assert_eq!(upgrade(conn), newer, "from v{from}");
        assert_eq!(schema(conn), schema(by_hand.conn()), "from v{from}");
        assert_eq!(
            bookkeeping(conn),
            bookkeeping(by_hand.conn()),
            "from v{from}"
        );
        assert_eq!(all_rows(conn), all_rows(by_hand.conn()), "from v{from}");
        assert_eq!(query(conn, &ledger), ledger_before, "from v{from}");
        assert_eq!(rows(conn, &own), rows_before, "from v{from}");
    }
}

/// So the version that wrote it still opens it. Also a library newer than the app: v38 opened
/// by an app that stops at v34.
#[test]
fn a_library_with_nothing_to_apply_is_not_written_to() {
    let dir = tempfile::tempdir().unwrap();
    let path = library_at(dir.path(), newest_version(), &OLD_CHECKSUM);
    let before = std::fs::read(&path).unwrap();
    for newest in [newest_version(), 34] {
        let known: Vec<Migration> = migrations()
            .into_iter()
            .filter(|m| m.version <= newest)
            .collect();
        let db = open(&path);
        let applied = run_migrations(db.conn(), &known, &|_, _| panic!(), |_, e| {
            Err::<(), rusqlite::Error>(e)
        });
        assert!(applied.unwrap().is_empty());
        drop(db);
        assert!(std::fs::read(&path).unwrap() == before, "up to v{newest}");
    }
}

/// Not a test: the process the tests below start, which upgrades a library, waiting before it
/// records each migration, and quits without closing anything before it records `UPGRADE_QUIT_AT`.
#[test]
#[ignore = "started by other tests"]
fn upgrading_process() {
    let var = |name| std::env::var(name).unwrap();
    let quit_at: i64 = var("UPGRADE_QUIT_AT").parse().unwrap();
    let pause = Duration::from_millis(var("UPGRADE_PAUSE_MS").parse().unwrap());
    let db = open(Path::new(&var("UPGRADE_LIBRARY")));
    run_migrations(
        db.conn(),
        &migrations(),
        &|_, m| {
            if m.version == quit_at {
                std::process::exit(9);
            }
            std::thread::sleep(pause);
            Ok(())
        },
        |m, e| {
            eprintln!("v{} failed", m.version);
            Err::<(), rusqlite::Error>(e)
        },
    )
    .unwrap();
}

fn start_upgrading(path: &Path, quit_at: i64, pause_ms: u64) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "upgrading_process", "--ignored", "--nocapture"])
        .env("UPGRADE_LIBRARY", path)
        .env("UPGRADE_QUIT_AT", quit_at.to_string())
        .env("UPGRADE_PAUSE_MS", pause_ms.to_string())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

fn quit_while_upgrading(path: &Path, at: i64) {
    let status = start_upgrading(path, at, 0).wait().unwrap();
    assert_eq!(status.code(), Some(9), "v{at}");
}

/// The app quits with a migration's SQL run and not yet recorded, at each one in turn.
#[test]
fn an_upgrade_cut_short_at_any_migration_leaves_the_version_before_it() {
    let versions: Vec<i64> = migrations().iter().map(|m| m.version).collect();
    let dir = tempfile::tempdir().unwrap();
    let start = library_at(dir.path(), 1, &OLD_CHECKSUM);
    let whole = open(&copy_of(&start, "whole.db"));
    upgrade(whole.conn());
    for pair in versions.windows(2) {
        let (before, at) = (pair[0], pair[1]);
        let path = copy_of(&start, &format!("cut-{at}.db"));
        let stopped = open(&copy_of(&start, &format!("at-{before}.db")));
        apply_by_hand(stopped.conn(), before, &[]);

        quit_while_upgrading(&path, at);
        let db = open(&path);
        assert_eq!(schema(db.conn()), schema(stopped.conn()), "v{at}");
        assert_eq!(bookkeeping(db.conn()), bookkeeping(stopped.conn()), "v{at}");
        assert_eq!(all_rows(db.conn()), all_rows(stopped.conn()), "v{at}");

        upgrade(db.conn());
        assert_eq!(schema(db.conn()), schema(whole.conn()), "v{at}");
        assert_eq!(bookkeeping(db.conn()), bookkeeping(whole.conn()), "v{at}");
        assert_eq!(all_rows(db.conn()), all_rows(whole.conn()), "v{at}");
    }
}

/// The app upgrades while the agent server, another process, reads. Every read finds the rows
/// and the tables of the version it says it is.
#[test]
fn another_process_reads_a_whole_library_during_an_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let path = library_at(dir.path(), 1, &OLD_CHECKSUM);
    let mut app = start_upgrading(&path, 0, 20);
    let mut seen = std::collections::BTreeSet::new();
    loop {
        let done = app.try_wait().unwrap();
        let conn = yapstack_schema::open_read_only(&path).unwrap();
        conn.execute_batch("BEGIN").unwrap();
        let read = query(
            &conn,
            "SELECT (SELECT max(version) FROM _sqlx_migrations), \
             (SELECT count(*) FROM sessions), \
             (SELECT count(*) FROM pragma_table_info('segments') WHERE name = 'hidden'), \
             (SELECT count(*) FROM sqlite_master WHERE name = 'segments_fts'), \
             (SELECT count(*) FROM pragma_table_info('dictation_history') \
                 WHERE name = 'recording_device_type')",
        );
        let Value::Integer(version) = read[0][0] else {
            panic!("{read:?}");
        };
        let has = |since: i64| Value::Integer(i64::from(version >= since));
        assert_eq!(read[0][1..], [Value::Integer(2), has(3), has(12), has(38)]);
        seen.insert(version);
        if let Some(status) = done {
            assert!(status.success());
            break;
        }
    }
    assert_eq!(seen.last(), Some(&newest_version()));
    assert!(seen.len() > 2, "read only {seen:?}");
}

/// Two processes upgrade the same library at once. Each migration runs once, and neither sees
/// a failure.
#[test]
fn two_processes_upgrading_at_once_apply_each_migration_once() {
    let dir = tempfile::tempdir().unwrap();
    let start = library_at(dir.path(), 1, &OLD_CHECKSUM);
    let whole = open(&copy_of(&start, "whole.db"));
    upgrade(whole.conn());
    for round in 0..10 {
        let path = copy_of(&start, &format!("both-{round}.db"));
        for mut process in [0, 1].map(|_| start_upgrading(&path, 0, round % 4)) {
            assert!(process.wait().unwrap().success(), "round {round}");
        }
        let db = open(&path);
        assert_eq!(schema(db.conn()), schema(whole.conn()));
        assert_eq!(bookkeeping(db.conn()), bookkeeping(whole.conn()));
        assert_eq!(all_rows(db.conn()), all_rows(whole.conn()));
    }
}

/// On a library set up for sync, cr-sqlite's alter commits before the version is recorded, so
/// a quit between the two leaves the column there. The next launch records it, and ends with
/// the library an upgrade that wasn't cut short makes.
#[cfg(feature = "sync")]
#[test]
fn a_synced_library_cut_short_at_any_migration_is_finished_by_the_next_launch() {
    use yapstack_sync::schema::{crr_migrate, crr_tables, crr_triggers_are_stale};
    let dir = tempfile::tempdir().unwrap();
    let start = dir.path().join("start.db");
    {
        let db = open(&start);
        apply_by_hand(db.conn(), 18, &[]);
        fill(db.conn(), 18);
        crr_migrate(db.conn()).unwrap();
        db.conn()
            .execute_batch("UPDATE sessions SET title = 'Budget' WHERE id = 's1'")
            .unwrap();
    }
    let sorted = |conn: &Connection| {
        query(
            conn,
            "SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name",
        )
    };
    let whole = open(&copy_of(&start, "whole.db"));
    let newer = upgrade(whole.conn());
    assert_eq!(newer.first(), Some(&31));
    for at in newer {
        let path = copy_of(&start, &format!("cut-{at}.db"));
        quit_while_upgrading(&path, at);
        let db = open(&path);
        let conn = db.conn();
        assert!(!recorded_versions(conn).unwrap().contains(&at));
        upgrade(conn);
        assert_eq!(sorted(conn), sorted(whole.conn()), "v{at}");
        assert_eq!(bookkeeping(conn), bookkeeping(whole.conn()), "v{at}");
        assert_eq!(all_rows(conn), all_rows(whole.conn()), "v{at}");
        for table in crr_tables(conn).unwrap() {
            assert!(!crr_triggers_are_stale(conn, &table).unwrap(), "v{at}");
        }
        let changes = "SELECT \"table\", pk, cid, val FROM crsql_changes ORDER BY 1, 2, 3";
        assert_eq!(query(conn, changes), query(whole.conn(), changes), "v{at}");
    }
}
