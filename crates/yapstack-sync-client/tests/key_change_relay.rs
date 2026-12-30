// SPDX-License-Identifier: AGPL-3.0-only
//! Devices and a real relay while the account's key really changes (CRYPTO_SPEC §16).
//!
//! A computer here is the shared client and the sync engine with a library of its own, put
//! together as the apps' sync loop will do it. A test client changes the key, because no app
//! can. How to run it is in docs/DEVELOPMENT.md; without a relay nothing here runs.

use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use tempfile::TempDir;
use uuid::Uuid;
use yapstack_common::sync::{KEY_EPOCH_HEADER, SYNC_CAPABILITY_HEADER};
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::outbox::{self, DrainReport};
use yapstack_sync::transport::{HttpTransport, SyncTransport};
use yapstack_sync::{CrsqlDb, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};
use yapstack_sync_client::cache::cred_cache;
use yapstack_sync_client::key_follow::{FollowError, Followed};
use yapstack_sync_client::renewal::RenewalHost;
use yapstack_sync_client::saved_list::{
    follow_with_saved_lists, persist_account_anchor, reanchor_following, save_followed_list,
};
use yapstack_sync_client::secrets::{SecretStore, SessionStore};
use yapstack_sync_client::session_file::*;
use yapstack_sync_client::sign_in::{change_password, login_begin, login_finish, recover};
use yapstack_sync_client::status::expire_session_terminally;
use yapstack_sync_client::test_support::proxy::{At, Proxy};
use yapstack_sync_client::test_support::test_device::TestDevice;
use yapstack_sync_client::test_support::MemoryStore;
use yapstack_sync_client::types::Session;
use yapstack_sync_client::B64;

const PASSWORD: &str = "correct horse battery staple";
const SOON: Duration = Duration::from_secs(20);

struct Store(KeychainSessionKeyStore<MemoryStore>, PathBuf);

impl SecretStore for Store {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        self.0 .0.get(account)
    }
    fn set(&self, account: &str, value: &str) -> Result<(), String> {
        self.0 .0.set(account, value)
    }
    fn delete(&self, account: &str, reason: &str) -> Result<(), String> {
        self.0 .0.delete(account, reason)
    }
}

impl SessionStore for Store {
    fn load_session_from_store(&self) -> Result<Option<Session>, String> {
        load_session_wrapped(&self.0, &self.1)
    }
    fn store_session_to_store(&self, s: &Session) -> Result<(), String> {
        store_session_wrapped(&self.0, &self.1, s)
    }
    fn store_session_to_store_locked(&self, s: &Session) -> Result<(), String> {
        store_session_wrapped_locked(&self.0, &self.1, s)
    }
    fn clear_session_from_store(&self) -> Result<(), String> {
        clear_session_wrapped(&self.0, &self.1)
    }
    fn log_session_boot_trace(&self, _read_error: bool) {}
}

struct Computer {
    store: Store,
    db: CrsqlDb,
    proxy: Proxy,
    _dir: TempDir,
}

