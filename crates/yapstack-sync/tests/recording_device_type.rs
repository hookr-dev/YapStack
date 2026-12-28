// SPDX-License-Identifier: AGPL-3.0-only
//! ADR 0017 between devices: what kind of device made a dictation or recording reaches every
//! device that knows the column, and a device that doesn't loses no row and changes none.

use rusqlite::Connection;
use yapstack_sync::transport::MockRelay;
use yapstack_sync::{quarantine, CrsqlDb};

mod support;
use support::{migrate, sync, synced_library};

/// The newest migration of a build without the column.
const OLD: i64 = 37;
const NEW: i64 = i64::MAX;

struct Pair {
    a: CrsqlDb,
    b: CrsqlDb,
    relay: MockRelay,
    _dir: tempfile::TempDir,
}

impl Pair {
    /// `a` is up to date and holds a dictation and a session. `b` runs the build up to
    /// `b_newest`. Neither has synced.
    fn new(b_newest: i64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let pair = Pair {
            a: synced_library(&dir.path().join("a.db"), NEW),
            b: synced_library(&dir.path().join("b.db"), b_newest),
            relay: MockRelay::new(),
            _dir: dir,
        };
        dictate(pair.a.conn(), "from-a");
        run(
            pair.a.conn(),
            "UPDATE dictation_history SET recording_device_type = 'iphone';
             INSERT INTO sessions (id, title, source, recording_device_type)
             VALUES ('s', 'Standup', 'MicOnly', 'windows');",
        );
        pair
    }

    async fn meet(&self) {
        for _ in 0..2 {
            sync(self.a.conn(), &self.relay, 1).await;
            sync(self.b.conn(), &self.relay, 2).await;
        }
    }
}

fn run(conn: &Connection, sql: &str) {
    conn.execute_batch(sql).unwrap();
}

fn dictate(conn: &Connection, id: &str) {
    conn.execute(
        "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, \
         output_action, wav_duration_seconds) VALUES (?1, '1', 'Dictate', 'um hi', 'Hi.', 'paste', 4.5)",
        [id],
    )
    .unwrap();
}

/// Each dictation's id, words, length and one more column.
fn dictations(conn: &Connection, last: &str) -> Vec<(String, String, f64, Option<String>)> {
    conn.prepare(&format!(
        "SELECT id, output_text, wav_duration_seconds, {last} FROM dictation_history ORDER BY id"
    ))
    .unwrap()
    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

fn dictation(id: &str, words: &str, last: Option<&str>) -> (String, String, f64, Option<String>) {
    (id.into(), words.into(), 4.5, last.map(Into::into))
}

fn session(conn: &Connection) -> (String, Option<String>) {
    conn.query_row(
        "SELECT title, recording_device_type FROM sessions WHERE id = 's'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}

#[tokio::test]
async fn the_type_reaches_the_other_device_and_outlives_edits_there() {
    let p = Pair::new(NEW);
    p.meet().await;
    run(
        p.b.conn(),
        "UPDATE dictation_history SET output_text = 'Hello.';
         UPDATE sessions SET title = 'Renamed';",
    );
    p.meet().await;
    for db in [&p.a, &p.b] {
        assert_eq!(
            dictations(db.conn(), "recording_device_type"),
            [dictation("from-a", "Hello.", Some("iphone"))]
        );
        assert_eq!(
            session(db.conn()),
            ("Renamed".into(), Some("windows".into()))
        );
    }
}

#[tokio::test]
async fn a_device_on_the_previous_version_keeps_syncing() {
    let p = Pair::new(OLD);
    dictate(p.b.conn(), "from-b");
    p.meet().await;
    // `b` has every row, and has set aside only the type.
    assert_eq!(
        dictations(p.b.conn(), "NULL"),
        [
            dictation("from-a", "Hi.", None),
            dictation("from-b", "Hi.", None)
        ]
    );
    let waiting = quarantine::replay_status(p.b.conn()).unwrap();
    assert!(waiting.waiting > 0 && waiting.failed == 0, "{waiting:?}");

    run(
        p.b.conn(),
        "UPDATE dictation_history SET output_text = 'Hello.' WHERE id = 'from-a';
         UPDATE sessions SET title = 'Renamed';",
    );
    p.meet().await;
    let expected = [
        dictation("from-a", "Hello.", Some("iphone")),
        dictation("from-b", "Hi.", None),
    ];
    assert_eq!(
        dictations(p.a.conn(), "recording_device_type"),
        expected,
        "an edit there keeps the type here"
    );

    migrate(p.b.conn(), OLD + 1..=NEW);
    p.meet().await;
    assert_eq!(dictations(p.b.conn(), "recording_device_type"), expected);
    for db in [&p.a, &p.b] {
        assert_eq!(
            session(db.conn()),
            ("Renamed".into(), Some("windows".into()))
        );
    }
    let waiting = quarantine::replay_status(p.b.conn()).unwrap();
    assert_eq!((waiting.waiting, waiting.failed), (0, 0));
}
