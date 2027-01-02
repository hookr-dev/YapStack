// SPDX-License-Identifier: AGPL-3.0-only
//! A device that holds earlier vault keys reads what was sealed under them and seals under the
//! current one (CRYPTO_SPEC §16.3).

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use uuid::Uuid;
use yapstack_crypto::audio_stream::{seal_blob, AudioIdentity, AudioKeys};
use yapstack_crypto::rotation::Keyring;
use yapstack_sync::audio::{self, FetchProgress, FetchResult};
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::outbox::{
    crypto_quarantine_pending, drain_once, drain_once_with_progress, retry_crypto_quarantine,
    DrainReport, Progress,
};
use yapstack_sync::transport::{MockRelay, SyncTransport};
use yapstack_sync::{state, CrsqlDb, SyncError, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};

const TENANT: Uuid = Uuid::from_u128(7);
const FIRST: (u32, [u8; 32]) = (0, [0x10; 32]);
const SECOND: (u32, [u8; 32]) = (1, [0x21; 32]);
/// The same epoch as [`SECOND`], as after a relay restore.
const SECOND_AGAIN: (u32, [u8; 32]) = (1, [0x22; 32]);
const CURRENT: (u32, [u8; 32]) = (2, [0x30; 32]);
/// The current epoch and another key.
const UNKNOWN: (u32, [u8; 32]) = (2, [0x3f; 32]);
/// Earlier than the current key, with the same number, as after a relay restore.
const SAME_NUMBER: (u32, [u8; 32]) = (2, [0x31; 32]);
/// Earlier than the current key, with a higher number, as after a relay restore.
const HIGHER: (u32, [u8; 32]) = (3, [0x40; 32]);

fn only((epoch, key): (u32, [u8; 32])) -> ChangesetCipher {
    ChangesetCipher::new(
        key,
        epoch,
        TENANT,
        SYNC_SCHEMA_VERSION,
        CRSQLITE_ENGINE_VERSION,
    )
}

fn keyring(keys: &[(u32, [u8; 32])]) -> Keyring {
    let mut ring = Keyring::new();
    for (epoch, key) in keys {
        ring.add(*epoch, key);
    }
    ring
}

fn library() -> CrsqlDb {
    set_up(CrsqlDb::open_in_memory().unwrap())
}

fn set_up(db: CrsqlDb) -> CrsqlDb {
    db.conn()
        .execute_batch(
            "CREATE TABLE kv (id TEXT PRIMARY KEY NOT NULL, v TEXT NOT NULL DEFAULT '');\
             SELECT crsql_as_crr('kv');",
        )
        .unwrap();
    db
}

fn write(db: &CrsqlDb, id: &str) {
    db.conn()
        .execute("INSERT INTO kv(id,v) VALUES(?1,?1)", [id])
        .unwrap();
}

fn has(db: &CrsqlDb, id: &str) -> bool {
    db.conn()
        .query_row("SELECT EXISTS(SELECT 1 FROM kv WHERE id=?1)", [id], |r| {
            r.get(0)
        })
        .unwrap()
}

async fn sync(db: &CrsqlDb, cipher: &ChangesetCipher, relay: &MockRelay) -> DrainReport {
    let report = drain(db, cipher, relay).await;
    assert!(report.push_error.is_none() && report.pull_error.is_none());
    report
}

