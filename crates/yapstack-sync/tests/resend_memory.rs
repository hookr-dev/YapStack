// SPDX-License-Identifier: AGPL-3.0-only
//! Comparing a whole library with a relay reads it in pieces (CRYPTO_SPEC §16.9). In its own
//! binary because it counts everything the process allocates.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use rusqlite::Connection;
use uuid::Uuid;
use yapstack_common::sync::{CompletenessResponse, PullResponse, PushRequest, PushResponse};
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

/// It takes 108 MiB for any library, so more than this means it grows with the library.
const LIMIT: usize = 160 << 20;

#[tokio::test]
async fn a_library_is_staged_in_pieces() {
    assert!(peak_of_staging(25_000).await < LIMIT);
}

#[tokio::test]
#[ignore = "large: cargo test --release -p yapstack-sync --test resend_memory -- --ignored --nocapture"]
async fn a_library_of_90_000_segments_is_staged_in_pieces() {
    assert!(peak_of_staging(90_000).await < LIMIT);
}
