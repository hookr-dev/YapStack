// SPDX-License-Identifier: AGPL-3.0-only
//! A relay restored from a backup: no device may lose a change, miss one stored at a reused
//! number, or call itself up to date while either is true.

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::Mutex;
use uuid::Uuid;
use yapstack_common::sync::{
    CompletenessResponse, PullResponse, PushRequest, PushResponse, SyncCapabilityLevels,
};
use yapstack_sync::change::Changeset;
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::device::open_on_device;
use yapstack_sync::outbox::{self, DrainReport};
use yapstack_sync::state;
use yapstack_sync::transport::{MockRelay, SyncTransport};
use yapstack_sync::{CrsqlDb, SyncError, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};

/// A [`MockRelay`] whose pulls can fail, and that records how far back they went.
struct Relay {
    inner: MockRelay,
    /// Pulls left before they fail; `usize::MAX` never fails.
    pulls_left: AtomicUsize,
    lowest_since: AtomicI64,
    down: AtomicBool,
    /// Pushes arrive, but the answer doesn't.
    lose_answers: AtomicBool,
    /// Changes pulled.
    downloaded: AtomicUsize,
    /// Runs once, when the next pull arrives.
    before_pull: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Relay {
    fn new() -> Self {
        Self {
            inner: MockRelay::new(),
            pulls_left: AtomicUsize::new(usize::MAX),
            lowest_since: AtomicI64::new(i64::MAX),
            down: AtomicBool::new(false),
            lose_answers: AtomicBool::new(false),
            downloaded: AtomicUsize::new(0),
            before_pull: Mutex::new(None),
        }
    }
    /// Restore the relay, which is out of reach for `seen_by` meanwhile.
    async fn restore_to(&self, tip: i64, seen_by: &[&Device]) {
        self.down.store(true, Ordering::SeqCst);
        for d in seen_by {
            assert!(d.sync(self).await.pull_error.unwrap().is_network());
        }
        self.inner.restore_to(tip);
        self.down.store(false, Ordering::SeqCst);
    }
    fn tip(&self) -> usize {
        self.inner.stored_pairs().len()
    }
    /// How many stored changes write the note `id`.
    async fn times_sent(&self, id: &str) -> usize {
        let stored = self.inner.pull(0, i64::MAX).await.unwrap().changes;
        let rows = stored.iter().flat_map(|c| {
            let blob = B64.decode(&c.ciphertext).unwrap();
            let rows = cipher().decrypt(c.client_id, c.client_seq, &blob).unwrap();
            Changeset::decode(&rows).unwrap().rows
        });
        rows.filter(|r| r.pk.ends_with(id.as_bytes())).count()
    }
}

#[async_trait]
impl SyncTransport for Relay {
    async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
        let answer = self.inner.push(req).await;
        if self.lose_answers.load(Ordering::SeqCst) {
            return Err(SyncError::Network("test: answer lost".into()));
        }
        answer
    }
    async fn push_batch(&self, req: PushRequest, level: i32) -> Result<PushResponse, SyncError> {
        self.inner.push_batch(req, level).await
    }
    async fn pull(&self, since: i64, limit: i64) -> Result<PullResponse, SyncError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(SyncError::Network("test: relay down".into()));
        }
        match self.pulls_left.load(Ordering::SeqCst) {
            0 => return Err(SyncError::Transport("test: pull failed".into())),
            usize::MAX => {}
            n => self.pulls_left.store(n - 1, Ordering::SeqCst),
        }
        self.lowest_since.fetch_min(since, Ordering::SeqCst);
        if let Some(run) = self.before_pull.lock().unwrap().take() {
            run();
        }
        let page = self.inner.pull(since, limit).await?;
        self.downloaded
            .fetch_add(page.changes.len(), Ordering::SeqCst);
        Ok(page)
    }
    async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
        self.inner.completeness().await
    }
    async fn raise_sync_capability(&self, level: i32) -> Result<SyncCapabilityLevels, SyncError> {
        self.inner.raise_sync_capability(level).await
    }
}

struct Device {
    dir: tempfile::TempDir,
    db: CrsqlDb,
    id: Uuid,
}

