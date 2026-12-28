// SPDX-License-Identifier: AGPL-3.0-only
//! ADR 0016 between devices: the app's hides and the user's never undo each other,
//! in whatever order they meet, and with a device that only knows `hidden`.

use std::path::Path;

use rusqlite::Connection;
use uuid::Uuid;
use yapstack_schema::{MigrationKind, VISIBLE_SEGMENT};
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::transport::MockRelay;
use yapstack_sync::{
    outbox, quarantine, schema, CrsqlDb, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION,
};

const OLD: i64 = 34;
const NEW: i64 = i64::MAX;

/// A synced library as the build with migrations up to `newest` keeps it.
fn device(dir: &Path, name: &str, newest: i64) -> CrsqlDb {
    let db = CrsqlDb::open(&dir.join(name)).unwrap();
    let conn = db.conn();
    yapstack_schema::apply_pragmas(conn).unwrap();
    for m in yapstack_schema::migrations() {
        if m.version <= newest {
            conn.execute_batch(m.sql).unwrap();
        }
    }
    schema::apply_out_of_band_alters(conn).unwrap();
    schema::crr_migrate(conn).unwrap();
    db
}

/// The app update, as the desktop's migration runner applies it to a synced library.
fn update_app(conn: &Connection) {
    for m in yapstack_schema::migrations() {
        if m.version <= OLD {
            continue;
        }
        match m.kind {
            MigrationKind::Plain => {
                schema::crsql_alter(conn, "segments", m.sql.trim().trim_end_matches(';')).unwrap()
            }
            _ => conn.execute_batch(m.sql).unwrap(),
        }
    }
}

struct Pair {
    a: CrsqlDb,
    b: CrsqlDb,
    relay: MockRelay,
    _dir: tempfile::TempDir,
}

impl Pair {
    /// Two devices with the same four lines. `b` runs the build up to `b_newest`.
    async fn new(b_newest: i64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let pair = Pair {
            a: device(dir.path(), "a.db", NEW),
            b: device(dir.path(), "b.db", b_newest),
            relay: MockRelay::new(),
            _dir: dir,
        };
        pair.a
            .conn()
            .execute_batch(
                "INSERT INTO sessions (id, title, source, status) VALUES ('s', '', 'Mixed', 'completed');
                 INSERT INTO segments (id, session_id, source, text, audio_offset_seconds,
                     chunk_duration_seconds)
                 VALUES ('1', 's', 'Mic', 'budget', 0, 1), ('2', 's', 'Mic', 'budget', 1, 1),
                     ('3', 's', 'Mic', 'budget', 2, 1), ('4', 's', 'Mic', 'budget', 3, 1);",
            )
            .unwrap();
        pair.meet().await;
        pair
    }

    /// Both devices sync until each has everything.
    async fn meet(&self) {
        for _ in 0..2 {
            for (id, db) in [(1, &self.a), (2, &self.b)] {
                let cipher = ChangesetCipher::new(
                    [7u8; 32],
                    1,
                    Uuid::nil(),
                    SYNC_SCHEMA_VERSION,
                    CRSQLITE_ENGINE_VERSION,
                );
                let r =
                    outbox::drain_once(db.conn(), &cipher, &self.relay, Uuid::from_u128(id), 1, 1)
                        .await
                        .unwrap();
                assert!(r.first_transport_error().is_none(), "{r:?}");
            }
        }
    }

    fn assert_both_show(&self, ids: &[&str], why: &str) {
        assert_eq!(visible(self.a.conn()), ids, "a: {why}");
        assert_eq!(visible(self.b.conn()), ids, "b: {why}");
    }
}

