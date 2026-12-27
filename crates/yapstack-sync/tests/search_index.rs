// SPDX-License-Identifier: AGPL-3.0-only
//! The search index holds what a fresh one would, whatever happens to the library, and a
//! change costs the same however big the library is.

use std::path::{Path, PathBuf};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use rusqlite::types::Value;
use rusqlite::{Connection, StatementStatus};
use uuid::Uuid;
use yapstack_library::{search, SearchQuery, View};
use yapstack_schema::search_index::renumber_step;
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::transport::MockRelay;
use yapstack_sync::{outbox, schema, CrsqlDb, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};

const WORDS: [&str; 8] = [
    "budget",
    "penguin",
    "launch",
    "invoice",
    "garden",
    "meeting",
    "café",
    "follow-up",
];

/// Each index, the rows a fresh one would hold, and its columns.
const INDEXES: [(&str, &str, &str); 4] = [
    (
        "segments_fts",
        "SELECT id, session_id, text FROM segments WHERE deleted_at IS NULL AND hidden = 0 \
         AND (auto_hidden_by IS NULL OR keep_visible IS 1)",
        "segment_id UNINDEXED, session_id UNINDEXED, text",
    ),
    (
        "notes_fts",
        "SELECT id, session_id, content FROM notes",
        "note_id UNINDEXED, session_id UNINDEXED, content",
    ),
    (
        "sessions_fts",
        "SELECT id, title FROM sessions",
        "session_id UNINDEXED, title",
    ),
    (
        "dictations_fts",
        "SELECT id, output_text, input_text FROM dictation_history",
        "dictation_id UNINDEXED, output_text, input_text",
    ),
];

fn migrate(conn: &Connection, versions: std::ops::RangeInclusive<i64>) {
    for m in yapstack_schema::migrations() {
        if !versions.contains(&m.version) {
            continue;
        }
        // The desktop's runner takes a synced table's new column this way too.
        if m.sql.trim().starts_with("ALTER TABLE segments")
            && schema::is_crr(conn, "segments").unwrap()
        {
            schema::crsql_alter(conn, "segments", m.sql.trim().trim_end_matches(';')).unwrap();
        } else {
            conn.execute_batch(m.sql)
                .unwrap_or_else(|e| panic!("v{}: {e}", m.version));
        }
    }
}

fn open(path: &Path) -> CrsqlDb {
    let db = CrsqlDb::open(path).unwrap();
    yapstack_schema::apply_pragmas(db.conn()).unwrap();
    db
}

fn turn_sync_on(conn: &Connection) {
    schema::apply_out_of_band_alters(conn).unwrap();
    schema::crr_migrate(conn).unwrap();
}

async fn sync(conn: &Connection, relay: &MockRelay, id: u128) {
    let cipher = ChangesetCipher::new(
        [7u8; 32],
        1,
        Uuid::nil(),
        SYNC_SCHEMA_VERSION,
        CRSQLITE_ENGINE_VERSION,
    );
    let r = outbox::drain_once(conn, &cipher, relay, Uuid::from_u128(id), 1, 1)
        .await
        .unwrap();
    assert!(r.first_transport_error().is_none(), "{r:?}");
}