async fn drain(db: &CrsqlDb, cipher: &ChangesetCipher, relay: &MockRelay) -> DrainReport {
    let me = state::client_id(db.conn()).unwrap();
    drain_once(
        db.conn(),
        cipher,
        relay,
        me,
        SYNC_SCHEMA_VERSION as i32,
        CRSQLITE_ENGINE_VERSION as i32,
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn changes_under_earlier_keys_merge_and_an_unknown_key_is_kept_for_later() {
    let relay = MockRelay::new();
    for (name, key) in [
        ("first", FIRST),
        ("second", SECOND),
        ("unknown", UNKNOWN),
        ("second again", SECOND_AGAIN),
        ("current", CURRENT),
    ] {
        // Its own device, so that it quarantines nothing of the others'.
        let writer = library();
        write(&writer, name);
        let me = state::client_id(writer.conn()).unwrap();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        drain_once(writer.conn(), &only(key), &relay, me, sv, ev)
            .await
            .unwrap();
    }

    let db = library();
    let known = [FIRST, SECOND, SECOND_AGAIN];
    let cipher = only(CURRENT).with_older_keys(keyring(&known));
    let report = sync(&db, &cipher, &relay).await;
    assert_eq!(report.crypto_quarantined, 1);
    for name in ["first", "second", "second again", "current"] {
        assert!(has(&db, name), "{name}");
    }
    assert!(!has(&db, "unknown"));
    assert_eq!(state::pull_watermark(db.conn()).unwrap(), 5);

    // Trying again without the key keeps it, and with the key brings it back.
    let retry = retry_crypto_quarantine(db.conn(), &cipher).unwrap();
    assert_eq!((retry.recovered, retry.still_failing), (0, 1));
    let cipher = only(CURRENT).with_older_keys(keyring(&[FIRST, SECOND, SECOND_AGAIN, UNKNOWN]));
    let retry = retry_crypto_quarantine(db.conn(), &cipher).unwrap();
    assert_eq!((retry.recovered, retry.still_failing), (1, 0));
    assert!(has(&db, "unknown"));
    assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn new_changes_are_sealed_under_the_current_key_only() {
    let relay = MockRelay::new();
    let db = library();
    write(&db, "note");
    let cipher = only(CURRENT).with_older_keys(keyring(&[FIRST, SECOND, UNKNOWN, HIGHER]));
    sync(&db, &cipher, &relay).await;

    let page = relay.pull(0, 10).await.unwrap();
    assert_eq!(page.changes.len(), 1);
    let sent = &page.changes[0];
    let blob = B64.decode(&sent.ciphertext).unwrap();
    let opens = |key| {
        only(key)
            .decrypt(sent.client_id, sent.client_seq, &blob)
            .is_ok()
    };
    assert!(opens(CURRENT));
    for key in [FIRST, SECOND, UNKNOWN, HIGHER] {
        assert!(!opens(key));
    }
}

#[test]
fn a_changed_blob_opens_under_no_key() {
    let me = Uuid::from_u128(1);
    let cipher = only(CURRENT).with_older_keys(keyring(&[FIRST, SECOND, HIGHER]));
    for key in [FIRST, SECOND, HIGHER, CURRENT] {
        let blob = only(key).encrypt(me, 1, b"row").unwrap();
        assert_eq!(cipher.decrypt(me, 1, &blob).unwrap(), b"row");
        assert!(cipher.decrypt(me, 2, &blob).is_err(), "another number");
        for at in [1, 40, blob.len() - 1] {
            let mut changed = blob.clone();
            changed[at] ^= 1;
            assert!(cipher.decrypt(me, 1, &changed).is_err(), "byte {at}");
        }
    }
    // The key of one epoch under the number of another is not that key.
    let wrong_number = only(CURRENT).with_older_keys(keyring(&[(SECOND.0, FIRST.1)]));
    let blob = only(FIRST).encrypt(me, 1, b"row").unwrap();
    assert!(wrong_number.decrypt(me, 1, &blob).is_err());
}

#[tokio::test]
async fn a_recording_under_an_earlier_key_plays() {
    let dir = tempfile::tempdir().unwrap();
    let relay = MockRelay::new();
    let earlier = [FIRST, SECOND, SECOND_AGAIN, SAME_NUMBER, HIGHER];
    let older = keyring(&earlier);
    for (i, (epoch, key)) in earlier.into_iter().chain([CURRENT, UNKNOWN]).enumerate() {
        let part = Uuid::from_u128(100 + i as u128);
        let id = AudioIdentity {
            tenant_id: *TENANT.as_bytes(),
            session_id: [3; 16],
            part_id: *part.as_bytes(),
            epoch,
        };
        let mut blob = Vec::new();
        seal_blob(&key, &id, &b"sound"[..], &mut blob).unwrap();
        let sealed = dir.path().join(format!("{i}.sealed"));
        std::fs::write(&sealed, &blob).unwrap();
        let hash = format!("{i:064x}");
        let size = blob.len() as u64;
        let presigned = relay
            .presign_audio(
                &hash,
                size,
                &part.to_string(),
                &Uuid::from_bytes([3; 16]).to_string(),
            )
            .await
            .unwrap();
        relay
            .put_audio(&presigned.upload_url.unwrap(), &sealed, size)
            .await
            .unwrap();

        let cache = dir.path().join(format!("{i}.wav"));
        let fetched = audio::fetch_blob_to_cache(
            &relay,
            AudioKeys {
                current: &CURRENT.1,
                older: Some(&older),
            },
            &AudioIdentity {
                epoch: CURRENT.0,
                ..id
            },
            &part.to_string(),
            &dir.path().join("tmp"),
            &cache,
            &FetchProgress::default(),
            None,
        )
        .await;
        if key == UNKNOWN.1 {
            assert!(matches!(fetched, Err(SyncError::Crypto(_))), "{fetched:?}");
            assert!(!cache.exists());
        } else {
            assert_eq!(fetched.unwrap(), FetchResult::Fetched);
            assert_eq!(std::fs::read(&cache).unwrap(), b"sound");
        }
    }
}

/// Another device sends a change, sealed under `key`.
async fn sent(relay: &MockRelay, key: (u32, [u8; 32]), name: &str) {
    let writer = library();
    write(&writer, name);
    sync(&writer, &only(key), relay).await;
}

/// The change arrives before the device has its key.
#[tokio::test(flavor = "current_thread")]
async fn an_unreadable_change_comes_back_once_its_key_is_there_and_before_the_next_page() {
    let relay = MockRelay::new();
    let db = library();
    sent(&relay, CURRENT, "early").await;
    assert_eq!(sync(&db, &only(FIRST), &relay).await.crypto_quarantined, 1);
    sent(&relay, CURRENT, "next").await;

    let followed = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    let mut order = Vec::new();
    let report = drain_once_with_progress(
        db.conn(),
        &followed,
        &relay,
        state::client_id(db.conn()).unwrap(),
        SYNC_SCHEMA_VERSION as i32,
        CRSQLITE_ENGINE_VERSION as i32,
        &mut |p| {
            if matches!(p, Progress::Applied(_)) {
                order.push(has(&db, "early"));
            }
        },
    )
    .await
    .unwrap();
    assert_eq!(
        order,
        [true, true],
        "shown at once when it is back, and then the page's one change"
    );
    assert_eq!(report.applied, 2, "so the app shows both");
    assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 0);

    // The same keys help again if the device was without one in between, also in an older app,
    // which only sets changes aside.
    sent(&relay, FIRST, "late").await;
    let report = sync(&db, &only(CURRENT), &relay).await;
    assert_eq!(report.crypto_quarantined, 1);
    sync(&db, &followed, &relay).await;
    assert!(has(&db, "late"));
}

/// The relay lost the change, and this device is the only one that still has it.
#[tokio::test(flavor = "current_thread")]
async fn an_unreadable_change_that_comes_back_is_sent_to_a_restored_relay() {
    let relay = MockRelay::new();
    let db = library();
    sent(&relay, FIRST, "kept").await;
    sent(&relay, CURRENT, "lost").await;
    assert_eq!(sync(&db, &only(FIRST), &relay).await.crypto_quarantined, 1);
    relay.restore_to(1);
    for name in ["new", "newer"] {
        sent(&relay, CURRENT, name).await;
    }

    let followed = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    sync(&db, &followed, &relay).await; // finishes the recovery
    sync(&db, &followed, &relay).await; // sends what it staged
    let other = library();
    sync(&other, &followed, &relay).await;
    for name in ["kept", "lost", "new", "newer"] {
        assert!(has(&other, name), "{name}");
    }
}

/// The relay went back, and this device sent one more change under a key the account doesn't have
/// any more. Without that key it sends the change again under the account's, and the first copy
/// stays unreadable everywhere. If it kept the key, which a sign-in in place doesn't allow, it would
/// take its own copy for delivered, and the others would never get the change (CRYPTO_SPEC §16.9).
#[tokio::test(flavor = "current_thread")]
async fn a_change_sent_under_a_lost_key_goes_out_again_only_from_a_device_without_that_key() {
    const LOST: (u32, [u8; 32]) = UNKNOWN;
    for keeps_it in [false, true] {
        let (relay, db) = (MockRelay::new(), library());
        for name in ["kept", "gone"] {
            write(&db, name);
            sync(&db, &only(FIRST), &relay).await;
        }
        relay.restore_to(1);
        write(&db, "stray");
        // The pull after it shows what the relay lost, and the keys have to be compared first.
        let mut lost = only(LOST).with_older_keys(keyring(&[FIRST]));
        lost.set_checked_earlier();
        assert!(drain(&db, &lost, &relay).await.recovery_waits_for_key());

        let account = || only(CURRENT).with_older_keys(keyring(&[FIRST]));
        let own = if keeps_it {
            only(CURRENT).with_older_keys(keyring(&[FIRST, LOST]))
        } else {
            account()
        };
        sync(&db, &own, &relay).await; // finishes the recovery
        sync(&db, &own, &relay).await; // sends what it staged
        let other = library();
        let unreadable = sync(&other, &account(), &relay).await.crypto_quarantined;
        assert!(has(&other, "kept") && has(&other, "gone"));
        assert_eq!((has(&other, "stray"), unreadable), (!keeps_it, 1));
    }
}

/// Seals the relay's first change, set aside here, again under the current key. Only another try shows it.
async fn make_readable(db: &CrsqlDb, relay: &MockRelay) {
    let change = relay.pull(0, 1).await.unwrap().changes.remove(0);
    let (author, seq) = (change.client_id, change.client_seq);
    let sealed = B64.decode(&change.ciphertext).unwrap();
    let rows = only(UNKNOWN).decrypt(author, seq, &sealed).unwrap();
    let sealed = only(CURRENT).encrypt(author, seq, &rows).unwrap();
    let changed = db.conn().execute(
        "UPDATE _yapstack_crypto_quarantine SET ciphertext=?1 WHERE changeset_seq=1",
        [B64.encode(sealed)],
    );
    assert_eq!(changed.unwrap(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn a_change_no_key_opens_is_tried_once_and_holds_nothing_up() {
    let relay = MockRelay::new();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("library.db");
    let db = set_up(CrsqlDb::open(&file).unwrap());
    sent(&relay, UNKNOWN, "unreadable").await;
    let keys = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    assert_eq!(sync(&db, &keys, &relay).await.crypto_quarantined, 1);
    sent(&relay, CURRENT, "after").await;
    sync(&db, &keys, &relay).await;
    assert!(has(&db, "after"));
    assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 1);

    make_readable(&db, &relay).await;
    drop(db);
    let db = CrsqlDb::open(&file).unwrap();
    sync(&db, &keys, &relay).await;
    assert!(!has(&db, "unreadable"), "tried again with the same keys");
    let more = only(CURRENT).with_older_keys(keyring(&[FIRST, SECOND]));
    sync(&db, &more, &relay).await;
    assert!(has(&db, "unreadable"));
}

#[tokio::test(flavor = "current_thread")]
async fn a_device_with_one_key_tries_nothing_again_by_itself() {
    let relay = MockRelay::new();
    let db = library();
    sent(&relay, UNKNOWN, "unreadable").await;
    sync(&db, &only(CURRENT), &relay).await;
    make_readable(&db, &relay).await;
    sync(&db, &only(CURRENT), &relay).await;
    assert!(!has(&db, "unreadable"));
    assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 1);
}

/// A change that opens and that the library doesn't take, with others before and after it.
#[tokio::test(flavor = "current_thread")]
async fn a_change_that_cant_be_merged_holds_up_no_other_and_is_reported_until_it_merges() {
    let relay = MockRelay::new();
    let db = library();
    for name in ["before", "refused", "after", "also refused", "last"] {
        sent(&relay, CURRENT, name).await;
    }
    sync(&db, &only(FIRST), &relay).await;
    sent(&relay, CURRENT, "next").await;
    db.conn()
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON kv WHEN NEW.id LIKE '%refused' \
             BEGIN SELECT RAISE(ABORT,'not taken'); END;",
        )
        .unwrap();
    let followed = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    for cycle in 0..3 {
        let report = drain(&db, &followed, &relay).await;
        assert!(report.pull_error.is_some(), "cycle {cycle}");
        for name in ["before", "after", "last", "next"] {
            assert!(has(&db, name), "{name}");
        }
        assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 2);
    }

    db.conn().execute_batch("DROP TRIGGER refuse;").unwrap();
    assert_eq!(sync(&db, &followed, &relay).await.applied, 2);
    assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn a_retry_by_hand_tries_the_others_too_and_then_reports_the_failure() {
    let relay = MockRelay::new();
    let db = library();
    for name in ["refused", "after"] {
        sent(&relay, CURRENT, name).await;
    }
    sync(&db, &only(FIRST), &relay).await;
    let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON kv WHEN NEW.id='refused' \
                  BEGIN SELECT RAISE(ABORT,'not taken'); END;";
    db.conn().execute_batch(refuse).unwrap();
    assert!(retry_crypto_quarantine(db.conn(), &only(CURRENT)).is_err());
    assert!(has(&db, "after") && !has(&db, "refused"));
    assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 1);
}

/// While one change can't be merged, a cycle tries that one and not the others.
#[tokio::test(flavor = "current_thread")]
async fn a_lasting_failure_does_not_start_everything_over() {
    let relay = MockRelay::new();
    let db = library();
    sent(&relay, UNKNOWN, "unreadable").await;
    sent(&relay, CURRENT, "refused").await;
    sync(&db, &only(FIRST), &relay).await;
    let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON kv WHEN NEW.id='refused' \
                  BEGIN SELECT RAISE(ABORT,'not taken'); END;";
    db.conn().execute_batch(refuse).unwrap();
    let followed = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    assert!(drain(&db, &followed, &relay).await.pull_error.is_some());
    make_readable(&db, &relay).await;
    assert!(drain(&db, &followed, &relay).await.pull_error.is_some());
    assert!(!has(&db, "unreadable"), "tried again with the same keys");
}

/// Two keys can have one number, after a relay restore.
#[tokio::test(flavor = "current_thread")]
async fn another_key_with_the_same_number_is_another_key() {
    let relay = MockRelay::new();
    let db = library();
    sent(&relay, SECOND_AGAIN, "early").await;
    let with = |second| only(CURRENT).with_older_keys(keyring(&[second]));
    sync(&db, &with(SECOND), &relay).await;
    sync(&db, &with(SECOND), &relay).await;
    assert!(!has(&db, "early"));
    sync(&db, &with(SECOND_AGAIN), &relay).await;
    assert!(has(&db, "early"));
}

/// As often as in a pull, so that the app's own writes get their turn. The clock only moves
/// while the drain sleeps.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn the_retry_pauses_like_a_pull() {
    let relay = MockRelay::new();
    let db = library();
    let writer = library();
    for n in 0..70 {
        write(&writer, &format!("{n}"));
        sync(&writer, &only(CURRENT), &relay).await;
    }
    sync(&db, &only(FIRST), &relay).await;
    let started = tokio::time::Instant::now();
    let followed = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    assert_eq!(sync(&db, &followed, &relay).await.applied, 70);
    assert_eq!(started.elapsed(), std::time::Duration::from_millis(40));
}

