// SPDX-License-Identifier: AGPL-3.0-only
//! Changes that were waiting to be sent when the account's key changed (CRYPTO_SPEC §16.9): none
//! may be lost, and none may go out under an earlier key.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use uuid::Uuid;
use yapstack_common::sync::{
    CompletenessResponse, PullResponse, PushRequest, PushResponse, SyncCapabilityLevels,
    MAX_PUSH_BYTES,
};
use yapstack_crypto::rotation::Keyring;
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::outbox::{self, DrainReport};
use yapstack_sync::transport::{MockRelay, SyncTransport};
use yapstack_sync::{
    held, state, CrsqlDb, SyncError, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION,
};

const SV: i32 = SYNC_SCHEMA_VERSION as i32;
const EV: i32 = CRSQLITE_ENGINE_VERSION as i32;

/// The key of the `n`th change. The third has the second's number, as after a relay restore.
fn key(n: u8) -> (u32, [u8; 32]) {
    (u32::from(n) - u32::from(n >= 2), [n + 1; 32])
}

const NEWEST: u8 = 4;

/// Holds the key `n` and all before it.
fn holds(n: u8) -> ChangesetCipher {
    let mut older = Keyring::new();
    for (epoch, k) in (0..n).map(key) {
        older.add(epoch, &k);
    }
    only(n).with_older_keys(older)
}

fn only(n: u8) -> ChangesetCipher {
    let (epoch, k) = key(n);
    ChangesetCipher::new(
        k,
        epoch,
        Uuid::from_u128(99),
        SYNC_SCHEMA_VERSION,
        CRSQLITE_ENGINE_VERSION,
    )
}

#[derive(Default)]
struct Relay {
    inner: MockRelay,
    /// Pushes don't arrive.
    no_push: AtomicBool,
    /// Pushes arrive, but the answer doesn't.
    lose_answers: AtomicBool,
    down: AtomicBool,
    /// The number the uploads name.
    said: AtomicU32,
}

/// Every upload has to open under a key with the number it names. The relay can't check that.
fn check_number(said: u32, req: &PushRequest) {
    for c in &req.changes {
        let blob = B64.decode(&c.ciphertext).unwrap();
        let opens = (0..=NEWEST)
            .filter(|n| key(*n).0 == said)
            .any(|n| only(n).decrypt(c.client_id, c.client_seq, &blob).is_ok());
        assert!(opens, "an upload under another key than number {said}");
    }
}

fn lost() -> SyncError {
    SyncError::Network("test: no answer".into())
}

#[async_trait]
impl SyncTransport for Relay {
    fn set_key_epoch(&self, epoch: u32) {
        self.said.store(epoch, Ordering::SeqCst);
        self.inner.set_key_epoch(epoch);
    }
    async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
        if self.no_push.load(Ordering::SeqCst) || self.down.load(Ordering::SeqCst) {
            return Err(lost());
        }
        check_number(self.said.load(Ordering::SeqCst), &req);
        let answer = self.inner.push(req).await?;
        if self.lose_answers.load(Ordering::SeqCst) {
            return Err(lost());
        }
        Ok(answer)
    }
    async fn push_batch(&self, req: PushRequest, level: i32) -> Result<PushResponse, SyncError> {
        check_number(self.said.load(Ordering::SeqCst), &req);
        self.inner.push_batch(req, level).await
    }
    async fn pull(&self, since: i64, limit: i64) -> Result<PullResponse, SyncError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(lost());
        }
        self.inner.pull(since, limit).await
    }
    async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(lost());
        }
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

fn open(dir: &Path) -> CrsqlDb {
    CrsqlDb::open(dir.join("library.db")).unwrap()
}