fn rows(conn: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut stmt = conn.prepare(sql).unwrap();
    let columns = stmt.column_count();
    stmt.query_map([], |r| (0..columns).map(|i| r.get(i)).collect())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Every index against one built from scratch, then the any-word search against the same
/// library with its index rebuilt.
fn check(conn: &Connection, dir: &Path, context: &str) {
    for (fts, source, columns) in INDEXES {
        conn.execute_batch(&format!(
            "INSERT INTO {fts} ({fts}) VALUES ('integrity-check');
             DROP TABLE IF EXISTS temp.fresh;
             CREATE VIRTUAL TABLE temp.fresh USING fts5({columns},
                 tokenize = 'porter unicode61 remove_diacritics 2');
             INSERT INTO temp.fresh {source};"
        ))
        .unwrap_or_else(|e| panic!("{context}: {fts}: {e}"));
        assert_eq!(
            rows(conn, &format!("SELECT * FROM {fts} ORDER BY 1")),
            rows(conn, "SELECT * FROM temp.fresh ORDER BY 1"),
            "{context}: {fts}"
        );
        for word in WORDS {
            let found = |table: &str, name: &str| {
                rows(
                    conn,
                    &format!("SELECT * FROM {table} WHERE {name} MATCH '\"{word}\"' ORDER BY 1"),
                )
            };
            assert_eq!(
                found(fts, fts),
                found("temp.fresh", "fresh"),
                "{context}: {word} in {fts}"
            );
        }
    }

    let copy = dir.join(format!("{}.db", Uuid::new_v4()));
    conn.execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
        .unwrap();
    let rebuilt = Connection::open(copy).unwrap();
    rebuilt
        .execute_batch("DELETE FROM segments_fts_blocks;")
        .unwrap();
    for (fts, source, _) in INDEXES {
        rebuilt
            .execute_batch(&format!("DELETE FROM {fts}; INSERT INTO {fts} {source};"))
            .unwrap();
    }
    while renumber_step(&rebuilt, 50).unwrap() {}
    for query in [
        "budget",
        "penguin launch",
        "garden invoice café",
        "\"budget meeting\"",
    ] {
        assert_eq!(
            hits(conn, query),
            hits(&rebuilt, query),
            "{context}: {query}"
        );
    }
}

/// What a search finds, in order. Which of several equally good lines stands for its session
/// depends on the order they were indexed in, so that isn't compared.
fn hits(conn: &Connection, query: &str) -> Vec<String> {
    let view = View {
        dictations_sent_elsewhere: true,
        ..View::default()
    };
    let query = SearchQuery {
        query: query.into(),
        limit: Some(100),
        ..SearchQuery::default()
    };
    search(conn, &view, &query)
        .unwrap()
        .items
        .iter()
        .map(|h| {
            format!(
                "{:?} {:?} {:?} {:?} {:?}",
                h.kind, h.session_id, h.dictation_id, h.matched, h.more_in_session
            )
        })
        .collect()
}

struct Device {
    db: CrsqlDb,
    path: PathBuf,
    id: u128,
    /// Counts up, so that no two things are made in the same second.
    made: u32,
    upgraded: bool,
    synced: bool,
}

impl Device {
    /// A library from before v33, as the first release with v34 finds it.
    fn new(dir: &Path, id: u128) -> Self {
        let path = dir.join(format!("{id}-0.db"));
        let db = open(&path);
        migrate(db.conn(), 1..=32);
        Device {
            db,
            path,
            id,
            made: 0,
            upgraded: false,
            synced: false,
        }
    }

    fn upgrade(&mut self) {
        if !std::mem::replace(&mut self.upgraded, true) {
            migrate(self.db.conn(), 33..=i64::MAX);
            while renumber_step(self.db.conn(), 5).unwrap() {}
        }
    }

    fn turn_sync_on(&mut self) {
        if !std::mem::replace(&mut self.synced, true) {
            turn_sync_on(self.db.conn());
        }
    }

    /// Copies the library into a new file without its free space, as turning sync on does.
    fn compact(&mut self, dir: &Path) {
        self.made += 1;
        let next = dir.join(format!("{}-{}.db", self.id, self.made));
        self.db
            .conn()
            .execute("VACUUM INTO ?1", [next.to_str().unwrap()])
            .unwrap();
        self.db = open(&next);
        self.path = next;
    }

    /// One random change, as the app makes them.
    fn change(&mut self, rng: &mut StdRng) {
        let conn = self.db.conn();
        let words = {
            let n = rng.gen_range(1..5);
            (0..n)
                .map(|_| WORDS[rng.gen_range(0..WORDS.len())])
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut pick = |table: &str| -> Option<String> {
            let ids = rows(conn, &format!("SELECT id FROM {table} ORDER BY id"));
            let Value::Text(id) = ids.get(rng.gen_range(0..ids.len().max(1)))?[0].clone() else {
                panic!("an id that isn't text");
            };
            Some(id)
        };
        let session = pick("sessions");
        let segment = pick("segments");
        let note = pick("notes");
        let dictation = pick("dictation_history");
        self.made += 1;
        let id = format!("{}-{}", self.id, self.made);
        let at = format!("2026-01-{:02} 10:00:{:02}", self.id, self.made % 60);
        let what = rng.gen_range(0..16);
        let run = |sql: &str, values: &[Option<&String>]| {
            conn.execute(sql, rusqlite::params_from_iter(values))
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
        };
        let words = Some(&words);
        match what {
            0 | 1 => run(
                "INSERT INTO sessions (id, title, created_at, source) VALUES (?1, ?2, ?3, 'Mic')",
                &[Some(&id), words, Some(&at)],
            ),
            2..=4 if session.is_some() => run(
                "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
                 chunk_duration_seconds) VALUES (?1, ?2, 'Mic', ?3, 0, 5)",
                &[Some(&id), session.as_ref(), words],
            ),
            5 if session.is_some() => run(
                "INSERT INTO notes (id, session_id, content) VALUES ('n' || ?1, ?1, ?2) \
                 ON CONFLICT (id) DO UPDATE SET content = excluded.content",
                &[session.as_ref(), words],
            ),
            6 | 7 => run(
                "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, \
                 output_action, created_at) VALUES (?1, 'one', 'One', ?2, 'said ' || ?2, 'paste', ?3)",
                &[Some(&id), words, Some(&at)],
            ),
            8 => {
                run("UPDATE segments SET text = ?2 WHERE id = ?1", &[segment.as_ref(), words]);
                run("UPDATE notes SET content = ?2 WHERE id = ?1", &[note.as_ref(), words]);
            }
            9 => {
                run("UPDATE sessions SET title = ?2 WHERE id = ?1", &[session.as_ref(), words]);
                run(
                    "UPDATE dictation_history SET output_text = ?2 WHERE id = ?1",
                    &[dictation.as_ref(), words],
                );
            }
            10 => run(
                "UPDATE segments SET deleted_at = \
                 CASE WHEN deleted_at IS NULL THEN datetime('now') END WHERE id = ?1",
                &[segment.as_ref()],
            ),
            11 if self.upgraded && !self.made.is_multiple_of(3) => {
                let set = [
                    "auto_hidden_by = 'duplicate:x'",
                    "auto_hidden_by = NULL",
                    "hidden = 0, keep_visible = 1",
                ][rng.gen_range(0..3)];
                run(&format!("UPDATE segments SET {set} WHERE id = ?1"), &[segment.as_ref()]);
            }
            11 => run("UPDATE segments SET hidden = 1 - hidden WHERE id = ?1", &[segment.as_ref()]),
            12 => {
                run("UPDATE segments SET speaker_id = 3 WHERE id = ?1", &[segment.as_ref()]);
                run("UPDATE sessions SET status = 'completed' WHERE id = ?1", &[session.as_ref()]);
                run("UPDATE notes SET updated_at = datetime('now') WHERE id = ?1", &[note.as_ref()]);
                run("UPDATE dictation_history SET slot_name = 'Two' WHERE id = ?1", &[dictation.as_ref()]);
            }
            13 => run("DELETE FROM segments WHERE id = ?1", &[segment.as_ref()]),
            14 => {
                run("DELETE FROM notes WHERE id = ?1", &[note.as_ref()]);
                run("DELETE FROM dictation_history WHERE id = ?1", &[dictation.as_ref()]);
            }
            15 if self.made.is_multiple_of(3) => {
                run("DELETE FROM sessions WHERE id = ?1", &[session.as_ref()]);
            }
            _ => {}
        }
    }
}

/// Two devices change their libraries at random, upgrade, turn sync on, sync and compact
/// them, and lose the lookup index.
#[tokio::test]
async fn search_matches_a_fresh_index_after_any_changes() {
    let mut found = 0;
    for seed in 0..16 {
        let mut rng = StdRng::seed_from_u64(seed);
        let dir = tempfile::tempdir().unwrap();
        let relay = MockRelay::new();
        let mut devices = [Device::new(dir.path(), 1), Device::new(dir.path(), 2)];
        for step in 0..160 {
            let d = &mut devices[rng.gen_range(0..2)];
            match rng.gen_range(0..100) {
                0..80 => d.change(&mut rng),
                80..90 if d.synced => sync(d.db.conn(), &relay, d.id).await,
                80..83 => d.upgrade(),
                83..86 => d.turn_sync_on(),
                90..94 => d.compact(dir.path()),
                94..96 if d.upgraded => d
                    .db
                    .conn()
                    .execute_batch(
                        "DROP INDEX IF EXISTS notes_fts_by_id; DROP INDEX IF EXISTS dictations_fts_by_id;",
                    )
                    .unwrap(),
                _ if d.upgraded => check(d.db.conn(), dir.path(), &format!("seed {seed} step {step}")),
                _ => {}
            }
        }
        for d in &mut devices {
            d.upgrade();
            d.turn_sync_on();
        }
        for i in [0, 1, 0] {
            sync(devices[i].db.conn(), &relay, devices[i].id).await;
        }
        for d in &devices {
            found += hits(d.db.conn(), "budget").len();
            check(
                d.db.conn(),
                dir.path(),
                &format!("seed {seed} device {}", d.id),
            );
        }
    }
    assert!(
        found > 100,
        "the libraries were nearly empty: {found} results"
    );
}

fn one_of_each(conn: &Connection, id: u32) {
    conn.execute_batch(&format!(
        "INSERT INTO sessions (id, title, source) VALUES ('s{id}', 'Budget {id}', 'Mic');
         INSERT INTO segments (id, session_id, source, text, audio_offset_seconds,
             chunk_duration_seconds) VALUES ('g{id}', 's{id}', 'Mic', 'the budget {id}', 0, 5);
         INSERT INTO notes (id, session_id, content) VALUES ('n{id}', 's{id}', '<p>Budget {id}</p>');
         INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text,
             output_action) VALUES ('d{id}', 'one', 'One', 'um budget {id}', 'Budget {id}.', 'paste');"
    ))
    .unwrap();
}

