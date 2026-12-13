// SPDX-License-Identifier: AGPL-3.0-only
//! A change too big for the usual batch, or for any push, never holds up the others.

use uuid::Uuid;
use yapstack_common::sync::MAX_PUSH_BYTES;
use yapstack_sync::change::{max_local_db_version, read_local_changes_since, Changeset};
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::transport::MockRelay;
use yapstack_sync::{held, outbox, state};
use yapstack_sync::{CrsqlDb, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};

const MB: usize = 1_000_000;

struct Device {
    db: CrsqlDb,
    id: Uuid,
    _dir: tempfile::TempDir,
}

impl Device {
    /// `notes` is a table every build syncs, so its rows need no raised capability.
    fn new(n: u128) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = CrsqlDb::open(dir.path().join("library.db")).unwrap();
        db.conn()
            .execute_batch(
                "CREATE TABLE notes(id TEXT NOT NULL PRIMARY KEY, title TEXT NOT NULL DEFAULT '', \
                                    body TEXT NOT NULL DEFAULT '');\
                 SELECT crsql_as_crr('notes');",
            )
            .unwrap();
        Self {
            db,
            id: Uuid::from_u128(n),
            _dir: dir,
        }
    }

    fn write(&self, id: &str, len: usize) {
        self.db
            .conn()
            .execute(
                "INSERT INTO notes(id, title, body) VALUES (?1, 'Title', ?2) \
                 ON CONFLICT(id) DO UPDATE SET body=excluded.body",
                rusqlite::params![id, "x".repeat(len)],
            )
            .unwrap();
    }

    /// Each note as `(id, title, body length)`.
    fn notes(&self) -> Vec<(String, String, usize)> {
        self.db
            .conn()
            .prepare("SELECT id, title, length(body) FROM notes ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn held(&self) -> Vec<(String, String)> {
        held::held_rows(self.db.conn()).unwrap()
    }

    async fn sync(&self, relay: &MockRelay) {
        let r = outbox::drain_once(
            self.db.conn(),
            &cipher(),
            relay,
            self.id,
            SYNC_SCHEMA_VERSION as i32,
            CRSQLITE_ENGINE_VERSION as i32,
        )
        .await
        .unwrap();
        assert!(r.push_error.is_none(), "push: {:?}", r.push_error);
        assert!(r.pull_error.is_none(), "pull: {:?}", r.pull_error);
    }

    /// Queue everything in one entry, as a build without the limit did.
    fn queue_as_an_older_build(&self) {
        let conn = self.db.conn();
        state::ensure_meta_table(conn).unwrap();
        outbox::ensure_outbox_table(conn).unwrap();
        let rows = read_local_changes_since(conn, 0).unwrap().rows;
        let through = rows.last().unwrap().db_version;
        for r in rows {
            let seq = state::next_client_seq(conn).unwrap();
            let blob = cipher()
                .encrypt(self.id, seq, &Changeset { rows: vec![r] }.encode())
                .unwrap();
            conn.execute(
                "INSERT INTO _yapstack_outbox(client_seq, ciphertext, schema_version, \
                 engine_version) VALUES (?1, ?2, 1, 1)",
                rusqlite::params![seq, blob],
            )
            .unwrap();
        }
        state::set_push_watermark(conn, through).unwrap();
    }
}

fn cipher() -> ChangesetCipher {
    ChangesetCipher::new(
        [7; 32],
        0,
        Uuid::from_u128(99),
        SYNC_SCHEMA_VERSION,
        CRSQLITE_ENGINE_VERSION,
    )
}

fn note(id: &str, len: usize) -> (String, String, usize) {
    (id.into(), "Title".into(), len)
}

#[tokio::test]
async fn a_value_bigger_than_a_batch_goes_out_alone() {
    let relay = MockRelay::new();
    let (a, b) = (Device::new(1), Device::new(2));
    a.write("1", 100);
    a.write("2", 5 * MB);
    a.write("3", 100);
    a.sync(&relay).await;
    b.sync(&relay).await;
    assert_eq!(b.notes(), a.notes());
    assert!(a.held().is_empty());
}