impl Computer {
    /// Signed in as `session`, behind a proxy of its own.
    fn new(session: &Session) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = CrsqlDb::open(dir.path().join("library.db")).unwrap();
        db.conn()
            .execute_batch(
                "CREATE TABLE notes(id TEXT NOT NULL PRIMARY KEY, body TEXT NOT NULL DEFAULT '');\
                 SELECT crsql_as_crr('notes');",
            )
            .unwrap();
        let proxy = Proxy::start(&session.server_url).unwrap();
        // The transport says neither yet.
        proxy.set_header(SYNC_CAPABILITY_HEADER, "2");
        let key = KeychainSessionKeyStore(MemoryStore::default());
        let store = Store(key, dir.path().join(SESSION_ENC_FILENAME));
        let mut session = session.clone();
        session.server_url.clone_from(&proxy.url);
        store.store_session_to_store(&session).unwrap();
        persist_account_anchor(&store, &session).unwrap();
        Self {
            store,
            db,
            proxy,
            _dir: dir,
        }
    }

    fn session(&self) -> Session {
        self.store.load_session_from_store().unwrap().unwrap()
    }

    fn write(&self, body: &str) {
        self.db
            .conn()
            .execute(
                "INSERT INTO notes VALUES (?1, ?2)",
                [Uuid::new_v4().to_string().as_str(), body],
            )
            .unwrap();
    }

    fn notes(&self) -> Vec<String> {
        let mut query = self
            .db
            .conn()
            .prepare("SELECT body FROM notes ORDER BY body")
            .unwrap();
        let rows = query.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn waiting_to_be_sent(&self) -> u64 {
        outbox::pending(self.db.conn()).unwrap().entries
    }

    async fn follow(&self) -> Result<Followed, FollowError> {
        // The cache is one for each process, and here every computer is in the same one.
        *cred_cache().write().unwrap() = Default::default();
        let mut followed = follow_with_saved_lists(&self.store).await?;
        if let Followed::Current(s, list) | Followed::Changed(s, list) = &mut followed {
            save_followed_list(&self.store, s, list).unwrap();
        }
        Ok(followed)
    }

    /// Push and pull with the keys it has now. Only [`Self::cycle`] checks what was sent: where
    /// a test calls this itself, the push fails, there is nothing to send, or no key has changed.
    async fn exchange(&self) -> DrainReport {
        let s = self.session();
        self.exchange_as(s.epoch).await
    }

    /// The same, and the relay is told `epoch`.
    async fn exchange_as(&self, epoch: u32) -> DrainReport {
        let s = self.session();
        let cipher = current_key_only(&s).with_older_keys(s.keyring().unwrap());
        self.exchange_with(cipher, epoch).await
    }

    async fn exchange_with(&self, cipher: ChangesetCipher, epoch: u32) -> DrainReport {
        let s = self.session();
        self.proxy.set_header(KEY_EPOCH_HEADER, &epoch.to_string());
        outbox::drain_once(
            self.db.conn(),
            &cipher,
            &HttpTransport::new(&s.server_url, &s.bearer),
            s.client_id,
            SYNC_SCHEMA_VERSION as i32,
            CRSQLITE_ENGINE_VERSION as i32,
        )
        .await
        .unwrap()
    }

    /// One cycle of the sync loop. Returns whether the key changed.
    async fn cycle(&self) -> bool {
        let followed = self.follow().await.unwrap_or_else(|e| panic!("{e:?}"));
        let changed = matches!(followed, Followed::Changed(..));
        let before = self.relay().completeness().await.unwrap();
        let report = self
            .exchange_with(followed.cipher().unwrap(), self.session().epoch)
            .await;
        assert!(report.first_transport_error().is_none(), "{report:?}");
        self.sent_under_its_key_alone(before.max_changeset_seq)
            .await;
        changed
    }

    fn relay(&self) -> HttpTransport {
        let s = self.session();
        HttpTransport::new(&s.server_url, &s.bearer)
    }

    /// What the relay got since `seq` opens without any earlier key. The computers hold them all,
    /// so none of them would notice.
    async fn sent_under_its_key_alone(&self, mut seq: i64) {
        let cipher = current_key_only(&self.session());
        loop {
            let page = self.relay().pull(seq, 100).await.unwrap();
            for c in &page.changes {
                let sealed = B64.decode(&c.ciphertext).unwrap();
                let opened = cipher.decrypt(c.client_id, c.client_seq, &sealed);
                assert!(opened.is_ok(), "{} isn't under the new key", c.client_seq);
                seq = c.changeset_seq;
            }
            if !page.has_more {
                return;
            }
        }
    }

    fn unreadable(&self) -> u64 {
        outbox::crypto_quarantine_pending(self.db.conn()).unwrap()
    }

    /// Its key and every earlier one, newest first.
    fn epochs(&self) -> Vec<u32> {
        let s = self.session();
        let earlier = s.keyring().unwrap();
        let earlier = earlier.newest_first().map(|(epoch, _)| epoch);
        std::iter::once(s.epoch).chain(earlier).collect()
    }
}