/// Sync delivers a row one column at a time. Only the searchable ones may write to the index:
/// a row goes in once when it appears, and once more for each of them.
#[tokio::test]
async fn a_synced_row_is_indexed_once_per_searchable_column() {
    let dir = tempfile::tempdir().unwrap();
    let relay = MockRelay::new();
    let [a, b] = ["a.db", "b.db"].map(|name| {
        let db = open(&dir.path().join(name));
        migrate(db.conn(), 1..=i64::MAX);
        turn_sync_on(db.conn());
        db
    });
    b.conn()
        .execute_batch("CREATE TABLE writes (fts TEXT NOT NULL);")
        .unwrap();
    for (fts, _, _) in INDEXES {
        b.conn()
            .execute_batch(&format!(
                "CREATE TRIGGER count_{fts} AFTER INSERT ON {fts}_content
                 BEGIN INSERT INTO writes VALUES ('{fts}'); END;"
            ))
            .unwrap();
    }
    one_of_each(a.conn(), 1);
    sync(a.conn(), &relay, 1).await;
    sync(b.conn(), &relay, 2).await;
    let writes = |fts: &str| {
        rows(
            b.conn(),
            &format!("SELECT 1 FROM writes WHERE fts = '{fts}'"),
        )
        .len()
    };
    for (fts, searchable) in [
        ("segments_fts", 2),
        ("notes_fts", 2),
        ("sessions_fts", 1),
        ("dictations_fts", 2),
    ] {
        let writes = writes(fts);
        assert!(
            (1..=1 + searchable).contains(&writes),
            "{fts}: {writes} writes"
        );
    }

    let before = writes("notes_fts");
    b.conn()
        .execute_batch("UPDATE notes SET updated_at = 'later' WHERE id = 'n1'")
        .unwrap();
    assert_eq!(
        writes("notes_fts"),
        before,
        "saving a note's time reindexed it"
    );
}