/// Each change would wait for the lock as long as the first one.
#[tokio::test(flavor = "current_thread")]
async fn a_locked_library_ends_the_retry_until_the_next_cycle() {
    let relay = MockRelay::new();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("library.db");
    let db = set_up(CrsqlDb::open(&file).unwrap());
    for n in 0..40 {
        sent(&relay, CURRENT, &format!("{n}")).await;
    }
    sync(&db, &only(FIRST), &relay).await;
    let wait = std::time::Duration::from_millis(100);
    db.conn().busy_timeout(wait).unwrap();
    let other = CrsqlDb::open(&file).unwrap();
    other.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = std::time::Instant::now();
    let followed = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    drain(&db, &followed, &relay).await;
    assert!(started.elapsed() < wait * 20);
    other.conn().execute_batch("ROLLBACK").unwrap();
    assert_eq!(sync(&db, &followed, &relay).await.applied, 40);
}

/// Stops the drain in its `pause`th pause, as if the app was killed there.
async fn killed_in_pause(db: &CrsqlDb, cipher: &ChangesetCipher, relay: &MockRelay, pause: u64) {
    let until = std::time::Duration::from_millis(20 * pause - 10);
    let stopped = tokio::time::timeout(until, drain(db, cipher, relay)).await;
    assert!(stopped.is_err(), "it ended before pause {pause}");
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_retry_that_was_killed_goes_on_where_it_last_paused() {
    let relay = MockRelay::new();
    let db = library();
    sent(&relay, UNKNOWN, "unreadable").await;
    for n in 0..40 {
        sent(&relay, CURRENT, &format!("{n}")).await;
    }
    sync(&db, &only(FIRST), &relay).await;
    let followed = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    killed_in_pause(&db, &followed, &relay, 1).await;
    make_readable(&db, &relay).await;
    assert_eq!(sync(&db, &followed, &relay).await.applied, 8);
    assert!(!has(&db, "unreadable"), "it started from the beginning");
}

/// The rows a retry took out leave their numbers to the next ones set aside.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_number_used_again_does_not_count_as_tried() {
    let followed = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    for cycle_in_between in [false, true] {
        // Killed after the last merge, before the position was saved again.
        let relay = MockRelay::new();
        let db = library();
        for n in 0..32 {
            sent(&relay, CURRENT, &format!("{n}")).await;
        }
        sync(&db, &only(FIRST), &relay).await;
        killed_in_pause(&db, &followed, &relay, 1).await;
        assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 0);
        if cycle_in_between {
            sync(&db, &followed, &relay).await;
        }
        sent(&relay, FIRST, "late").await;
        sync(&db, &only(CURRENT), &relay).await;
        assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 1);
        sync(&db, &followed, &relay).await;
        assert!(has(&db, "late"), "{cycle_in_between}");
    }

    // Taken out by hand.
    let relay = MockRelay::new();
    let db = library();
    sent(&relay, UNKNOWN, "by hand").await;
    sync(&db, &followed, &relay).await;
    sync(&db, &followed, &relay).await;
    let report = retry_crypto_quarantine(db.conn(), &only(UNKNOWN)).unwrap();
    assert_eq!(report.recovered, 1);
    sync(&db, &followed, &relay).await;
    sent(&relay, FIRST, "late").await;
    sync(&db, &only(CURRENT), &relay).await;
    sync(&db, &followed, &relay).await;
    assert!(has(&db, "late"));
}