impl Device {
    /// `notes` is a table every build syncs, so its rows need no raised capability.
    fn new(n: u128) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = CrsqlDb::open(dir.path().join("library.db")).unwrap();
        db.conn()
            .execute_batch(
                "CREATE TABLE notes(id TEXT NOT NULL PRIMARY KEY, body TEXT NOT NULL DEFAULT '');",
            )
            .unwrap();
        db.conn()
            .query_row("SELECT crsql_as_crr('notes')", [], |_| Ok(()))
            .unwrap();
        Self {
            dir,
            db,
            id: Uuid::from_u128(n),
        }
    }

    fn write(&self, id: &str, body: &str) {
        self.db
            .conn()
            .execute(
                "INSERT INTO notes(id, body) VALUES (?1, ?2) \
                 ON CONFLICT(id) DO UPDATE SET body=excluded.body",
                [id, body],
            )
            .unwrap();
    }

    fn delete(&self, id: &str) {
        self.db
            .conn()
            .execute("DELETE FROM notes WHERE id=?1", [id])
            .unwrap();
    }

    /// Leave the library as a build without this record would.
    fn forget_relay_history(&self) {
        self.db
            .conn()
            .execute_batch(
                "DROP TABLE _yapstack_relay_checkpoints; DROP TABLE _yapstack_unreturned_acks; \
                 DROP TABLE _yapstack_relay_seen; \
                 DELETE FROM _yapstack_sync_meta WHERE key='pull_anchor';",
            )
            .unwrap();
    }

    /// Leave the library as alpha.15 would, with its places but without their hashes.
    fn forget_hashes(&self) {
        self.db
            .conn()
            .execute_batch(
                "ALTER TABLE _yapstack_relay_checkpoints DROP COLUMN hash; \
                 DELETE FROM _yapstack_sync_meta WHERE key='pull_anchor_hash';",
            )
            .unwrap();
    }

    /// The next checkpoint doesn't replace the last one.
    fn an_hour_passes(&self) {
        self.db
            .conn()
            .execute("UPDATE _yapstack_relay_checkpoints SET hour = hour - 1", [])
            .unwrap();
    }

    fn notes(&self) -> Vec<(String, String)> {
        self.db
            .conn()
            .prepare("SELECT id, body FROM notes ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The library as it opens on the device called `name`.
    fn on_device(mut self, name: Option<&str>) -> Self {
        let path = self.dir.path().join("library.db");
        self.db = CrsqlDb::open_in_memory().unwrap();
        self.db = open_on_device(&path, name).unwrap();
        self
    }

    /// A copy of the library's file, as a backup restored elsewhere, not opened as a device yet.
    fn copy(&self, n: u128) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        self.db
            .conn()
            .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
            .unwrap();
        let id = Uuid::from_u128(n);
        let db = CrsqlDb::open(path).unwrap();
        Self { dir, db, id }
    }

    fn site(&self) -> Vec<u8> {
        self.db.site_id().unwrap()
    }

    fn restart(&mut self) {
        self.db = CrsqlDb::open(self.dir.path().join("library.db")).unwrap();
    }

    async fn sync(&self, relay: &Relay) -> DrainReport {
        self.sync_with(&cipher(), relay).await
    }

    async fn sync_with(&self, cipher: &ChangesetCipher, relay: &Relay) -> DrainReport {
        outbox::drain_once(
            self.db.conn(),
            cipher,
            relay,
            self.id,
            SYNC_SCHEMA_VERSION as i32,
            CRSQLITE_ENGINE_VERSION as i32,
        )
        .await
        .unwrap()
    }

    /// Push `id` as its own change, so it takes one number on the relay.
    async fn publish(&self, relay: &Relay, id: &str) {
        self.write(id, id);
        let report = self.sync(relay).await;
        assert!(report.first_transport_error().is_none(), "{report:?}");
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

/// Sync every device until nothing moves, then check that they and a new device agree.
async fn settle(relay: &Relay, devices: &[&Device]) -> Vec<(String, String)> {
    for _ in 0..4 {
        for d in devices {
            let report = d.sync(relay).await;
            assert!(report.first_transport_error().is_none(), "{report:?}");
        }
    }
    let tip = relay.tip();
    for d in devices {
        let report = d.sync(relay).await;
        assert_eq!(outbox::pending(d.db.conn()).unwrap().entries, 0);
        assert_eq!(report.pull_watermark, tip as i64);
    }
    assert_eq!(relay.tip(), tip, "a settled workspace sends nothing more");
    let fresh = Device::new(1_000);
    fresh.sync(relay).await;
    let notes = fresh.notes();
    for d in devices {
        assert_eq!(d.notes(), notes, "device {} differs from a new one", d.id);
    }
    notes
}

fn ids(notes: &[(String, String)]) -> Vec<&str> {
    notes.iter().map(|(id, _)| id.as_str()).collect()
}

#[tokio::test]
async fn changes_lost_by_the_relay_are_sent_again_and_reused_numbers_are_not_skipped() {
    let relay = Relay::new();
    let (a, b, c) = (Device::new(1), Device::new(2), Device::new(3));
    for n in 0..10 {
        a.publish(&relay, &format!("a{n}")).await;
    }
    b.sync(&relay).await;
    c.sync(&relay).await;

    relay.restore_to(6, &[&a, &b, &c]).await;
    b.publish(&relay, "b-new").await;

    let notes = settle(&relay, &[&a, &b, &c]).await;
    assert_eq!(notes.len(), 11, "{:?}", ids(&notes));
}

/// After a restore the account can have another key with the same number (CRYPTO_SPEC §16.9).
#[tokio::test]
async fn no_recovery_begins_or_ends_before_the_key_was_compared() {
    let mut earlier = cipher();
    earlier.set_checked_earlier();
    let waits = |report: DrainReport| {
        assert!(report.recovery_waits_for_key(), "{report:?}");
    };
    let relay = Relay::new();
    let (a, b) = (Device::new(1), Device::new(2));
    for n in 0..6 {
        a.publish(&relay, &format!("a{n}")).await;
    }
    b.sync(&relay).await;

    // `a` sees it from the history, and `b` from its own new change that doesn't come back.
    relay.restore_to(3, &[&a]).await;
    b.write("b-new", "b-new");
    let tip = relay.tip();
    for _ in 0..2 {
        waits(a.sync_with(&earlier, &relay).await);
        waits(b.sync_with(&earlier, &relay).await);
    }
    assert_eq!(relay.tip(), tip + 1, "only the new note");

    // It began under a key just compared, and was cut short.
    for allowed in 1..4 {
        relay.pulls_left.store(allowed, Ordering::SeqCst);
        assert!(a.sync(&relay).await.pull_error.is_some());
    }
    relay.pulls_left.store(usize::MAX, Ordering::SeqCst);
    waits(a.sync_with(&earlier, &relay).await);
    assert_eq!(outbox::pending(a.db.conn()).unwrap().entries, 0);

    assert_eq!(settle(&relay, &[&a, &b]).await.len(), 7);
}

#[tokio::test]
async fn a_restored_relay_that_has_grown_past_the_cursor_is_noticed() {
    let relay = Relay::new();
    let (a, b, away) = (Device::new(1), Device::new(2), Device::new(3));
    for n in 0..6 {
        a.publish(&relay, &format!("a{n}")).await;
    }
    away.sync(&relay).await;
    for n in 6..10 {
        a.publish(&relay, &format!("a{n}")).await;
    }
    b.sync(&relay).await;

    relay.inner.restore_to(6);
    // `away` never saw the lost changes, so it writes straight past the others' cursor.
    for n in 0..8 {
        away.publish(&relay, &format!("w{n}")).await;
    }
    assert!(relay.tip() > 10);

    let notes = settle(&relay, &[&a, &b, &away]).await;
    assert_eq!(notes.len(), 18, "{:?}", ids(&notes));
}

#[tokio::test]
async fn a_lost_device_s_changes_come_back_from_the_devices_that_pulled_them() {
    let relay = Relay::new();
    let (gone, b, c) = (Device::new(1), Device::new(2), Device::new(3));
    for id in ["kept", "edited", "deleted"] {
        gone.publish(&relay, id).await;
    }
    b.sync(&relay).await;
    gone.write("edited", "second version");
    gone.sync(&relay).await;
    gone.delete("deleted");
    gone.sync(&relay).await;
    gone.publish(&relay, "last").await;
    b.sync(&relay).await;

    relay.restore_to(3, &[&b, &c]).await;
    drop(gone);
    c.publish(&relay, "c-new").await;

    let notes = settle(&relay, &[&b, &c]).await;
    assert_eq!(ids(&notes), ["c-new", "edited", "kept", "last"]);
    assert_eq!(notes[1].1, "second version");
}

/// The relay takes one new change, then gets the lost last change back. Were that re-sent
/// under its old identity, it would land on its old number and hide the difference from `c`.
#[tokio::test]
async fn a_change_that_is_sent_back_never_hides_a_new_one() {
    let relay = Relay::new();
    let (a, b, c) = (Device::new(1), Device::new(2), Device::new(3));
    a.publish(&relay, "first").await;
    b.publish(&relay, "lost").await;
    a.publish(&relay, "last").await;
    c.sync(&relay).await;

    relay.restore_to(1, &[&a, &b, &c]).await;
    let newcomer = Device::new(4);
    newcomer.write("new", "new");
    newcomer.sync(&relay).await;
    a.sync(&relay).await;
    a.sync(&relay).await;

    let notes = settle(&relay, &[&c, &a, &newcomer]).await;
    assert_eq!(ids(&notes), ["first", "last", "lost", "new"]);
}

#[tokio::test]
async fn a_lost_change_this_device_never_pulled_back_is_noticed() {
    for grown_by in [0, 4] {
        let relay = Relay::new();
        let (a, b, away) = (Device::new(1), Device::new(2), Device::new(3));
        for n in 0..3 {
            b.publish(&relay, &format!("b{n}")).await;
        }
        a.sync(&relay).await;
        away.sync(&relay).await;
        b.publish(&relay, "b3").await;
        // Stored by the relay, but the pull that would have returned it fails.
        relay.pulls_left.store(0, Ordering::SeqCst);
        a.write("mine", "mine");
        let report = a.sync(&relay).await;
        assert_eq!(report.pushed, 1);
        assert_eq!(report.pull_watermark, 3);
        relay.pulls_left.store(usize::MAX, Ordering::SeqCst);

        relay.restore_to(3, &[&a, &b, &away]).await;
        for n in 0..grown_by {
            away.publish(&relay, &format!("w{n}")).await;
        }

        let notes = settle(&relay, &[&a, &b, &away]).await;
        assert_eq!(notes.len(), 5 + grown_by, "{:?}", ids(&notes));
    }
}

#[tokio::test]
async fn recovery_goes_back_only_as_far_as_the_last_shared_checkpoint() {
    let relay = Relay::new();
    let (a, b, c) = (Device::new(1), Device::new(2), Device::new(3));
    for n in 0..20 {
        a.publish(&relay, &format!("old{n:02}")).await;
    }
    for d in [&a, &b, &c] {
        d.sync(&relay).await;
        // One checkpoint, an hour old, even when the clock passed the hour since the test began.
        let conn = d.db.conn();
        conn.execute(
            "DELETE FROM _yapstack_relay_checkpoints WHERE changeset_seq < 20",
            [],
        )
        .unwrap();
        let moved = conn
            .execute("UPDATE _yapstack_relay_checkpoints SET hour = hour - 1", [])
            .unwrap();
        assert_eq!(moved, 1);
    }
    for n in 0..5 {
        a.publish(&relay, &format!("new{n}")).await;
    }
    b.sync(&relay).await;

    relay.restore_to(22, &[&a, &b, &c]).await;
    relay.lowest_since.store(i64::MAX, Ordering::SeqCst);
    // Once to stage what the relay lost, once to send it.
    for d in [&a, &a, &b, &b, &c] {
        d.sync(&relay).await;
    }
    assert!(
        relay.lowest_since.load(Ordering::SeqCst) >= 19,
        "the shared history isn't pulled again"
    );
    // The three lost changes come back as one; `b` finds them already there.
    assert_eq!(relay.tip(), 23);
    assert_eq!(settle(&relay, &[&a, &b, &c]).await.len(), 25);
}

#[tokio::test]
async fn a_recovery_cut_short_carries_on_after_a_restart() {
    let relay = Relay::new();
    let (mut a, b) = (Device::new(1), Device::new(2));
    for n in 0..8 {
        a.publish(&relay, &format!("a{n}")).await;
    }
    relay.restore_to(4, &[&a, &b]).await;
    b.publish(&relay, "b-new").await;

    // Enough pulls to notice and go back, not enough to finish.
    for allowed in 1..4 {
        relay.pulls_left.store(allowed, Ordering::SeqCst);
        let report = a.sync(&relay).await;
        assert!(report.pull_error.is_some(), "pulls allowed: {allowed}");
        a.restart();
    }
    relay.pulls_left.store(usize::MAX, Ordering::SeqCst);

    let notes = settle(&relay, &[&a, &b]).await;
    assert_eq!(notes.len(), 9, "{:?}", ids(&notes));
}

/// `b` runs an older build without the `mood` column, so it holds `gone`'s moods aside.
#[tokio::test]
async fn changes_waiting_for_an_app_update_are_sent_back_too() {
    let relay = Relay::new();
    let (gone, b, c) = (Device::new(1), Device::new(2), Device::new(3));
    for d in [&gone, &c] {
        d.db.conn()
            .execute_batch(
                "SELECT crsql_begin_alter('notes'); \
                 ALTER TABLE notes ADD COLUMN mood TEXT; \
                 SELECT crsql_commit_alter('notes');",
            )
            .unwrap();
    }
    b.publish(&relay, "first").await;
    gone.db
        .conn()
        .execute("INSERT INTO notes(id, mood) VALUES ('n', 'glad')", [])
        .unwrap();
    gone.sync(&relay).await;
    assert_eq!(b.sync(&relay).await.replay_waiting, 1);

    relay.restore_to(1, &[&b]).await;
    drop(gone);
    b.sync(&relay).await;
    b.sync(&relay).await;
    c.sync(&relay).await;
    let mood: String =
        c.db.conn()
            .query_row("SELECT mood FROM notes WHERE id='n'", [], |r| r.get(0))
            .unwrap();
    assert_eq!(mood, "glad");
}

/// Builds without this record synced on across a restore. `old` either saved something
/// meanwhile, which hides the loss of its earlier changes, or only ever pulled.
#[tokio::test]
async fn a_library_from_an_older_build_is_repaired_once_after_the_update() {
    for writes in [true, false] {
        let relay = Relay::new();
        let (mut old, gone, away) = (Device::new(1), Device::new(2), Device::new(3));
        for n in 0..8 {
            gone.publish(&relay, &format!("g{n}")).await;
            if n == 3 {
                away.sync(&relay).await;
            }
            if writes && n == 5 {
                old.publish(&relay, "before").await;
            }
        }
        old.sync(&relay).await;
        let cursor = relay.tip();
        relay.inner.restore_to(4);
        if writes {
            // Only the push matters: the old build's pull was past the tip and brought nothing.
            relay.pulls_left.store(0, Ordering::SeqCst);
            old.write("after", "after");
            assert_eq!(old.sync(&relay).await.pushed, 1);
            relay.pulls_left.store(usize::MAX, Ordering::SeqCst);
        }
        while relay.tip() <= cursor {
            away.publish(&relay, &format!("w{}", relay.tip())).await;
        }
        drop(gone);
        old.forget_relay_history();
        old.restart();
        let written = 8 + if writes { 2 } else { 0 } + (relay.tip() - if writes { 5 } else { 4 });
        assert_eq!(settle(&relay, &[&old, &away]).await.len(), written);

        relay.lowest_since.store(i64::MAX, Ordering::SeqCst);
        old.restart();
        old.sync(&relay).await;
        assert_eq!(
            relay.lowest_since.load(Ordering::SeqCst),
            relay.tip() as i64 - 1,
            "the whole history is pulled once, not at every start"
        );
    }
}

#[tokio::test]
async fn a_restored_relay_is_asked_about_every_recording_again() {
    let relay = Relay::new();
    let a = Device::new(1);
    a.publish(&relay, "1").await;
    a.publish(&relay, "2").await;
    yapstack_sync::audio::ensure_queue_table(a.db.conn()).unwrap();
    yapstack_sync::audio::enqueue(a.db.conn(), "part", "/recording.wav", "session", 0).unwrap();
    let queue = "_yapstack_audio_upload_queue";
    a.db.conn()
        .execute(&format!("UPDATE {queue} SET state='done', sha256='00'"), [])
        .unwrap();
    let state = || -> String {
        a.db.conn()
            .query_row(&format!("SELECT state FROM {queue}"), [], |r| r.get(0))
            .unwrap()
    };
    a.sync(&relay).await;
    assert_eq!(state(), "done");
    relay.restore_to(1, &[&a]).await;
    a.sync(&relay).await;
    assert_eq!(state(), "recheck");
}

#[tokio::test]
async fn an_update_sends_nothing_when_the_relay_lost_nothing() {
    let relay = Relay::new();
    let (mut a, b) = (Device::new(1), Device::new(2));
    for n in 0..6 {
        a.publish(&relay, &format!("a{n}")).await;
        b.publish(&relay, &format!("b{n}")).await;
    }
    b.write("a1", "edited");
    b.delete("a2");
    b.sync(&relay).await;
    a.sync(&relay).await;
    let tip = relay.tip();
    a.forget_relay_history();
    a.restart();
    settle(&relay, &[&a, &b]).await;
    assert_eq!(relay.tip(), tip);
}

#[tokio::test]
async fn an_idle_check_downloads_no_changes_and_still_notices_a_restore() {
    let relay = Relay::new();
    let (a, b, away) = (Device::new(1), Device::new(2), Device::new(3));
    b.publish(&relay, "kept").await;
    away.sync(&relay).await;
    b.publish(&relay, "lost").await;
    a.sync(&relay).await;
    a.sync(&relay).await;

    let five_minutes_pass = || {
        let aged =
            a.db.conn()
                .execute("UPDATE temp._yapstack_relay_checked SET at_ms = 0", [])
                .unwrap();
        assert_eq!(aged, 1);
    };
    five_minutes_pass();
    relay.downloaded.store(0, Ordering::SeqCst);
    a.sync(&relay).await;
    assert_eq!(relay.downloaded.load(Ordering::SeqCst), 0);

    // Back at the same tip, with another change there.
    relay.inner.restore_to(1);
    away.publish(&relay, "new").await;
    five_minutes_pass();
    a.sync(&relay).await;
    assert_eq!(ids(&a.notes()), ["kept", "lost", "new"]);
}

/// The app saves something after a cycle has read what to push and before it ends. The
/// checkpoint of that cycle must not claim the relay has it.
#[tokio::test]
async fn a_write_made_during_a_sync_survives_a_restore_to_that_point() {
    let relay = Relay::new();
    let a = Device::new(1);
    a.write("first", "first");
    let app = CrsqlDb::open(a.dir.path().join("library.db")).unwrap();
    *relay.before_pull.lock().unwrap() = Some(Box::new(move || {
        app.conn()
            .execute("INSERT INTO notes(id, body) VALUES ('meanwhile', 'x')", [])
            .unwrap();
    }));
    a.sync(&relay).await;
    // Only the hour's latest checkpoint is kept, so let one pass.
    let moved =
        a.db.conn()
            .execute("UPDATE _yapstack_relay_checkpoints SET hour = hour - 1", [])
            .unwrap();
    assert_eq!(moved, 1);
    a.sync(&relay).await;
    assert_eq!(relay.tip(), 2);

    relay.restore_to(1, &[&a]).await;
    assert_eq!(ids(&settle(&relay, &[&a]).await), ["first", "meanwhile"]);
}

/// Four devices write, delete and sync at random while the relay is restored again and again.
#[tokio::test]
async fn nothing_is_lost_however_often_the_relay_is_restored() {
    let mut restores = 0;
    for seed in 1..=25u64 {
        let mut state = seed;
        let mut random = |n: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % n
        };
        let relay = Relay::new();
        let devices: Vec<_> = (1..=4).map(Device::new).collect();
        let mut written = Vec::new();
        for step in 0..120 {
            let d = &devices[random(4) as usize];
            match random(12) {
                0..=4 => {
                    let id = format!("n{step:03}");
                    d.write(&id, &id);
                    written.push(id);
                }
                5 => {
                    let tip = relay.tip() as u64;
                    if tip > 0 {
                        let seen_by: Vec<_> = devices.iter().collect();
                        let to = (tip - random(tip.min(8)) - 1) as i64;
                        relay.restore_to(to, &seen_by).await;
                        restores += 1;
                    }
                }
                _ => {
                    let report = d.sync(&relay).await;
                    assert!(
                        report.first_transport_error().is_none(),
                        "seed {seed}: {report:?}"
                    );
                }
            }
        }
        let all: Vec<_> = devices.iter().collect();
        let notes = settle(&relay, &all).await;
        assert_eq!(ids(&notes), written, "seed {seed}");
    }
    assert!(restores > 100, "only {restores} restores");
}

/// Entries that were sent are deleted, so whatever a relay loses must come from the library.
#[tokio::test]
async fn a_relay_that_lost_everything_gets_it_back_without_the_sent_entries() {
    let relay = Relay::new();
    let (a, b) = (Device::new(1), Device::new(2));
    for n in 0..5 {
        a.publish(&relay, &format!("a{n}")).await;
        b.publish(&relay, &format!("b{n}")).await;
    }
    a.delete("a0");
    a.sync(&relay).await;
    a.sync(&relay).await;
    let left: i64 =
        a.db.conn()
            .query_row("SELECT count(*) FROM _yapstack_outbox", [], |r| r.get(0))
            .unwrap();
    assert_eq!(left, 0);

    relay.restore_to(0, &[&a]).await;
    drop(b);

    let notes = settle(&relay, &[&a]).await;
    assert_eq!(notes.len(), 9, "{:?}", ids(&notes));
}

/// Earlier versions kept every entry they sent.
#[tokio::test]
async fn entries_an_older_build_sent_are_removed_and_unsent_ones_are_not() {
    let relay = Relay::new();
    let a = Device::new(1);
    a.write("unsent", "unsent");
    outbox::enqueue_local(
        a.db.conn(),
        &cipher(),
        a.id,
        SYNC_SCHEMA_VERSION as i32,
        CRSQLITE_ENGINE_VERSION as i32,
    )
    .unwrap();
    a.db.conn()
        .execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT -40 UNION ALL SELECT i + 1 FROM n WHERE i < -1) \
             INSERT INTO _yapstack_outbox \
             (client_seq, ciphertext, schema_version, engine_version, acked, changeset_seq) \
             SELECT i, x'00', 1, 1, 1, 1 FROM n;",
        )
        .unwrap();

    let report = a.sync(&relay).await;

    assert_eq!(report.pushed, 1);
    assert_eq!(relay.tip(), 1, "nothing already sent goes out again");
    let left: i64 =
        a.db.conn()
            .query_row("SELECT count(*) FROM _yapstack_outbox", [], |r| r.get(0))
            .unwrap();
    assert_eq!(left, 0);
    assert_eq!(ids(&settle(&relay, &[&a]).await), ["unsent"]);
}