fn ids(conn: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = conn.prepare(sql).unwrap();
    let rows = stmt.query_map([], |r| r.get(0)).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

/// The visible lines, checked against the search index.
fn visible(conn: &Connection) -> Vec<String> {
    let shown = ids(
        conn,
        &format!("SELECT id FROM segments WHERE {VISIBLE_SEGMENT} ORDER BY id"),
    );
    let indexed =
        "SELECT segment_id FROM segments_fts WHERE segments_fts MATCH 'budget' ORDER BY 1";
    assert_eq!(ids(conn, indexed), shown, "the search index");
    shown
}

fn repair(db: &CrsqlDb, run: &str, only: &str) {
    db.conn()
        .execute(
            &format!(
                "UPDATE segments SET auto_hidden_by = 'duplicate:' || ?1 WHERE id IN ({only}) \
                 AND hidden = 0 AND keep_visible IS NOT 1 AND auto_hidden_by IS NULL"
            ),
            [run],
        )
        .unwrap();
}

fn undo(db: &CrsqlDb) {
    db.conn()
        .execute_batch("UPDATE segments SET auto_hidden_by = NULL WHERE auto_hidden_by IS NOT NULL")
        .unwrap();
}

fn user_hides(db: &CrsqlDb, id: &str) {
    db.conn()
        .execute("UPDATE segments SET hidden = 1 WHERE id = ?1", [id])
        .unwrap();
}

fn user_shows(db: &CrsqlDb, id: &str) {
    db.conn()
        .execute(
            "UPDATE segments SET hidden = 0, keep_visible = 1 WHERE id = ?1",
            [id],
        )
        .unwrap();
}

#[tokio::test]
async fn a_repair_and_its_undo_reach_the_other_device() {
    let p = Pair::new(NEW).await;
    repair(&p.a, "x", "'1', '2'");
    p.meet().await;
    p.assert_both_show(&["3", "4"], "repaired");
    undo(&p.b);
    p.meet().await;
    p.assert_both_show(&["1", "2", "3", "4"], "undone on the other device");
}

#[tokio::test]
async fn an_undo_never_shows_a_line_the_user_hid_elsewhere() {
    let p = Pair::new(NEW).await;
    // Neither device has seen the other's change.
    repair(&p.a, "x", "'1', '2', '3'");
    user_hides(&p.b, "1");
    p.meet().await;
    user_hides(&p.b, "2");
    p.meet().await;
    undo(&p.a);
    p.meet().await;
    p.assert_both_show(&["3", "4"], "hidden before and after the repair arrived");
}

#[tokio::test]
async fn a_line_the_user_showed_stays_through_later_repairs() {
    let p = Pair::new(NEW).await;
    repair(&p.a, "x", "'1', '2'");
    p.meet().await;
    user_shows(&p.b, "1");
    // `a` hasn't heard, and has changed its own mark more often than `b` changed anything.
    for run in ["y", "z"] {
        undo(&p.a);
        repair(&p.a, run, "'1', '2'");
    }
    p.meet().await;
    p.assert_both_show(&["1", "3", "4"], "the user's choice");
    repair(&p.a, "last", "'1', '2'");
    p.meet().await;
    p.assert_both_show(&["1", "3", "4"], "and later");
}

#[tokio::test]
async fn two_devices_can_repair_the_same_lines() {
    let p = Pair::new(NEW).await;
    repair(&p.a, "x", "'1', '2'");
    repair(&p.b, "y", "'1', '2', '3'");
    p.meet().await;
    p.assert_both_show(&["4"], "both repairs");
    undo(&p.a);
    p.meet().await;
    p.assert_both_show(&["1", "2", "3", "4"], "one undo of what is marked");
}

/// The build before v35 knows only `hidden`. It keeps showing the copies, its user's
/// hides count everywhere, and it catches up when it updates.
#[tokio::test]
async fn a_device_on_the_previous_version_keeps_syncing() {
    let p = Pair::new(OLD).await;
    let old_visible = "SELECT id FROM segments WHERE hidden = 0 ORDER BY id";
    repair(&p.a, "x", "'1', '2', '3'");
    user_hides(&p.b, "1");
    p.meet().await;
    assert_eq!(ids(p.b.conn(), old_visible), ["2", "3", "4"]);
    let waiting = quarantine::replay_status(p.b.conn()).unwrap();
    assert!(waiting.waiting > 0 && waiting.failed == 0, "{waiting:?}");
    user_hides(&p.b, "2");
    p.meet().await;
    assert_eq!(visible(p.a.conn()), ["4"]);

    undo(&p.a);
    p.meet().await;
    assert_eq!(visible(p.a.conn()), ["3", "4"], "the old device's hides");
    repair(&p.a, "y", "'3'");
    p.meet().await;

    update_app(p.b.conn());
    p.meet().await;
    p.assert_both_show(&["4"], "after the update");
    let waiting = quarantine::replay_status(p.b.conn()).unwrap();
    assert_eq!((waiting.waiting, waiting.failed), (0, 0));
}

/// The update itself gives the other devices nothing to download.
#[tokio::test]
async fn the_new_columns_add_no_changes() {
    let p = Pair::new(OLD).await;
    let version = |conn: &Connection| -> i64 {
        conn.query_row("SELECT crsql_db_version()", [], |r| r.get(0))
            .unwrap()
    };
    let before = version(p.b.conn());
    update_app(p.b.conn());
    assert_eq!(version(p.b.conn()), before);
    assert!(!schema::crr_triggers_are_stale(p.b.conn(), "segments").unwrap());
}