fn current_key_only(s: &Session) -> ChangesetCipher {
    ChangesetCipher::new(
        s.vault_key().unwrap(),
        s.epoch,
        s.tenant_id,
        SYNC_SCHEMA_VERSION,
        CRSQLITE_ENGINE_VERSION,
    )
}

fn same_key(a: &Session, b: &Session) -> bool {
    (a.epoch, &a.vault_key_b64) == (b.epoch, &b.vault_key_b64)
}

/// An account with a test client that changes the key, and computers that follow.
struct Account {
    client: TestDevice,
    email: String,
    _alone: tokio::sync::MutexGuard<'static, ()>,
}

impl Account {
    async fn new() -> Self {
        static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let alone = ALONE.lock().await;
        let url = std::env::var("YAPSTACK_E2E_RELAY").expect("YAPSTACK_E2E_RELAY");
        let email = format!("key-change-{}@example.com", Uuid::new_v4());
        Self {
            client: TestDevice::sign_up(&url, &email, PASSWORD).await.unwrap(),
            email,
            _alone: alone,
        }
    }

    async fn computer(&mut self) -> Computer {
        let url = self.client.session.server_url.clone();
        let device = TestDevice::sign_in(&url, &self.email, PASSWORD)
            .await
            .unwrap();
        self.client.approve(&device.session).await.unwrap();
        let computer = Computer::new(&device.session);
        // As the app does after the approval, which moved the list on.
        computer.cycle().await;
        computer
    }
}

fn is_current(followed: Result<Followed, FollowError>) -> bool {
    matches!(followed, Ok(Followed::Current(..)))
}

#[tokio::test]
#[ignore = "needs a relay"]
async fn two_computers_go_on_through_two_changes() {
    let mut account = Account::new().await;
    let (a, b) = (account.computer().await, account.computer().await);
    a.write("before");
    a.cycle().await;
    b.cycle().await;
    for round in ["after one", "after two"] {
        account.client.change_key().await.unwrap();
        a.write(round);
        assert!(a.cycle().await && b.cycle().await, "both follow");
        assert!(is_current(a.follow().await));
        assert_eq!(a.notes(), b.notes());
        assert!(b.notes().contains(&round.to_string()));
    }
    for computer in [&a, &b] {
        assert!(same_key(&computer.session(), &account.client.session));
        assert_eq!(computer.epochs(), [2, 1, 0]);
    }

    // One that joins now reads what was sealed under every key.
    let c = account.computer().await;
    assert_eq!(c.notes(), ["after one", "after two", "before"]);
}

#[tokio::test]
#[ignore = "needs a relay"]
async fn unsent_notes_survive_three_changes_while_away() {
    let mut account = Account::new().await;
    let (a, b) = (account.computer().await, account.computer().await);
    // Sealed already when the relay goes out of reach.
    b.write("unsent");
    b.proxy.lose("POST /sync/push", At::Request);
    assert!(b.exchange().await.push_error.is_some());
    assert_eq!(b.waiting_to_be_sent(), 1);

    for _ in 0..3 {
        account.client.change_key().await.unwrap();
        a.write("meanwhile");
        a.cycle().await;
    }
    b.write("written while away");
    assert!(b.cycle().await);
    assert_eq!(b.waiting_to_be_sent(), 0);
    a.cycle().await;
    b.cycle().await;
    assert_eq!(a.notes(), b.notes());
    assert_eq!(a.notes().len(), 5);
    assert_eq!(b.epochs(), [3, 2, 1, 0]);
}