/// The entry goes and its place on the relay is noted in one step. An entry gone without the
/// note would leave its loss unnoticed.
#[tokio::test]
async fn an_ack_cut_short_leaves_the_entry_to_be_sent_again() {
    let relay = Relay::new();
    let a = Device::new(1);
    a.publish(&relay, "first").await;
    a.db.conn()
        .execute_batch(
            "CREATE TRIGGER cut BEFORE INSERT ON _yapstack_unreturned_acks \
             BEGIN SELECT RAISE(ABORT, 'test: cut short'); END;",
        )
        .unwrap();
    a.write("second", "second");
    assert!(a.sync(&relay).await.push_error.is_some());
    assert_eq!(outbox::pending(a.db.conn()).unwrap().entries, 1);
    a.db.conn().execute_batch("DROP TRIGGER cut;").unwrap();

    let report = a.sync(&relay).await;

    assert_eq!(report.pushed, 1);
    assert_eq!(relay.tip(), 2, "the relay recognises the entry it has");
    assert_eq!(settle(&relay, &[&a]).await.len(), 2);
}

#[tokio::test]
async fn a_device_that_only_downloads_reads_its_history_once() {
    let relay = Relay::new();
    let (a, b) = (Device::new(1), Device::new(2));
    for n in 0..5 {
        a.publish(&relay, &format!("a{n}")).await;
    }
    b.sync(&relay).await;
    b.sync(&relay).await;
    let conn = b.db.conn();
    let version: i64 = conn
        .query_row("SELECT crsql_db_version()", [], |r| r.get(0))
        .unwrap();
    assert_eq!(state::push_watermark(conn).unwrap(), version - 1);

    b.publish(&relay, "b").await;
    assert_eq!(settle(&relay, &[&a, &b]).await.len(), 6);
}

