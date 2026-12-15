// SPDX-License-Identifier: AGPL-3.0-only
//! What a new device's first download writes to the search index, and how long it takes.

use std::time::Instant;

use rusqlite::Connection;
use uuid::Uuid;
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::transport::MockRelay;
use yapstack_sync::{outbox, schema, CrsqlDb, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};

/// A library set up for sync, with every migration up to `newest`.
fn device(dir: &std::path::Path, name: &str, newest: i64) -> CrsqlDb {
    let db = CrsqlDb::open(dir.join(name)).unwrap();
    yapstack_schema::apply_pragmas(db.conn()).unwrap();
    for m in yapstack_schema::migrations() {
        if m.version <= newest {
            db.conn().execute_batch(m.sql).unwrap();
        }
    }
    schema::apply_out_of_band_alters(db.conn()).unwrap();
    schema::crr_migrate(db.conn()).unwrap();
    db
}

/// `sessions` meetings of `lines` lines each, with a note, and `dictations` dictations.
fn fill(conn: &Connection, sessions: u32, lines: u32, dictations: u32) {
    conn.execute_batch(&format!(
        "BEGIN;
         CREATE TEMP TABLE n AS WITH RECURSIVE n(i) AS
             (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {}) SELECT i FROM n;
         INSERT INTO sessions (id, title, source)
             SELECT 's' || i, 'Meeting ' || i, 'Mic' FROM n WHERE i <= {sessions};
         INSERT INTO segments (id, session_id, source, text, audio_offset_seconds,
             chunk_duration_seconds)
             SELECT s.id || '-' || n.i, s.id, 'Mic',
                 'then we talked about the plan for the budget ' || n.i, n.i * 5, 5
             FROM sessions s, n WHERE n.i <= {lines};
         INSERT INTO notes (id, session_id, content)
             SELECT 'n' || id, id, '<p>Notes on the budget, ' || title || '</p>' FROM sessions;
         INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, output_action)
             SELECT 'd' || i, 'one', 'One', 'um the budget ' || i, 'The budget ' || i, 'paste'
             FROM n WHERE i <= {dictations};
         COMMIT;",
        sessions.max(lines).max(dictations)
    ))
    .unwrap();
}

async fn sync(db: &CrsqlDb, relay: &MockRelay, id: u128) {
    let cipher = ChangesetCipher::new(
        [7u8; 32],
        1,
        Uuid::nil(),
        SYNC_SCHEMA_VERSION,
        CRSQLITE_ENGINE_VERSION,
    );
    let r = outbox::drain_once(db.conn(), &cipher, relay, Uuid::from_u128(id), 1, 1)
        .await
        .unwrap();
    assert!(r.first_transport_error().is_none(), "{r:?}");
}

#[tokio::test]
#[ignore = "timing: cargo test --release -p yapstack-sync --test first_download -- --ignored --nocapture"]
async fn first_download_time() {
    for (sessions, lines, dictations) in [
        (0, 0, 1000),
        (0, 0, 2000),
        (0, 0, 4000),
        (1000, 0, 0),
        (2000, 0, 0),
        (4000, 0, 0),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let a = device(dir.path(), "a.db", i64::MAX);
        fill(a.conn(), sessions, lines, dictations);
        let relay = MockRelay::new();
        sync(&a, &relay, 1).await;
        for newest in [33, 34] {
            let b = device(dir.path(), &format!("{newest}.db"), newest);
            let started = Instant::now();
            sync(&b, &relay, 2).await;
            println!(
                "{sessions} sessions of {lines} lines, {dictations} dictations, v{newest}: {:.1} s",
                started.elapsed().as_secs_f64()
            );
            let found: u32 = b
                .conn()
                .query_row(
                    "SELECT count(*) FROM segments_fts WHERE segments_fts MATCH 'budget'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(found, sessions * lines);
        }
    }
}

/// v34 on a large library: what the upgrade costs at launch.
#[test]
#[ignore = "timing: cargo test --release -p yapstack-sync --test first_download -- --ignored --nocapture"]
fn upgrade_time() {
    let dir = tempfile::tempdir().unwrap();
    let db = CrsqlDb::open(dir.path().join("big.db")).unwrap();
    let conn = db.conn();
    for m in yapstack_schema::migrations() {
        if m.version < 34 {
            conn.execute_batch(m.sql).unwrap();
        }
    }
    fill(conn, 5000, 0, 50_000);
    conn.execute_batch("UPDATE notes SET content = content || printf('%.20000c', 'x');")
        .unwrap();
    let v34 = yapstack_schema::migrations()
        .into_iter()
        .find(|m| m.version == 34)
        .unwrap();
    let started = Instant::now();
    conn.execute_batch(&format!("BEGIN; {} COMMIT;", v34.sql))
        .unwrap();
    println!(
        "v34 on 5,000 notes of 20 KB, 5,000 titles and 50,000 dictations: {:.2} s",
        started.elapsed().as_secs_f64()
    );
}
