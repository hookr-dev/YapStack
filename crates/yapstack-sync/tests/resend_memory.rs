// SPDX-License-Identifier: AGPL-3.0-only
//! Comparing a whole library with a relay, and trying unreadable changes again, go in pieces
//! (CRYPTO_SPEC §16.9). In its own binary because it counts everything the process allocates.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use rusqlite::Connection;
use uuid::Uuid;
use yapstack_common::sync::{
    CompletenessResponse, PullResponse, PushChange, PushRequest, PushResponse,
};
use yapstack_crypto::rotation::Keyring;
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::transport::{MockRelay, SyncTransport};
use yapstack_sync::{
    outbox, relay_history, state, SyncError, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION,
};

mod support;

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        PEAK.fetch_max(
            NOW.fetch_add(l.size(), Ordering::Relaxed) + l.size(),
            Ordering::Relaxed,
        );
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        NOW.fetch_sub(l.size(), Ordering::Relaxed);
        System.dealloc(p, l);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// A relay that has nothing and takes nothing.
struct Empty(MockRelay);

#[async_trait]
impl SyncTransport for Empty {
    fn set_key_epoch(&self, epoch: u32) {
        self.0.set_key_epoch(epoch);
    }
    async fn push(&self, _: PushRequest) -> Result<PushResponse, SyncError> {
        Err(SyncError::Transport("test: takes nothing".into()))
    }
    async fn pull(&self, since: i64, limit: i64) -> Result<PullResponse, SyncError> {
        self.0.pull(since, limit).await
    }
    async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
        self.0.completeness().await
    }
}

fn fill(conn: &Connection, segments: u32) {
    conn.execute_batch(&format!(
        "BEGIN;
         INSERT INTO sessions (id, title, source)
             WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < {sessions})
             SELECT 's' || i, 'Meeting ' || i, 'Mic' FROM n;
         INSERT INTO segments (id, session_id, source, text, audio_offset_seconds,
             chunk_duration_seconds)
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {segments})
             SELECT 'segment-' || i, 's' || (i / 300), 'Mic',
                 'then we talked about the plan for the budget of next year ' || i, i * 5, 5 FROM n;
         COMMIT;",
        sessions = segments / 300,
    ))
    .unwrap();
}

/// Stage a whole library of `segments`, and return the most memory it took above the start.
async fn peak_of_staging(segments: u32) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let db = support::open_library(&path);
    support::migrate(db.conn(), 1..=i64::MAX);
    fill(db.conn(), segments);
    // Turned on after the rows were written, so a whole table has one version.
    support::turn_sync_on(db.conn());
    let conn = db.conn();
    state::ensure_meta_table(conn).unwrap();
    let through = yapstack_sync::change::max_local_db_version(conn).unwrap();
    state::set_push_watermark(conn, through).unwrap();
    relay_history::send_whole_library(conn).unwrap();

    let cipher = ChangesetCipher::new(
        [7; 32],
        1,
        Uuid::nil(),
        SYNC_SCHEMA_VERSION,
        CRSQLITE_ENGINE_VERSION,
    );
    let relay = Empty(MockRelay::new());
    let before = NOW.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let started = std::time::Instant::now();
    let report = outbox::drain_once(conn, &cipher, &relay, Uuid::from_u128(1), 1, 1)
        .await
        .unwrap();
    let peak = PEAK.load(Ordering::Relaxed) - before;
    assert!(report.pull_error.is_none(), "{report:?}");

    let mut staged = 0;
    let mut entries = conn
        .prepare("SELECT client_seq, ciphertext FROM _yapstack_outbox ORDER BY client_seq")
        .unwrap();
    let entries = entries
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))
        .unwrap();
    for entry in entries {
        let (seq, blob) = entry.unwrap();
        let rows = cipher.decrypt(Uuid::from_u128(1), seq, &blob).unwrap();
        staged += yapstack_sync::change::Changeset::decode(&rows)
            .unwrap()
            .rows
            .len() as i64;
    }
    let all: i64 = conn
        .query_row("SELECT count(*) FROM crsql_changes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(staged, all);
    println!(
        "{segments} segments, {all} changes: {} MiB at most, {:.1} s",
        peak >> 20,
        started.elapsed().as_secs_f64()
    );
    peak
}

/// One test at a time: the count is for the whole process.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// It takes 108 MiB for any library, so more than this means it grows with the library.
const LIMIT: usize = 160 << 20;

#[tokio::test]
async fn a_library_is_staged_in_pieces() {
    let _turn = TURN.lock().await;
    assert!(peak_of_staging(25_000).await < LIMIT);
}

#[tokio::test]
#[ignore = "large: cargo test --release -p yapstack-sync --test resend_memory -- --ignored --nocapture"]
async fn a_library_of_90_000_segments_is_staged_in_pieces() {
    let _turn = TURN.lock().await;
    assert!(peak_of_staging(90_000).await < LIMIT);
}

/// 64 changes of 1 MiB were set aside, and the device gets their key.
#[tokio::test]
async fn unreadable_changes_are_tried_again_one_at_a_time() {
    let _turn = TURN.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let writer = support::synced_library(&dir.path().join("writer.db"), i64::MAX);
    writer
        .conn()
        .execute(
            "INSERT INTO sessions (id, title, source) VALUES ('s', ?1, 'Mic')",
            ["x".repeat(1 << 20)],
        )
        .unwrap();
    let change = yapstack_sync::change::read_local_changes_since(writer.conn(), 0)
        .unwrap()
        .encode();
    let cipher = |key, epoch| {
        let (schema, engine) = (SYNC_SCHEMA_VERSION, CRSQLITE_ENGINE_VERSION);
        ChangesetCipher::new([key; 32], epoch, Uuid::nil(), schema, engine)
    };
    let author = Uuid::from_u128(1);
    let relay = MockRelay::new();
    for client_seq in 1..=64 {
        let sealed = cipher(8, 1).encrypt(author, client_seq, &change).unwrap();
        let change = PushChange {
            client_id: author,
            client_seq,
            ciphertext: B64.encode(sealed),
            schema_version: 1,
            engine_version: 1,
        };
        let changes = vec![change];
        relay.push(PushRequest { changes }).await.unwrap();
    }

    let db = support::synced_library(&dir.path().join("library.db"), i64::MAX);
    let me = Uuid::from_u128(2);
    let report = outbox::drain_once(db.conn(), &cipher(7, 0), &relay, me, 1, 1).await;
    assert_eq!(report.unwrap().crypto_quarantined, 64);
    let mut earlier = Keyring::new();
    earlier.add(0, &[7; 32]);
    let followed = cipher(8, 1).with_older_keys(earlier);
    let before = NOW.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let report = outbox::drain_once(db.conn(), &followed, &relay, me, 1, 1).await;
    let peak = PEAK.load(Ordering::Relaxed) - before;
    assert_eq!(report.unwrap().applied, 64);
    println!("{} MiB at most", peak >> 20);
    assert!(peak < 32 << 20, "{} MiB", peak >> 20);
}