#[tokio::test]
async fn an_idle_cycle_does_not_wait_for_the_write_lock() {
    let relay = Relay::new();
    let a = Device::new(1);
    a.publish(&relay, "a").await;
    settle(&relay, &[&a]).await;
    let app = CrsqlDb::open(a.dir.path().join("library.db")).unwrap();
    app.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    a.db.conn().busy_timeout(std::time::Duration::ZERO).unwrap();

    let report = a.sync(&relay).await;

    assert!(report.push_error.is_none(), "{:?}", report.push_error);
    assert!(report.pull_error.is_none(), "{:?}", report.pull_error);
}

/// A table rebuild stamps the values it backfills with the current version, not a new one.
#[tokio::test]
async fn values_backfilled_after_a_download_are_sent() {
    let relay = Relay::new();
    let (a, b) = (Device::new(1), Device::new(2));
    a.publish(&relay, "a").await;
    b.sync(&relay).await;
    b.sync(&relay).await;
    b.db.conn()
        .execute_batch(
            "BEGIN; SELECT crsql_begin_alter('notes'); \
             INSERT INTO notes(id, body) VALUES ('backfilled', 'b'); \
             SELECT crsql_commit_alter('notes'); COMMIT;",
        )
        .unwrap();

    let notes = settle(&relay, &[&a, &b]).await;
    assert_eq!(ids(&notes), ["a", "backfilled"]);
}