/// The relay and the writer were both restored, so another change gets the same number and the
/// same place. Both were set aside.
#[tokio::test(flavor = "current_thread")]
async fn two_changes_in_one_place_both_come_back() {
    let relay = MockRelay::new();
    let db = library();
    state::ensure_meta_table(db.conn()).unwrap();
    for name in ["before the restore", "after it"] {
        relay.restore_to(0);
        state::set_pull_watermark(db.conn(), 0).unwrap();
        let writer = library();
        write(&writer, name);
        let (author, schema) = (Uuid::from_u128(5), SYNC_SCHEMA_VERSION as i32);
        let engine = CRSQLITE_ENGINE_VERSION as i32;
        let sealed = only(CURRENT);
        drain_once(writer.conn(), &sealed, &relay, author, schema, engine)
            .await
            .unwrap();
        assert_eq!(relay.stored_pairs(), [(author, 1)]);
        sync(&db, &only(FIRST), &relay).await;
    }
    assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 2);
    let followed = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    sync(&db, &followed, &relay).await;
    assert!(has(&db, "before the restore") && has(&db, "after it"));
}

/// Changes that alpha.15 set aside are kept, and others can join them in the same place.
#[tokio::test(flavor = "current_thread")]
async fn what_an_older_app_set_aside_is_kept() {
    let relay = MockRelay::new();
    let db = library();
    sent(&relay, CURRENT, "early").await;
    sync(&db, &only(FIRST), &relay).await;
    db.conn()
        .execute_batch(
            "ALTER TABLE _yapstack_crypto_quarantine RENAME TO now;
             CREATE TABLE _yapstack_crypto_quarantine (id INTEGER PRIMARY KEY, \
                 changeset_seq INTEGER NOT NULL, author_client_id TEXT NOT NULL, \
                 client_seq INTEGER NOT NULL, ciphertext TEXT NOT NULL, \
                 schema_version INTEGER NOT NULL, engine_version INTEGER NOT NULL, \
                 detail TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT (datetime('now')), \
                 UNIQUE (changeset_seq, author_client_id, client_seq));
             INSERT INTO _yapstack_crypto_quarantine SELECT * FROM now;
             UPDATE _yapstack_crypto_quarantine SET id = 7;
             DROP TABLE now;",
        )
        .unwrap();
    assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 1);
    let id: i64 = db
        .conn()
        .query_row("SELECT id FROM _yapstack_crypto_quarantine", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(id, 7, "the retry remembers rows by it");
    db.conn()
        .execute_batch(
            "INSERT INTO _yapstack_crypto_quarantine (changeset_seq, author_client_id, \
                 client_seq, ciphertext, schema_version, engine_version, detail) \
             SELECT changeset_seq, author_client_id, client_seq, 'other', 1, 1, '' \
             FROM _yapstack_crypto_quarantine;",
        )
        .unwrap();
    let followed = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    sync(&db, &followed, &relay).await;
    assert!(has(&db, "early"));
}