#[tokio::test]
async fn a_value_too_big_to_push_waits_until_it_is_shortened() {
    let relay = MockRelay::new();
    let (a, b) = (Device::new(1), Device::new(2));
    a.write("big", 100);
    a.sync(&relay).await;
    a.write("big", 6 * MB);
    a.write("new", 6 * MB);
    a.write("other", 100);
    a.sync(&relay).await;
    a.write("later", 100);
    a.sync(&relay).await;
    b.sync(&relay).await;
    assert_eq!(
        b.notes(),
        [note("big", 100), note("later", 100), note("other", 100)],
        "everything else flows, and the last version that fitted stays"
    );
    let waiting: Vec<_> = ["big", "new"].map(|id| ("notes".into(), id.into())).into();
    assert_eq!(a.held(), waiting);

    // The app edits on its own connection.
    let app = CrsqlDb::open(a._dir.path().join("library.db")).unwrap();
    app.conn()
        .execute("UPDATE notes SET body='short' WHERE id='big'", [])
        .unwrap();
    a.sync(&relay).await;
    assert_eq!(a.held(), [("notes".into(), "new".into())]);
    app.conn()
        .execute("UPDATE notes SET body='short' WHERE id='new'", [])
        .unwrap();
    a.sync(&relay).await;
    b.sync(&relay).await;
    assert!(a.held().is_empty());
    assert_eq!(
        b.notes(),
        a.notes(),
        "the whole new note arrives, title too"
    );
}

#[tokio::test]
async fn deleting_an_item_too_big_to_push_clears_it() {
    let relay = MockRelay::new();
    let (a, b) = (Device::new(1), Device::new(2));
    a.write("big", 100);
    a.sync(&relay).await;
    b.sync(&relay).await;
    a.write("big", 6 * MB);
    a.sync(&relay).await;
    assert_eq!(
        state::push_watermark(a.db.conn()).unwrap(),
        max_local_db_version(a.db.conn()).unwrap(),
        "it isn't read again every cycle"
    );
    a.db.conn().execute("DELETE FROM notes", []).unwrap();
    a.sync(&relay).await;
    b.sync(&relay).await;
    assert!(a.held().is_empty());
    assert!(b.notes().is_empty());
}

#[tokio::test]
async fn an_outbox_stuck_behind_a_large_entry_recovers() {
    let relay = MockRelay::new();
    let (a, b) = (Device::new(1), Device::new(2));
    a.write("1", 2 * MB);
    a.write("2", 6 * MB);
    a.write("3", 100);
    a.queue_as_an_older_build();
    a.sync(&relay).await;
    b.sync(&relay).await;
    assert_eq!(a.held(), [("notes".into(), "2".into())]);
    assert!(b.notes().contains(&note("1", 2 * MB)));
    assert!(b.notes().contains(&note("3", 100)));

    a.write("2", 100);
    a.sync(&relay).await;
    b.sync(&relay).await;
    assert_eq!(b.notes(), a.notes());
    assert_eq!(outbox::pending(a.db.conn()).unwrap().entries, 0);
}

#[tokio::test]
async fn the_biggest_value_allowed_is_accepted() {
    let relay = MockRelay::new();
    let (a, b) = (Device::new(1), Device::new(2));
    // Sizes around the limit: each is either sent or held, never refused.
    for len in [8192, 4096 + 200, 4096, 100, 0].map(|below| MAX_PUSH_BYTES - below) {
        a.write("edge", len);
        a.sync(&relay).await;
        b.sync(&relay).await;
        assert_eq!(a.held().is_empty(), b.notes() == a.notes(), "{len}");
    }
    assert!(!a.held().is_empty());
}

#[tokio::test]
async fn a_relay_restored_while_something_is_held_loses_nothing() {
    let relay = MockRelay::new();
    let (a, b) = (Device::new(1), Device::new(2));
    a.write("1", 100);
    a.sync(&relay).await;
    a.write("big", 6 * MB);
    a.write("2", 100);
    a.sync(&relay).await;
    a.sync(&relay).await;
    let backup = relay.stored_pairs().len() as i64;
    // Only the hour's latest checkpoint is kept, so let one pass.
    a.db.conn()
        .execute("UPDATE _yapstack_relay_checkpoints SET hour = hour - 1", [])
        .unwrap();
    a.write("big", 100);
    a.sync(&relay).await;
    a.sync(&relay).await;

    relay.restore_to(backup);
    let a = Device {
        db: CrsqlDb::open(a._dir.path().join("library.db")).unwrap(),
        ..a
    };
    a.sync(&relay).await;
    a.sync(&relay).await;
    b.sync(&relay).await;
    assert_eq!(b.notes(), a.notes());

    // And again while it is too big: the recovery can't push it either.
    a.write("big", 6 * MB);
    a.write("3", 100);
    a.sync(&relay).await;
    relay.restore_to(1);
    let a = Device {
        db: CrsqlDb::open(a._dir.path().join("library.db")).unwrap(),
        ..a
    };
    a.sync(&relay).await;
    a.sync(&relay).await;
    let c = Device::new(3);
    c.sync(&relay).await;
    assert!(
        !c.notes().iter().any(|(id, ..)| id == "big"),
        "no half of it goes out"
    );
    a.write("big", 200);
    a.sync(&relay).await;
    c.sync(&relay).await;
    assert_eq!(c.notes(), a.notes());
}