/// A backup of one phone opened on another, with changes the first had not sent: some never
/// looked at, some waiting in its outbox. The first phone may be gone or still in use.
#[tokio::test]
async fn a_library_restored_on_a_new_phone_is_a_device_of_its_own() {
    for old_phone_is_gone in [true, false] {
        let relay = Relay::new();
        let old = Device::new(1).on_device(Some("old phone"));
        let mac = Device::new(2);
        old.publish(&relay, "sent").await;
        mac.publish(&relay, "mac").await;
        old.sync(&relay).await;
        let client = state::client_id(old.db.conn()).unwrap();
        old.write("waiting", "waiting");
        outbox::enqueue_local(
            old.db.conn(),
            &cipher(),
            old.id,
            SYNC_SCHEMA_VERSION as i32,
            CRSQLITE_ENGINE_VERSION as i32,
        )
        .unwrap();
        assert_eq!(outbox::pending(old.db.conn()).unwrap().entries, 1);
        old.write("unseen", "unseen");

        let new = old.copy(3).on_device(Some("new phone"));
        assert_ne!(new.site(), old.site());
        assert_ne!(state::client_id(new.db.conn()).unwrap(), client);
        assert_eq!(outbox::pending(new.db.conn()).unwrap().entries, 0);
        new.write("new", "new");
        old.write("old", "old");

        let notes = if old_phone_is_gone {
            settle(&relay, &[&mac, &new]).await
        } else {
            settle(&relay, &[&mac, &new, &old]).await
        };
        let mut expected = vec!["mac", "new", "sent", "unseen", "waiting"];
        if !old_phone_is_gone {
            expected.insert(2, "old");
        }
        assert_eq!(ids(&notes), expected);
        let site = new.site();
        assert_eq!(new.on_device(Some("new phone")).site(), site);
    }
}