/// A note moved to another session after its text changed is found under the new session,
/// here and on a device that receives only the move.
#[tokio::test]
async fn a_moved_note_is_found_under_its_new_session() {
    let dir = tempfile::tempdir().unwrap();
    let relay = MockRelay::new();
    let [a, b] = ["a.db", "b.db"].map(|name| {
        let db = open(&dir.path().join(name));
        migrate(db.conn(), 1..=i64::MAX);
        turn_sync_on(db.conn());
        db
    });
    one_of_each(a.conn(), 1);
    a.conn()
        .execute_batch("INSERT INTO sessions (id, title, source) VALUES ('s2', 'Other', 'Mic')")
        .unwrap();
    sync(a.conn(), &relay, 1).await;
    sync(b.conn(), &relay, 2).await;

    a.conn()
        .execute_batch("UPDATE notes SET content = '<p>penguin</p>' WHERE id = 'n1'")
        .unwrap();
    sync(a.conn(), &relay, 1).await;
    sync(b.conn(), &relay, 2).await;
    a.conn()
        .execute_batch("UPDATE notes SET session_id = 's2' WHERE id = 'n1'")
        .unwrap();
    sync(a.conn(), &relay, 1).await;
    sync(b.conn(), &relay, 2).await;

    for db in [&a, &b] {
        let found = hits(db.conn(), "penguin");
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("Some(\"s2\")"), "{found:?}");
    }
}

/// Counted in SQLite's own steps, so a busy machine can't fail it.
#[test]
fn a_change_costs_the_same_in_a_big_library() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn, 1..=i64::MAX);
    let mut filled = 0;
    let mut steps = |size: u32| -> Vec<(&str, i32)> {
        conn.execute_batch("BEGIN").unwrap();
        while filled < size {
            filled += 1;
            one_of_each(&conn, filled);
        }
        conn.execute_batch("COMMIT").unwrap();
        [
            "UPDATE segments SET text = 'changed' WHERE id = 'g5'",
            "UPDATE notes SET content = 'changed' WHERE id = 'n5'",
            "UPDATE sessions SET title = 'changed' WHERE id = 's5'",
            "UPDATE dictation_history SET output_text = 'changed' WHERE id = 'd5'",
            "DELETE FROM notes WHERE id = 'n5'",
            "DELETE FROM dictation_history WHERE id = 'd5'",
        ]
        .map(|sql| {
            conn.execute_batch("SAVEPOINT one").unwrap();
            let mut stmt = conn.prepare(sql).unwrap();
            assert_eq!(stmt.execute([]).unwrap(), 1);
            let steps = stmt.get_status(StatementStatus::VmStep);
            conn.execute_batch("ROLLBACK TO one; RELEASE one").unwrap();
            (sql, steps)
        })
        .into()
    };
    let small = steps(20);
    let big = steps(2000);
    for ((sql, small), (_, big)) in small.into_iter().zip(big) {
        assert!(big < small + 50, "{sql}: {small} steps, then {big}");
    }
}