#[tokio::test]
#[ignore = "needs a relay"]
async fn a_push_that_arrived_without_an_answer_is_harmless() {
    let mut account = Account::new().await;
    let (a, b) = (account.computer().await, account.computer().await);
    b.write("sent twice");
    b.proxy.lose("POST /sync/push", At::Answer);
    assert!(b.exchange().await.push_error.is_some());
    assert_eq!(b.waiting_to_be_sent(), 1);
    account.client.change_key().await.unwrap();
    assert!(b.cycle().await);
    assert_eq!(b.waiting_to_be_sent(), 0);
    a.cycle().await;
    assert_eq!(
        (a.notes(), b.notes()),
        (b.notes(), vec!["sent twice".into()])
    );
}

#[tokio::test]
#[ignore = "needs a relay"]
async fn a_change_between_the_check_and_the_push_sends_nothing_under_the_old_key() {
    let mut account = Account::new().await;
    let (a, b) = (account.computer().await, account.computer().await);
    assert!(is_current(b.follow().await));
    account.client.change_key().await.unwrap();
    b.write("late");
    let report = b.exchange().await;
    assert!(report.push_error.is_some(), "{report:?}");
    assert_eq!(b.waiting_to_be_sent(), 1, "it is kept");
    a.cycle().await;
    assert!(a.notes().is_empty(), "nothing arrived");
    assert!(b.cycle().await);
    a.cycle().await;
    assert_eq!(a.notes(), ["late"]);
}

#[tokio::test]
#[ignore = "needs a relay"]
async fn a_change_while_the_answer_about_one_is_on_its_way_is_followed_next() {
    let mut account = Account::new().await;
    let b = account.computer().await;
    account.client.change_key().await.unwrap();
    let held = b.proxy.hold("GET /account/keys", At::Answer);
    let client = &mut account.client;
    let (followed, ()) = tokio::join!(b.follow(), async move {
        tokio::task::spawn_blocking(move || {
            held.wait(SOON).unwrap();
            held
        })
        .await
        .map(|held| async move {
            client.change_key().await.unwrap();
            drop(held);
        })
        .unwrap()
        .await;
    });
    assert!(matches!(followed, Ok(Followed::Changed(..))));
    assert_eq!(b.epochs(), [1, 0]);
    assert!(b.cycle().await);
    assert_eq!(b.epochs(), [2, 1, 0]);
}

#[tokio::test]
#[ignore = "needs a relay"]
async fn a_removed_computer_gets_no_new_key() {
    let mut account = Account::new().await;
    let (a, gone) = (account.computer().await, account.computer().await);
    let before = gone.session();
    account.client.remove(before.client_id).await.unwrap();
    account.client.change_key().await.unwrap();
    a.write("not for the removed one");
    assert!(a.cycle().await);
    let refused = gone.follow().await.err().unwrap();
    assert!(
        matches!(refused, FollowError::Unauthorized | FollowError::NotAllowed),
        "{refused:?}"
    );
    let report = gone.exchange().await;
    assert!(report.pull_error.is_some(), "{report:?}");
    assert!(gone.notes().is_empty());
    assert!(same_key(&gone.session(), &before));
}

/// The list a change comes with may not bring back a device this computer saw removed.
#[tokio::test]
#[ignore = "needs a relay"]
async fn a_change_that_brings_back_a_removed_device_is_refused() {
    let mut account = Account::new().await;
    let (a, back) = (account.computer().await, account.computer().await);
    a.cycle().await;
    let gone = back.session();
    account.client.remove(gone.client_id).await.unwrap();
    a.cycle().await;
    // Approved again, with the key it had, while the computer is away.
    let again = TestDevice::sign_in_again(&gone, PASSWORD).await.unwrap();
    account.client.approve(&again.session).await.unwrap();
    let before = a.session();
    account.client.change_key().await.unwrap();
    assert_eq!(
        a.follow().await.err(),
        Some(FollowError::Refused(
            yapstack_crypto::rotation::RotationError::BringsBackRemoved
        ))
    );
    assert!(same_key(&a.session(), &before));
}