#[tokio::test]
async fn a_restored_library_opened_and_cut_short_is_finished_at_the_next_open() {
    let relay = Relay::new();
    let old = Device::new(1).on_device(Some("old phone"));
    old.publish(&relay, "sent").await;
    old.write("unsent", "unsent");

    let new = old.copy(2);
    // The app stopped right after the first step.
    yapstack_sync::snapshot::resite_as_fresh_peer(new.db.conn()).unwrap();
    let new = new.on_device(Some("new phone"));
    assert_ne!(new.site(), old.site());
    drop(old);
    let notes = settle(&relay, &[&new]).await;
    assert_eq!(ids(&notes), ["sent", "unsent"]);
}

/// The new phone's id is saved last. Saved any earlier, a stop would leave a library that passes
/// for the new phone's own but still writes as the old one.
#[tokio::test]
async fn a_restored_library_stopped_at_any_step_does_not_keep_the_old_identity() {
    let stop_at_meta = |key: &str| {
        format!(
            "BEFORE INSERT ON _yapstack_sync_meta WHEN NEW.key = '{key}' \
             BEGIN SELECT RAISE(ABORT, 'stopped'); END"
        )
    };
    for stop in [
        "BEFORE UPDATE ON crsql_site_id BEGIN SELECT RAISE(ABORT, 'stopped'); END".to_owned(),
        stop_at_meta("pull_watermark"),
        stop_at_meta("device_id"),
    ] {
        let relay = Relay::new();
        let old = Device::new(1).on_device(Some("old phone"));
        old.publish(&relay, "sent").await;
        old.write("unsent", "unsent");

        let mut new = old.copy(2);
        let trigger = format!("CREATE TRIGGER stop {stop}");
        new.db.conn().execute_batch(&trigger).unwrap();
        let path = new.dir.path().join("library.db");
        new.db = CrsqlDb::open_in_memory().unwrap();
        let Err(e) = open_on_device(&path, Some("new phone")) else {
            panic!("not stopped: {stop}");
        };
        assert!(e.to_string().contains("stopped"), "{stop}: {e}");

        new.restart();
        new.db.conn().execute_batch("DROP TRIGGER stop").unwrap();
        let new = new.on_device(Some("new phone"));
        assert_ne!(new.site(), old.site(), "{stop}");
        drop(old);
        let notes = settle(&relay, &[&new]).await;
        assert_eq!(ids(&notes), ["sent", "unsent"], "{stop}");
    }
}

