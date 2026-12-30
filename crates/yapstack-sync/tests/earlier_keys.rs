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
use yapstack_sync::outbox::{crypto_quarantine_pending, drain_once, retry_crypto_quarantine};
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
    let db = CrsqlDb::open_in_memory().unwrap();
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

async fn sync(
    db: &CrsqlDb,
    cipher: &ChangesetCipher,
    relay: &MockRelay,
) -> yapstack_sync::outbox::DrainReport {
    let me = state::client_id(db.conn()).unwrap();
    let report = drain_once(
        db.conn(),
        cipher,
        relay,
        me,
        SYNC_SCHEMA_VERSION as i32,
        CRSQLITE_ENGINE_VERSION as i32,
    )
    .await
    .unwrap();
    assert!(report.push_error.is_none() && report.pull_error.is_none());
    report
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
    let older = keyring(&[FIRST, SECOND, SECOND_AGAIN]);
    for (i, (epoch, key)) in [FIRST, SECOND, SECOND_AGAIN, CURRENT, UNKNOWN]
        .into_iter()
        .enumerate()
    {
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

/// A change arrives before the device has the key it was sealed under.
#[tokio::test]
async fn an_unreadable_change_comes_back_by_itself_once_its_key_is_there() {
    let relay = MockRelay::new();
    let writer = library();
    write(&writer, "early");
    sync(
        &writer,
        &only(CURRENT).with_older_keys(keyring(&[FIRST])),
        &relay,
    )
    .await;

    let db = library();
    let report = sync(&db, &only(FIRST), &relay).await;
    assert_eq!(report.crypto_quarantined, 1);
    let report = sync(&db, &only(FIRST), &relay).await;
    assert_eq!(report.applied, 0);
    assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 1);

    let followed = only(CURRENT).with_older_keys(keyring(&[FIRST]));
    let report = sync(&db, &followed, &relay).await;
    assert_eq!(report.applied, 1, "so the app shows it");
    assert!(has(&db, "early"));
    assert_eq!(crypto_quarantine_pending(db.conn()).unwrap(), 0);

    // The same keys help again if the device was without one in between.
    let old_writer = library();
    write(&old_writer, "late");
    sync(&old_writer, &only(FIRST), &relay).await;
    let report = sync(&db, &only(CURRENT), &relay).await;
    assert_eq!(report.crypto_quarantined, 1);
    sync(&db, &followed, &relay).await;
    assert!(has(&db, "late"));
}