#[tokio::test]
#[ignore = "needs a relay"]
async fn a_computer_that_cant_follow_holds_the_change_up_and_loses_nothing() {
    let mut account = Account::new().await;
    let (a, old) = (account.computer().await, account.computer().await);
    old.proxy.set_header(SYNC_CAPABILITY_HEADER, "1");
    old.exchange().await;
    let refused = account.client.change_key().await.unwrap_err();
    assert!(refused.contains("sync_capability_blocked"), "{refused}");
    old.write("still in sync");
    old.exchange().await;
    a.cycle().await;
    assert_eq!(a.notes(), ["still in sync"]);
    assert_eq!(a.epochs(), [0]);

    // Updated: its next pull says so.
    old.proxy.set_header(SYNC_CAPABILITY_HEADER, "2");
    old.exchange().await;
    account.client.change_key().await.unwrap();
    assert!(a.cycle().await);
}

/// The key changes during a first download, so newer notes arrive before their key.
#[tokio::test]
#[ignore = "needs a relay"]
async fn notes_that_arrive_before_their_key_come_back_by_themselves() {
    let mut account = Account::new().await;
    let a = account.computer().await;
    for n in 0..3 {
        a.write(&format!("before {n}"));
        a.cycle().await;
    }
    let url = account.client.session.server_url.clone();
    let device = TestDevice::sign_in(&url, &account.email, PASSWORD)
        .await
        .unwrap();
    account.client.approve(&device.session).await.unwrap();
    let new = Computer::new(&device.session);

    let held = new.proxy.hold("GET /sync/pull", At::Request);
    let client = &mut account.client;
    let (report, ()) = tokio::join!(new.exchange(), async {
        let held = tokio::task::spawn_blocking(move || {
            held.wait(SOON).unwrap();
            held
        })
        .await
        .unwrap();
        client.change_key().await.unwrap();
        for n in 0..2 {
            a.write(&format!("after {n}"));
            a.cycle().await;
        }
        drop(held);
    });
    assert_eq!(report.crypto_quarantined, 2, "{report:?}");
    assert_eq!((new.notes().len(), new.unreadable()), (3, 2));

    assert!(new.cycle().await);
    assert_eq!((new.notes(), new.unreadable()), (a.notes(), 0));
}

/// A sign-in runs out after 30 days without the app. Here it ends as the app ends it then.
#[tokio::test]
#[ignore = "needs a relay"]
async fn unsent_notes_survive_a_sign_in_that_ran_out_and_two_changes() {
    let mut account = Account::new().await;
    let (a, b) = (account.computer().await, account.computer().await);
    b.write("unsent");
    b.proxy.lose("POST /sync/push", At::Request);
    assert!(b.exchange().await.push_error.is_some());
    *cred_cache().write().unwrap() = Default::default();
    expire_session_terminally(&b.store);
    assert!(b.session().refresh_token.is_none());

    for _ in 0..2 {
        account.client.change_key().await.unwrap();
        a.write("meanwhile");
        a.cycle().await;
    }
    assert_eq!(b.follow().await.err(), Some(FollowError::Unauthorized));
    b.write("written before signing in");

    // Still approved, so it needs no other device.
    let again = TestDevice::sign_in_again(&b.session(), PASSWORD)
        .await
        .unwrap();
    b.store.store_session_to_store(&again.session).unwrap();
    assert_eq!(b.epochs(), [2, 1, 0]);
    assert!(!b.cycle().await, "the sign-in brought the key");
    assert_eq!(b.waiting_to_be_sent(), 0);
    a.cycle().await;
    b.cycle().await;
    assert_eq!(a.notes(), b.notes());
    assert_eq!(a.notes().len(), 4);
}