#[tokio::test]
async fn a_restart_an_update_or_an_unreadable_id_is_still_the_same_device() {
    let relay = Relay::new();
    // Synced by a build that kept no id: the first id is this device's.
    let mut phone = Device::new(1);
    phone.publish(&relay, "sent").await;
    phone.write("unsent", "unsent");
    let known = |d: &Device| {
        let conn = d.db.conn();
        (
            d.site(),
            state::client_id(conn).unwrap(),
            state::client_seq(conn).unwrap(),
            state::pull_watermark(conn).unwrap(),
            state::push_watermark(conn).unwrap(),
        )
    };
    let before = known(&phone);
    for id in [None, Some("phone"), Some("phone"), None, Some("phone")] {
        phone = phone.on_device(id);
        assert_eq!(known(&phone), before, "{id:?}");
    }
}

/// Entries staged by a recovery can hold another device's rows, which the capture never reads
/// again. Here an earlier copy of the library syncs before they are sent.
#[tokio::test]
async fn staged_changes_of_a_lost_device_survive_a_counter_that_went_back() {
    // With one, the counters are equal, and only the relay's refusal shows the reused number.
    for sent_by_the_copy in [&["x1"][..], &["x1", "x2", "x3"]] {
        staged_changes_survive(sent_by_the_copy).await;
    }
}

async fn staged_changes_survive(sent_by_the_copy: &[&str]) {
    let relay = Relay::new();
    let (gone, mut b) = (Device::new(1), Device::new(2));
    gone.publish(&relay, "kept").await;
    b.publish(&relay, "b0").await;
    b.sync(&relay).await;
    let backup = b.copy(2);
    gone.publish(&relay, "lost").await;
    b.sync(&relay).await;

    relay.restore_to(2, &[&b]).await;
    drop(gone);
    // Notices the restore and stages `lost`; the app quits before the next cycle sends it.
    b.sync(&relay).await;
    assert_eq!(outbox::pending(b.db.conn()).unwrap().entries, 1);

    // The user opens a backup of the library, writes in it, then puts this one back.
    for id in sent_by_the_copy {
        backup.publish(&relay, id).await;
    }
    b.restart();

    let notes = settle(&relay, &[&b]).await;
    assert_eq!(
        ids(&notes),
        [&["b0", "kept", "lost"], sent_by_the_copy].concat()
    );
    assert_eq!(relay.times_sent("lost").await, 1);
    assert_eq!(relay.times_sent("kept").await, 1, "it was never missing");
}

/// The same regression with nothing staged by a recovery costs no second download, also after a
/// recovery that is finished.
#[tokio::test]
async fn a_counter_that_went_back_downloads_nothing_again() {
    let relay = Relay::new();
    let (a, mut b) = (Device::new(1), Device::new(2));
    b.publish(&relay, "b0").await;
    a.publish(&relay, "a0").await;
    b.sync(&relay).await;
    relay.restore_to(1, &[&b]).await;
    b.sync(&relay).await;
    b.sync(&relay).await;
    assert_eq!(relay.tip(), 2, "sent `a0` back");
    let backup = b.copy(2);
    for id in ["x1", "x2"] {
        backup.publish(&relay, id).await;
    }
    b.write("b1", "b1");
    outbox::enqueue_local(b.db.conn(), &cipher(), b.id, 1, 1).unwrap();
    b.restart();
    relay.lowest_since.store(i64::MAX, Ordering::SeqCst);
    b.sync(&relay).await;
    assert!(relay.lowest_since.load(Ordering::SeqCst) >= 1);
    let notes = settle(&relay, &[&a, &b]).await;
    assert_eq!(ids(&notes), ["a0", "b0", "b1", "x1", "x2"]);
}

/// The computer that hosts the relay is restored from a backup, so its library goes back too and
/// gives the numbers of the lost changes to new ones. The laptop was closed meanwhile.
#[tokio::test]
async fn a_library_restored_with_the_relay_hides_nothing_from_a_closed_laptop() {
    for (lost, new, laptop_wrote) in [(3, 3, false), (3, 5, false), (20, 30, false), (3, 5, true)] {
        let relay = Relay::new();
        let (main, mut laptop) = (Device::new(1), Device::new(2));
        main.publish(&relay, "kept").await;
        main.publish(&relay, "deleted later").await;
        laptop.sync(&relay).await;
        let (backup, tip) = (main.copy(1), relay.tip() as i64);

        for n in 0..lost - 1 {
            main.publish(&relay, &format!("lost {n}")).await;
        }
        if laptop_wrote {
            laptop.publish(&relay, "laptop").await;
        }
        main.delete("deleted later");
        main.sync(&relay).await;
        laptop.sync(&relay).await;
        drop(main);

        relay.inner.restore_to(tip);
        let main = backup;
        for n in 0..new {
            main.publish(&relay, &format!("new {n}")).await;
        }
        laptop.restart();
        let notes = settle(&relay, &[&main, &laptop]).await;
        let mut expected: Vec<String> = (0..lost - 1).map(|n| format!("lost {n}")).collect();
        expected.extend((0..new).map(|n| format!("new {n}")));
        expected.push("kept".into());
        if laptop_wrote {
            expected.push("laptop".into());
        }
        expected.sort();
        assert_eq!(ids(&notes), expected, "{lost} lost, {new} new");
    }
}