impl Device {
    fn new(id: u128) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path());
        db.conn()
            .execute_batch(
                "CREATE TABLE notes(id TEXT NOT NULL PRIMARY KEY, body TEXT NOT NULL DEFAULT '');\
                 SELECT crsql_as_crr('notes');",
            )
            .unwrap();
        Self {
            dir,
            db,
            id: Uuid::from_u128(id),
        }
    }

    fn restart(&mut self) {
        self.db = CrsqlDb::open_in_memory().unwrap();
        self.db = open(self.dir.path());
    }

    fn copy(&self) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        self.db
            .conn()
            .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
            .unwrap();
        let db = open(dir.path());
        Self { dir, db, ..*self }
    }

    fn write(&self, id: &str) {
        self.db
            .conn()
            .execute("INSERT INTO notes(id, body) VALUES (?1, ?1)", [id])
            .unwrap();
    }

    /// Write a note and capture it under `cipher`, unsent.
    fn queue(&self, id: &str, cipher: &ChangesetCipher) {
        self.write(id);
        let made = outbox::enqueue_local(self.db.conn(), cipher, self.id, SV, EV).unwrap();
        assert_eq!(made.len(), 1);
    }

    fn notes(&self) -> Vec<String> {
        self.db
            .conn()
            .prepare("SELECT id FROM notes ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The unsent entries: number, ciphertext and the levels saved with it.
    #[allow(clippy::type_complexity)]
    fn unsent(&self) -> Vec<(i64, Vec<u8>, (i32, i32, i32))> {
        self.db
            .conn()
            .prepare(
                "SELECT client_seq, ciphertext, schema_version, engine_version, \
                 required_sync_capability FROM _yapstack_outbox WHERE acked=0 ORDER BY client_seq",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, (r.get(2)?, r.get(3)?, r.get(4)?)))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    async fn sync(&self, relay: &Relay, cipher: &ChangesetCipher) -> DrainReport {
        outbox::drain_once(self.db.conn(), cipher, relay, self.id, SV, EV)
            .await
            .unwrap()
    }

    async fn sync_cleanly(&self, relay: &Relay, cipher: &ChangesetCipher) {
        for _ in 0..3 {
            let report = self.sync(relay, cipher).await;
            assert!(report.first_transport_error().is_none(), "{report:?}");
        }
        assert!(self.unsent().is_empty());
    }
}

/// Every change the relay got after the first `skip`, checked to open under the key `n`.
async fn all_under(relay: &Relay, skip: i64, n: u8) {
    let page = relay.inner.pull(skip, 500).await.unwrap();
    assert!(!page.has_more);
    for c in page.changes {
        let blob = B64.decode(&c.ciphertext).unwrap();
        let opened = only(n).decrypt(c.client_id, c.client_seq, &blob);
        assert!(
            opened.is_ok(),
            "change {} is under another key",
            c.changeset_seq
        );
    }
}

/// What a new device with every key up to `n` gets.
async fn on_a_new_device(relay: &Relay, n: u8) -> Vec<String> {
    let fresh = Device::new(1_000);
    let report = fresh.sync(relay, &holds(n)).await;
    assert_eq!(report.crypto_quarantined, 0);
    fresh.notes()
}

#[tokio::test]
async fn unsent_changes_go_out_under_the_new_key_after_one_or_several_changes() {
    for changes in 1..=3 {
        let relay = Relay::default();
        let a = Device::new(1);
        for n in 0..=changes {
            a.queue(&format!("under {n}"), &only(n));
        }
        // An entry keeps the levels it was captured with.
        a.db.conn()
            .execute(
                "UPDATE _yapstack_outbox SET required_sync_capability=1 WHERE client_seq=1",
                [],
            )
            .unwrap();
        a.write("not captured yet");
        relay.no_push.store(true, Ordering::SeqCst);
        a.sync(&relay, &holds(changes)).await;
        let unsent = a.unsent();
        let levels: Vec<_> = unsent.iter().filter(|e| e.2 == (SV, EV, 1)).collect();
        assert_eq!(levels.len(), 1);
        for (seq, blob, _) in &unsent {
            assert!(only(changes).decrypt(a.id, *seq, blob).is_ok());
        }
        // Another cycle changes nothing.
        a.sync(&relay, &holds(changes)).await;
        assert_eq!(a.unsent(), unsent);

        relay.no_push.store(false, Ordering::SeqCst);
        a.db.conn()
            .execute("UPDATE _yapstack_outbox SET required_sync_capability=0", [])
            .unwrap();
        a.sync_cleanly(&relay, &holds(changes)).await;
        all_under(&relay, 0, changes).await;
        assert_eq!(on_a_new_device(&relay, changes).await, a.notes());
        assert_eq!(a.notes().len(), usize::from(changes) + 2);
    }
}

#[tokio::test]
async fn a_push_whose_answer_was_lost_before_the_change_does_no_harm() {
    let relay = Relay::default();
    let a = Device::new(1);
    a.write("arrived");
    relay.lose_answers.store(true, Ordering::SeqCst);
    assert!(a.sync(&relay, &only(0)).await.push_error.is_some());
    relay.lose_answers.store(false, Ordering::SeqCst);
    assert_eq!(a.unsent().len(), 1);
    assert_eq!(relay.inner.stored_pairs(), [(a.id, 1)]);

    a.write("later");
    a.sync_cleanly(&relay, &holds(1)).await;
    // Under its old number the resealed copy would be other bytes for a number that is taken.
    assert_eq!(
        relay.inner.stored_pairs(),
        [(a.id, 1), (a.id, 2), (a.id, 3)]
    );
    all_under(&relay, 1, 1).await;
    assert_eq!(on_a_new_device(&relay, 1).await, ["arrived", "later"]);
}

/// A cycle that meets another account key than its own, a newer one or an earlier one, sends
/// nothing and uses nothing of what it pulled. It doesn't start a recovery either, although here the
/// relay also lost a change this device has.
#[tokio::test]
async fn a_cycle_under_another_key_than_the_accounts_changes_nothing() {
    for (mine, accounts) in [(0, 1), (1, 0)] {
        for restored in [false, true] {
            let relay = Relay::default();
            let (mut a, b) = (Device::new(1), Device::new(2));
            for id in ["a1", "a2"] {
                a.write(id);
                a.sync_cleanly(&relay, &only(mine)).await;
            }
            if restored {
                relay.inner.restore_to(1);
            }
            relay.inner.set_account_key(u32::from(accounts));
            b.write("from b");
            b.sync_cleanly(&relay, &holds(accounts)).await;
            let on_the_relay = relay.inner.stored_pairs();

            a.queue("unsent", &only(mine));
            let (unsent, cursor) = (a.unsent(), state::pull_watermark(a.db.conn()).unwrap());
            a.restart();
            let report = a.sync(&relay, &only(mine)).await;
            let number = u32::from(accounts);
            for e in [&report.push_error, &report.pull_error] {
                assert!(
                    matches!(e, Some(SyncError::OtherKey { relay }) if *relay == number),
                    "{e:?}"
                );
            }
            assert_eq!(relay.inner.stored_pairs(), on_the_relay);
            assert_eq!(a.unsent(), unsent);
            assert_eq!(state::pull_watermark(a.db.conn()).unwrap(), cursor);
            assert_eq!(a.notes(), ["a1", "a2", "unsent"]);
            assert_eq!(outbox::crypto_quarantine_pending(a.db.conn()).unwrap(), 0);
            let recovery = state::get_meta(a.db.conn(), "relay_recovery_floor").unwrap();
            assert_eq!(recovery, None);

            if mine < accounts {
                // With the new key it goes on from there.
                a.sync_cleanly(&relay, &holds(accounts)).await;
                assert_eq!(a.notes(), ["a1", "a2", "from b", "unsent"]);
                assert_eq!(on_a_new_device(&relay, accounts).await, a.notes());
                all_under(&relay, on_the_relay.len() as i64, accounts).await;
            }
        }
    }
}

/// An older copy of the library has a lower counter than the relay has seen from this device.
#[tokio::test]
async fn numbers_are_compared_with_the_relay_before_anything_is_sealed_again() {
    let relay = Relay::default();
    let mut a = Device::new(1);
    a.queue("waiting", &only(0));
    let mut older = a.copy();
    for id in ["x1", "x2", "x3"] {
        a.write(id);
        a.sync_cleanly(&relay, &only(0)).await;
    }
    a.restart();
    let sent = relay.inner.stored_pairs();
    older.restart();
    older.write("new in the copy");

    // Without the relay's answer nothing is touched.
    let before = older.unsent();
    relay.down.store(true, Ordering::SeqCst);
    assert!(older.sync(&relay, &holds(1)).await.push_error.is_some());
    assert_eq!(older.unsent(), before);

    relay.down.store(false, Ordering::SeqCst);
    older.sync_cleanly(&relay, &holds(1)).await;
    let numbers: Vec<_> = relay.inner.stored_pairs().split_off(sent.len());
    assert!(!numbers.is_empty());
    assert!(numbers.iter().all(|n| !sent.contains(n)), "{numbers:?}");
    all_under(&relay, sent.len() as i64, 1).await;
    let all = ["new in the copy", "waiting", "x1", "x2", "x3"];
    assert_eq!(on_a_new_device(&relay, 1).await, all);
    assert_eq!(older.notes(), all);
}

#[tokio::test]
async fn without_the_earlier_key_nothing_is_sent_or_dropped_and_the_pull_goes_on() {
    let relay = Relay::default();
    let (a, b) = (Device::new(1), Device::new(2));
    a.queue("waiting", &only(0));
    b.write("from b");
    b.sync_cleanly(&relay, &only(1)).await;

    // An older app dropped the keyring, or fetching it failed.
    a.write("not captured yet");
    let before = a.unsent();
    let report = a.sync(&relay, &only(1)).await;
    assert!(matches!(
        report.push_error,
        Some(SyncError::UnsentUnreadable)
    ));
    assert!(report.pull_error.is_none());
    assert_eq!(a.unsent(), before);
    assert_eq!(a.notes(), ["from b", "not captured yet", "waiting"]);
    assert_eq!(relay.inner.stored_pairs().len(), 1);

    a.sync_cleanly(&relay, &holds(1)).await;
    all_under(&relay, 0, 1).await;
    assert_eq!(on_a_new_device(&relay, 1).await, a.notes());
}

/// Put `rows` of `d` in one entry under `cipher`, as a build without a size limit did.
fn queue_raw(d: &Device, cipher: &ChangesetCipher) {
    let conn = d.db.conn();
    state::ensure_meta_table(conn).unwrap();
    let since = state::push_watermark(conn).unwrap();
    let rows = yapstack_sync::change::read_local_changes_since(conn, since).unwrap();
    let through = rows.rows.iter().map(|r| r.db_version).max().unwrap();
    outbox::ensure_outbox_table(conn).unwrap();
    let seq = state::next_client_seq(conn).unwrap();
    let blob = cipher.encrypt(d.id, seq, &rows.encode()).unwrap();
    conn.execute(
        "INSERT INTO _yapstack_outbox (client_seq, ciphertext, schema_version, engine_version, \
         acked, required_sync_capability) VALUES (?1, ?2, ?3, ?4, 0, 0)",
        rusqlite::params![seq, blob, SV, EV],
    )
    .unwrap();
    state::set_push_watermark(conn, through).unwrap();
}

#[tokio::test]
async fn an_entry_too_big_to_send_is_held_whether_or_not_a_key_opens_it() {
    for cipher in [holds(1), only(1).with_every_key()] {
        an_entry_too_big_to_send_is_held(&cipher).await;
    }
}

async fn an_entry_too_big_to_send_is_held(cipher: &ChangesetCipher) {
    let relay = Relay::default();
    let a = Device::new(1);
    a.db.conn()
        .execute(
            "INSERT INTO notes VALUES ('big', printf('%.*c', ?1, 'x'))",
            [MAX_PUSH_BYTES as i64 + 1],
        )
        .unwrap();
    queue_raw(&a, &only(0));
    a.write("small");
    a.sync_cleanly(&relay, cipher).await;
    let held = held::held_rows(a.db.conn()).unwrap();
    assert_eq!(held, [("notes".to_string(), "big".to_string())]);
    assert_eq!(on_a_new_device(&relay, 1).await, ["small"]);
    a.db.conn()
        .execute("UPDATE notes SET body='short' WHERE id='big'", [])
        .unwrap();
    a.sync_cleanly(&relay, cipher).await;
    all_under(&relay, 0, 1).await;
    assert_eq!(on_a_new_device(&relay, 1).await, ["big", "small"]);
}

/// A device with an unsent entry under the key 0 that holds a note of a device that is gone and
/// that the relay lost, plus one of its own.
async fn with_a_lost_device_s_note(relay: &Relay) -> Device {
    with_an_older_copy(relay).await.0
}

/// That device, and a copy of its library from before.
async fn with_an_older_copy(relay: &Relay) -> (Device, Device) {
    let (gone, a) = (Device::new(1), Device::new(2));
    a.write("a0");
    a.sync_cleanly(relay, &only(0)).await;
    let copy = a.copy();
    gone.write("gone");
    gone.sync(relay, &only(0)).await;
    a.sync_cleanly(relay, &only(0)).await;
    relay.down.store(true, Ordering::SeqCst);
    a.sync(relay, &only(0)).await;
    relay.inner.restore_to(1);
    relay.down.store(false, Ordering::SeqCst);
    // Notices the restore and stages the note.
    a.sync(relay, &only(0)).await;
    assert_eq!(a.unsent().len(), 1);
    a.queue("a1", &only(0));
    (a, copy)
}

/// What a recovery staged is still known as that after it got new numbers. Here the older copy
/// syncs before those entries are sent, so they are dropped.
#[tokio::test]
async fn a_lost_device_s_note_survives_a_key_change_and_then_a_counter_that_went_back() {
    let relay = Relay::default();
    let (mut a, copy) = with_an_older_copy(&relay).await;
    relay.no_push.store(true, Ordering::SeqCst);
    a.sync(&relay, &holds(1)).await;
    assert_eq!(a.unsent().iter().map(|e| e.0).collect::<Vec<_>>(), [4, 5]);
    relay.no_push.store(false, Ordering::SeqCst);
    for id in ["x1", "x2", "x3", "x4", "x5"] {
        copy.write(id);
        copy.sync_cleanly(&relay, &holds(1)).await;
    }
    a.restart();
    a.sync_cleanly(&relay, &holds(1)).await;
    assert_eq!(
        on_a_new_device(&relay, 1).await,
        ["a0", "a1", "gone", "x1", "x2", "x3", "x4", "x5"]
    );
}

#[tokio::test]
async fn an_entry_no_key_opens_is_replaced_from_the_library() {
    let relay = Relay::default();
    let mut a = with_a_lost_device_s_note(&relay).await;
    a.restart();
    // Dropped only once it is certain that there is no such key.
    let report = a.sync(&relay, &only(1)).await;
    assert!(matches!(
        report.push_error,
        Some(SyncError::UnsentUnreadable)
    ));
    assert_eq!(a.unsent().len(), 2);

    a.sync_cleanly(&relay, &only(1).with_every_key()).await;
    all_under(&relay, 1, 1).await;
    assert_eq!(on_a_new_device(&relay, 1).await, ["a0", "a1", "gone"]);
    // Only what the relay was missing went out.
    assert!(relay.inner.stored_pairs().len() <= 3);
}

/// Stop the app inside every write of a reseal: `RAISE` rolls the open transaction back and
/// ends the cycle, as a kill there would, and the trigger is gone at the next start.
#[tokio::test]
async fn a_stop_anywhere_loses_nothing() {
    let outbox_at = |event: &str, row: &str, seq: i64| {
        format!("BEFORE {event} ON main._yapstack_outbox WHEN {row}.client_seq={seq}")
    };
    let meta_at = |event: &str, key: &str| {
        format!("BEFORE {event} ON main._yapstack_sync_meta WHEN NEW.key='{key}'")
    };
    // Entries 2 (staged by the recovery) and 3 become 4 and 5.
    let mut stops = vec![];
    for seq in 2..=5 {
        stops.push(outbox_at("INSERT", "NEW", seq));
        stops.push(outbox_at("DELETE", "OLD", seq));
    }
    for name in [
        "client_seq",
        "pull_watermark",
        "push_watermark",
        "relay_recovery_floor",
        "relay_resent_through",
    ] {
        stops.push(meta_at("INSERT", name));
        stops.push(meta_at("UPDATE", name));
    }
    let mut hit = 0;
    for cipher in [holds(1), only(1).with_every_key()] {
        for stop in &stops {
            let relay = Relay::default();
            let mut a = with_a_lost_device_s_note(&relay).await;
            a.restart();
            a.write("not captured yet");
            a.db.conn()
                .execute_batch(&format!(
                    "CREATE TEMP TRIGGER stop {stop} BEGIN SELECT RAISE(ABORT, 'stopped'); END;"
                ))
                .unwrap();
            let stopped = outbox::drain_once(a.db.conn(), &cipher, &relay, a.id, SV, EV).await;
            let was_hit = match &stopped {
                Ok(r) => [&r.push_error, &r.pull_error]
                    .into_iter()
                    .flatten()
                    .any(|e| e.to_string().contains("stopped")),
                Err(e) => e.to_string().contains("stopped"),
            };
            hit += usize::from(was_hit);
            a.restart();
            a.sync_cleanly(&relay, &cipher).await;
            all_under(&relay, 1, 1).await;
            assert_eq!(
                on_a_new_device(&relay, 1).await,
                ["a0", "a1", "gone", "not captured yet"],
                "stopped {stop}"
            );
        }
    }
    assert!(hit >= 12, "only {hit} stops were reached");
}

/// Two devices write, sync and restart while the key changes, the relay goes back and answers get
/// lost, in an order of chance that is the same in every run. Nothing is lost, and a cycle under
/// another key than the account's changes nothing.
#[tokio::test]
async fn devices_lose_nothing_whatever_happens_around_key_changes() {
    // Each has a number of its own.
    const CHANGES: [u8; 4] = [0, 1, 3, NEWEST];
    let mut ended_early = 0;
    for seed in 1..=30_u64 {
        let mut chance = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut one_of = |sides: u64| {
            chance ^= chance << 13;
            chance ^= chance >> 7;
            chance ^= chance << 17;
            (chance >> 11) % sides
        };
        let relay = Relay::default();
        relay.inner.set_account_key(0);
        let mut account = 0;
        let mut devices = [(Device::new(1), 0), (Device::new(2), 0)];
        let mut written = Vec::new();
        for step in 0..40 {
            let (device, on) = &mut devices[one_of(2) as usize];
            match one_of(12) {
                0..=3 => {
                    written.push(format!("{seed}-{step:02}"));
                    device.write(written.last().unwrap());
                }
                4 if account + 1 < CHANGES.len() => {
                    account += 1;
                    relay.inner.set_account_key(key(CHANGES[account]).0);
                }
                5 => device.restart(),
                6 => relay.lose_answers.store(one_of(2) == 0, Ordering::SeqCst),
                7 => relay.no_push.store(one_of(2) == 0, Ordering::SeqCst),
                8 => {
                    let stored = relay.inner.stored_pairs().len() as i64;
                    if stored > 2 {
                        relay.inner.restore_to(stored - 1 - one_of(2) as i64);
                    }
                }
                9 => *on = account,
                _ => {
                    let has = |d: &Device| (state::pull_watermark(d.db.conn()).unwrap(), d.notes());
                    let before = has(device);
                    let report = device.sync(&relay, &holds(CHANGES[*on])).await;
                    let other = matches!(report.pull_error, Some(SyncError::OtherKey { .. }));
                    assert_eq!(other, *on != account, "seed {seed}: {report:?}");
                    if other {
                        ended_early += 1;
                        assert_eq!(has(device), before, "seed {seed}");
                    }
                }
            }
        }
        relay.lose_answers.store(false, Ordering::SeqCst);
        relay.no_push.store(false, Ordering::SeqCst);
        for _ in 0..4 {
            for (device, _) in &devices {
                device.sync(&relay, &holds(CHANGES[account])).await;
            }
        }
        written.sort();
        for (device, _) in &devices {
            assert_eq!(device.notes(), written, "seed {seed}");
            assert!(device.unsent().is_empty(), "seed {seed}");
            let unreadable = outbox::crypto_quarantine_pending(device.db.conn()).unwrap();
            assert_eq!(unreadable, 0, "seed {seed}");
        }
    }
    assert!(
        ended_early > 20,
        "only {ended_early} cycles met another key"
    );
}
