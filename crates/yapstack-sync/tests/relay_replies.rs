// SPDX-License-Identifier: AGPL-3.0-only
//! A relay whose replies don't match what was asked: nothing from them is stored, the user is
//! told, and sync carries on once the relay answers properly.

use async_trait::async_trait;
use std::sync::Mutex;
use uuid::Uuid;
use yapstack_common::sync::{CompletenessResponse, PullResponse, PushRequest, PushResponse};
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::outbox::{self, DrainReport};
use yapstack_sync::transport::{MockRelay, SyncTransport};
use yapstack_sync::{state, CrsqlDb, SyncError, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};

type Spoil<T> = Mutex<Option<fn(&mut T)>>;

/// What is wrong with a reply, and how to make it so.
type Wrong<T> = (&'static str, fn(&mut T));

/// A [`MockRelay`] that can spoil its replies on the way out.
#[derive(Default)]
struct Relay {
    inner: MockRelay,
    push: Spoil<PushResponse>,
    pull: Spoil<PullResponse>,
}

#[async_trait]
impl SyncTransport for Relay {
    async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
        let mut reply = self.inner.push(req).await?;
        if let Some(spoil) = *self.push.lock().unwrap() {
            spoil(&mut reply);
        }
        Ok(reply)
    }
    async fn pull(&self, since: i64, limit: i64) -> Result<PullResponse, SyncError> {
        let mut reply = self.inner.pull(since, limit).await?;
        if let Some(spoil) = *self.pull.lock().unwrap() {
            spoil(&mut reply);
        }
        Ok(reply)
    }
    async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
        self.inner.completeness().await
    }
}

fn library() -> CrsqlDb {
    let db = CrsqlDb::open_in_memory().unwrap();
    db.conn()
        .execute_batch(
            "CREATE TABLE notes(id TEXT NOT NULL PRIMARY KEY, body TEXT NOT NULL DEFAULT '');\
             SELECT crsql_as_crr('notes');",
        )
        .unwrap();
    db
}

fn write(db: &CrsqlDb, id: &str) {
    db.conn()
        .execute("INSERT INTO notes(id) VALUES (?1)", [id])
        .unwrap();
}

fn notes(db: &CrsqlDb) -> i64 {
    db.conn()
        .query_row("SELECT count(*) FROM notes", [], |r| r.get(0))
        .unwrap()
}

async fn sync(db: &CrsqlDb, relay: &Relay, device: u128) -> DrainReport {
    let cipher = ChangesetCipher::new(
        [7; 32],
        0,
        Uuid::from_u128(99),
        SYNC_SCHEMA_VERSION,
        CRSQLITE_ENGINE_VERSION,
    );
    outbox::drain_once(
        db.conn(),
        &cipher,
        relay,
        Uuid::from_u128(device),
        SYNC_SCHEMA_VERSION as i32,
        CRSQLITE_ENGINE_VERSION as i32,
    )
    .await
    .unwrap()
}

/// Two entries, so that a reply can mix them up.
async fn two_to_push(relay: &Relay) -> CrsqlDb {
    let db = library();
    let spoiled = relay.push.lock().unwrap().take();
    *relay.push.lock().unwrap() = Some(|r| r.acks.clear());
    write(&db, "1");
    sync(&db, relay, 1).await;
    write(&db, "2");
    sync(&db, relay, 1).await;
    *relay.push.lock().unwrap() = spoiled;
    assert_eq!(outbox::pending(db.conn()).unwrap().entries, 2);
    db
}

#[tokio::test]
async fn acks_that_do_not_match_what_was_sent_are_refused() {
    let wrong: [Wrong<PushResponse>; 7] = [
        ("none", |r| r.acks.clear()),
        ("one missing", |r| r.acks.truncate(1)),
        ("one twice", |r| r.acks[1] = r.acks[0]),
        ("never sent", |r| r.acks[1].client_seq = 77),
        ("another device's", |r| {
            r.acks[1].client_id = Uuid::from_u128(2)
        }),
        ("two at one number", |r| {
            r.acks[1].changeset_seq = r.acks[0].changeset_seq
        }),
        ("past the newest", |r| r.acks[1].changeset_seq = 1_000),
    ];
    for (name, spoil) in wrong {
        let relay = Relay::default();
        let db = two_to_push(&relay).await;
        *relay.push.lock().unwrap() = Some(spoil);
        let report = sync(&db, &relay, 1).await;
        assert!(
            matches!(report.push_error, Some(SyncError::BadReply(_))),
            "{name}: {:?}",
            report.push_error
        );
        assert_eq!(
            outbox::pending(db.conn()).unwrap().entries,
            2,
            "{name}: nothing counts as sent"
        );

        *relay.push.lock().unwrap() = None;
        let report = sync(&db, &relay, 1).await;
        assert!(report.first_transport_error().is_none(), "{report:?}");
        assert_eq!(outbox::pending(db.conn()).unwrap().entries, 0, "{name}");
    }
}

#[tokio::test]
async fn pages_that_skip_or_reorder_changes_are_refused() {
    let wrong: [Wrong<PullResponse>; 7] = [
        ("first missing", |r| drop(r.changes.remove(0))),
        ("middle missing", |r| drop(r.changes.remove(1))),
        ("reordered", |r| r.changes.swap(0, 1)),
        ("repeated", |r| r.changes[1] = r.changes[0].clone()),
        ("cursor past the last", |r| r.next_seq += 1),
        ("cursor before the last", |r| r.next_seq -= 1),
        ("more, but none sent", |r| {
            r.changes.clear();
            r.has_more = true;
        }),
    ];
    for (name, spoil) in wrong {
        let relay = Relay::default();
        let author = library();
        for id in ["1", "2", "3"] {
            write(&author, id);
            sync(&author, &relay, 1).await;
        }
        let db = library();
        *relay.pull.lock().unwrap() = Some(spoil);
        let report = sync(&db, &relay, 2).await;
        assert!(
            matches!(report.pull_error, Some(SyncError::BadReply(_))),
            "{name}: {:?}",
            report.pull_error
        );
        assert_eq!(notes(&db), 0, "{name}");
        assert_eq!(state::pull_watermark(db.conn()).unwrap(), 0, "{name}");

        *relay.pull.lock().unwrap() = None;
        let report = sync(&db, &relay, 2).await;
        assert!(report.first_transport_error().is_none(), "{report:?}");
        assert_eq!(notes(&db), 3, "{name}");
    }
}