/// A push whose answer was lost is sent again under its number. After a restore it can land at
/// the place it had, with another device's change before it that this one never got.
#[tokio::test]
async fn a_change_sent_again_at_its_old_place_does_not_hide_the_one_before_it() {
    let relay = Relay::new();
    let (a, mut b) = (Device::new(1), Device::new(2));
    b.publish(&relay, "b0").await;
    b.write("b1", "b1");
    relay.lose_answers.store(true, Ordering::SeqCst);
    let report = b.sync(&relay).await;
    assert!(report.push_error.is_some() && report.pull_error.is_none());
    relay.lose_answers.store(false, Ordering::SeqCst);

    relay.inner.restore_to(0);
    a.publish(&relay, "a0").await;
    b.restart();
    assert_eq!(ids(&settle(&relay, &[&b, &a]).await), ["a0", "b0", "b1"]);
}

/// Without a restore, a lost answer is no reason to pull anything again.
#[tokio::test]
async fn a_lost_answer_alone_starts_no_recovery() {
    let relay = Relay::new();
    let (a, b) = (Device::new(1), Device::new(2));
    a.publish(&relay, "a0").await;
    b.sync(&relay).await;
    for n in 0..5 {
        relay.lowest_since.store(i64::MAX, Ordering::SeqCst);
        relay.lose_answers.store(n % 2 == 0, Ordering::SeqCst);
        b.write(&format!("b{n}"), "");
        b.sync(&relay).await;
        assert!(relay.lowest_since.load(Ordering::SeqCst) >= n);
    }
}

/// alpha.15 keeps the anchor and checkpoints without a hash, and can open the library again later.
#[tokio::test]
async fn a_place_saved_without_its_hash_gets_one_at_the_next_sync() {
    let relay = Relay::new();
    let (main, mut laptop) = (Device::new(1), Device::new(2));
    main.publish(&relay, "0").await;
    main.publish(&relay, "1").await;
    laptop.sync(&relay).await;
    let backup = main.copy(1);
    let hash_of_1 = state::get_meta(laptop.db.conn(), "pull_anchor_hash").unwrap();
    assert!(hash_of_1.is_some());
    main.publish(&relay, "lost").await;
    laptop.sync(&relay).await;
    let hash = state::get_meta(laptop.db.conn(), "pull_anchor_hash").unwrap();

    for left_behind in [None, hash_of_1] {
        laptop.forget_hashes();
        if let Some(hash) = left_behind {
            state::set_meta(laptop.db.conn(), "pull_anchor_hash", &hash).unwrap();
        }
        laptop.restart();
        relay.lowest_since.store(i64::MAX, Ordering::SeqCst);
        laptop.sync(&relay).await;
        assert_eq!(relay.lowest_since.load(Ordering::SeqCst), 2, "no recovery");
        assert_eq!(
            state::get_meta(laptop.db.conn(), "pull_anchor_hash").unwrap(),
            hash
        );
    }

    relay.inner.restore_to(2);
    backup.publish(&relay, "new").await;
    laptop.restart();
    let notes = settle(&relay, &[&backup, &laptop]).await;
    assert_eq!(ids(&notes), ["0", "1", "lost", "new"]);
}

/// The numbers at an old checkpoint were used again, which only a hash can show.
#[tokio::test]
async fn a_recovery_does_not_start_from_a_checkpoint_without_a_hash() {
    let relay = Relay::new();
    let (main, mut laptop) = (Device::new(1), Device::new(2));
    main.publish(&relay, "kept").await;
    let backup = main.copy(1);
    main.publish(&relay, "lost").await;
    laptop.sync(&relay).await;
    laptop.forget_hashes();
    laptop.an_hour_passes();
    laptop.restart();
    laptop.sync(&relay).await;

    relay.inner.restore_to(1);
    backup.publish(&relay, "new").await;
    laptop.restart();
    let notes = settle(&relay, &[&backup, &laptop]).await;
    assert_eq!(ids(&notes), ["kept", "lost", "new"]);
}

/// Otherwise a quiet library would be pulled from the start after a restore.
#[tokio::test]
async fn a_checkpoint_with_a_hash_is_saved_beside_an_old_one_at_the_same_place() {
    let relay = Relay::new();
    let (main, mut laptop) = (Device::new(1), Device::new(2));
    main.publish(&relay, "0").await;
    main.publish(&relay, "1").await;
    laptop.sync(&relay).await;
    laptop.forget_hashes();
    laptop.an_hour_passes();
    laptop.restart();
    laptop.sync(&relay).await;
    laptop.an_hour_passes();
    main.publish(&relay, "lost").await;
    laptop.sync(&relay).await;

    relay.restore_to(2, &[&laptop]).await;
    relay.lowest_since.store(i64::MAX, Ordering::SeqCst);
    laptop.sync(&relay).await;
    assert_eq!(relay.lowest_since.load(Ordering::SeqCst), 1);
    let notes = settle(&relay, &[&main, &laptop]).await;
    assert_eq!(ids(&notes), ["0", "1", "lost"]);
}