impl Computer {
    /// Signed in again over the sign-in it has, as the app does it.
    async fn sign_in_in_place(&self, email: &str, password: &str) -> Result<Session, String> {
        *cred_cache().write().unwrap() = Default::default();
        login_begin(&self.store, self.proxy.url.clone(), email.into()).await?;
        login_finish(&self.store, || "computer".into(), password.into(), || ()).await
    }

    fn renewal(&self) -> RenewalHost<&Store, impl Fn(&Session, &str)> {
        *cred_cache().write().unwrap() = Default::default();
        RenewalHost {
            store: &self.store,
            timeout: SOON,
            on_refused: |_: &Session, why: &str| panic!("{why}"),
        }
    }
}

/// A relay was restored, and another computer that accepted that has changed the key since. This
/// one slept on a key the restored relay never had. The password sign-in in place takes the new
/// key, because the new keyring has this one's, whatever their numbers are.
#[tokio::test]
#[ignore = "needs a relay"]
async fn a_computer_on_a_lost_key_goes_on_after_a_sign_in_in_place() {
    const LOST: [u8; 32] = [0x55; 32];
    for lost_number in [5, 4] {
        let mut account = Account::new().await;
        let (a, b) = (account.computer().await, account.computer().await);
        for n in 0..3 {
            account.client.change_key().await.unwrap();
            a.write(&format!("before {n}"));
            a.cycle().await;
            b.cycle().await;
        }

        let mut lost = b.session();
        let mut keyring = lost.keyring().unwrap();
        keyring.add(3, &lost.vault_key().unwrap());
        lost.set_keyring(&keyring);
        (lost.vault_key_b64, lost.epoch) = (B64.encode(LOST), lost_number);
        b.store.store_session_to_store(&lost).unwrap();
        persist_account_anchor(&b.store, &lost).unwrap();
        // One note reached the relay under the lost key, and one is still to be sent.
        b.write("sent under the lost key");
        let sent = b.exchange_as(3).await;
        assert!(sent.push_error.is_none(), "{sent:?}");
        b.write("unsent");
        b.proxy.lose("POST /sync/push", At::Request);
        assert!(b.exchange_as(3).await.push_error.is_some());
        a.cycle().await;
        assert_eq!(a.unreadable(), 1);

        // Without proof it stays as it is.
        account.client.change_key().await.unwrap();
        assert!(matches!(
            b.follow().await.err(),
            Some(FollowError::RelayWentBack { .. } | FollowError::Refused(_))
        ));
        let before = b.session();
        let refused = b.sign_in_in_place(&account.email, PASSWORD).await.err();
        assert_eq!(
            refused.as_deref(),
            Some(yapstack_sync_client::saved_list::OTHER_KEY_IN_PLACE)
        );
        assert!(same_key(&b.session(), &before) && b.epochs() == [lost_number, 3, 2, 1, 0]);

        // The next change puts the lost key in the keyring, as an accepted restore will.
        let client = &mut account.client.session;
        let mut keyring = client.keyring().unwrap();
        keyring.add(lost_number, &LOST);
        client.set_keyring(&keyring);
        client.epoch = 4;
        account.client.change_key().await.unwrap();
        let served = account.client.session.epoch;
        assert_eq!(served, 5);
        let signed_in = b.sign_in_in_place(&account.email, PASSWORD).await.unwrap();
        assert!(same_key(&signed_in, &account.client.session));
        assert!(same_key(&b.session(), &account.client.session));

        a.cycle().await;
        assert!(!b.cycle().await, "the sign-in brought the key");
        assert_eq!((b.waiting_to_be_sent(), b.unreadable()), (0, 0));
        a.cycle().await;
        assert_eq!((a.notes(), a.unreadable()), (b.notes(), 0));
        assert_eq!(a.notes().len(), 5);

        account.client.change_key().await.unwrap();
        b.write("after another change");
        assert!(b.cycle().await && a.cycle().await);
        assert_eq!(a.notes(), b.notes());
        assert_eq!(a.notes().len(), 6);
    }
}
