// SPDX-License-Identifier: AGPL-3.0-only
//! A sign-in follows a change of the account's vault key, or stops with all it had
//! (CRYPTO_SPEC §16.5, §16.9). In its own file, because the cache is one per process.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine as _;
use ed25519_dalek::SigningKey;
use serde::Deserialize;
use uuid::Uuid;
use yapstack_common::auth::{AccountKeysResponse, VaultKeyEnvelope};
use yapstack_crypto::fingerprint::DeviceFingerprint;
use yapstack_crypto::roster::{RosterDeviceEntry, SignedRoster};
use yapstack_crypto::rotation::{seal_envelope, Keyring, Recipient, RotationError};
use yapstack_sync_client::cache::{cred_cache, load_session, store_session, update_session};
use yapstack_sync_client::device_list::sign_roster_for_upload;
use yapstack_sync_client::key_follow::{
    follow_key_change, FollowError, Followed, RemovedDevices, SavedLists,
};
use yapstack_sync_client::remembered::{anchor_names, AccountAnchor};
use yapstack_sync_client::saved_list::{
    follow_with_saved_lists, persist_account_anchor, reanchor_following, save_followed_list,
};
use yapstack_sync_client::secrets::{SecretStore, SessionStore, KEYCHAIN_ACCOUNT_SESSION_KEY};
use yapstack_sync_client::session_file::*;
use yapstack_sync_client::status::expire_session_terminally;
use yapstack_sync_client::types::Session;
use yapstack_sync_client::B64;

const TENANT: Uuid = Uuid::from_u128(77);
const CLIENT: Uuid = Uuid::from_u128(1234);
const SEED: [u8; 32] = [7; 32];
const OTHER_SEED: [u8; 32] = [8; 32];

/// The vault key of each epoch.
fn key(epoch: u32) -> [u8; 32] {
    [100 + epoch as u8; 32]
}

fn public(seed: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(seed).verifying_key().to_bytes()
}

/// The sealed file, its key in memory, and a stop at a chosen write.
struct Store {
    secrets: RefCell<BTreeMap<String, String>>,
    file: PathBuf,
    unreadable: Cell<bool>,
    writes: Cell<usize>,
    /// The write of the file's key that fails, counted from 1.
    fail_write: Cell<usize>,
    /// After that write nothing can be read either.
    then_unreadable: Cell<bool>,
}

impl SecretStore for Store {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        if self.unreadable.get() {
            return Err("locked".into());
        }
        Ok(self.secrets.borrow().get(account).cloned())
    }
    fn set(&self, account: &str, value: &str) -> Result<(), String> {
        self.writes.set(self.writes.get() + 1);
        if self.writes.get() == self.fail_write.get() {
            self.unreadable.set(self.then_unreadable.get());
            return Err("stopped".into());
        }
        self.secrets
            .borrow_mut()
            .insert(account.into(), value.into());
        Ok(())
    }
    fn delete(&self, account: &str, _reason: &str) -> Result<(), String> {
        self.secrets.borrow_mut().remove(account);
        Ok(())
    }
}

struct Entry<'a>(&'a Store);
impl SessionKeyStore for Entry<'_> {
    fn get_key(&self) -> Result<Option<String>, String> {
        self.0.get(KEYCHAIN_ACCOUNT_SESSION_KEY)
    }
    fn set_key(&self, b64: &str) -> Result<(), String> {
        self.0.set(KEYCHAIN_ACCOUNT_SESSION_KEY, b64)
    }
    fn delete_key(&self, reason: &str) -> Result<(), String> {
        self.0.delete(KEYCHAIN_ACCOUNT_SESSION_KEY, reason)
    }
}

impl SessionStore for Store {
    fn load_session_from_store(&self) -> Result<Option<Session>, String> {
        load_session_wrapped(&Entry(self), &self.file)
    }
    fn store_session_to_store(&self, s: &Session) -> Result<(), String> {
        store_session_wrapped(&Entry(self), &self.file, s)
    }
    fn store_session_to_store_locked(&self, s: &Session) -> Result<(), String> {
        store_session_wrapped_locked(&Entry(self), &self.file, s)
    }
    fn clear_session_from_store(&self) -> Result<(), String> {
        clear_session_wrapped(&Entry(self), &self.file)
    }
    fn log_session_boot_trace(&self, _read_error: bool) {}
}

impl Store {
    fn saved(&self) -> Session {
        self.load_session_from_store().unwrap().expect("signed in")
    }
    fn blob(&self) -> Vec<u8> {
        std::fs::read(&self.file).unwrap()
    }
}

/// One test at a time, because of the cache.
struct Setup {
    store: Store,
    _dir: tempfile::TempDir,
    _alone: MutexGuard<'static, ()>,
}

/// Signed in at `epoch`, with every earlier key.
fn signed_in(epoch: u32) -> Setup {
    static ALONE: Mutex<()> = Mutex::new(());
    let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let store = Store {
        secrets: RefCell::default(),
        file: dir.path().join(SESSION_ENC_FILENAME),
        unreadable: Cell::new(false),
        writes: Cell::new(0),
        fail_write: Cell::new(0),
        then_unreadable: Cell::new(false),
    };
    let mut session = Session {
        server_url: "http://127.0.0.1:9".into(),
        email: "a@b.com".into(),
        vault_key_b64: B64.encode(key(epoch)),
        epoch,
        tenant_id: TENANT,
        bearer: "token".into(),
        refresh_token: Some("refresh".into()),
        device_fingerprint: None,
        sync_enabled: true,
        client_id: CLIENT,
        device_sk_b64: B64.encode(SEED),
        salt_enc_b64: None,
        roster_counter: 5,
        roster_fingerprint: Some("LIST".into()),
        keyring_b64: None,
    };
    session.set_keyring(&keys_before(epoch));
    store_session(&store, &session).unwrap();
    store.writes.set(0);
    Setup {
        store,
        _dir: dir,
        _alone: alone,
    }
}

fn keys_before(epoch: u32) -> Keyring {
    let mut keyring = Keyring::new();
    (0..epoch).for_each(|e| keyring.add(e, &key(e)));
    keyring
}

fn list(epoch: u32, counter: u64, seeds: &[[u8; 32]]) -> SignedRoster {
    let device = |(i, seed): (usize, &[u8; 32])| RosterDeviceEntry {
        client_id: Uuid::from_u128(CLIENT.as_u128() + i as u128),
        ed25519_pub: B64.encode(public(seed)),
        label: format!("device {i}"),
        added_at: "2026-12-01T00:00:00Z".into(),
    };
    SignedRoster {
        version: 1,
        tenant_id: TENANT,
        vault_key_epoch: epoch,
        counter,
        devices: seeds.iter().enumerate().map(device).collect(),
    }
}

/// What the relay answers a device at `after`.
fn answer(after: u32, list: &SignedRoster, keyring: &Keyring) -> AccountKeysResponse {
    let epoch = list.vault_key_epoch;
    let (device_list, signature, _) = sign_roster_for_upload(list, &key(epoch)).unwrap();
    let me = Recipient {
        client_id: CLIENT.as_bytes(),
        public_key: &public(&SEED),
    };
    let envelope = |from: u32| VaultKeyEnvelope {
        from_epoch: from,
        to_epoch: from + 1,
        envelope: B64.encode(
            seal_envelope(TENANT.as_bytes(), from, &key(from), &key(from + 1), &me).unwrap(),
        ),
    };
    AccountKeysResponse {
        vault_key_epoch: epoch,
        device_list,
        signature,
        wrapped_keyring: (epoch > 0)
            .then(|| keyring.seal(&key(epoch), TENANT.as_bytes(), epoch).unwrap())
            .map(|k| B64.encode(k)),
        envelopes: (after..epoch).map(envelope).collect(),
    }
}

fn plain_answer(after: u32, epoch: u32) -> AccountKeysResponse {
    answer(
        after,
        &list(epoch, 6, &[SEED, OTHER_SEED]),
        &keys_before(epoch),
    )
}

type Seen = Arc<Mutex<Vec<String>>>;

/// A relay that gives these answers in turn, and points the sign-in at itself.
fn relay(store: &Store, answers: Vec<(u16, String)>) -> Seen {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    update_session(store, |s| s.server_url = url).unwrap();
    store.writes.set(0);
    let seen = Seen::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for (status, body) in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            log.lock()
                .unwrap()
                .push(String::from_utf8(request).unwrap());
            let head = format!(
                "HTTP/1.1 {status} X\r\nconnection: close\r\ncontent-length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all((head + &body).as_bytes()).unwrap();
        }
    });
    seen
}

fn ok(answer: &AccountKeysResponse) -> (u16, String) {
    (200, serde_json::to_string(answer).unwrap())
}

fn no_lists(_: &Session) -> Result<SavedLists, String> {
    Ok(SavedLists {
        counter: -1,
        removed: RemovedDevices::Nobody,
    })
}

fn follow_with(
    store: &Store,
    lists: impl Fn(&Session) -> Result<SavedLists, String>,
) -> Result<Followed, FollowError> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(follow_key_change(store, lists))
}

fn follow(store: &Store) -> Result<Followed, FollowError> {
    follow_with(store, no_lists)
}

fn error(followed: Result<Followed, FollowError>) -> FollowError {
    followed.err().expect("it must stop")
}

fn epochs(s: &Session) -> Vec<u32> {
    s.keyring()
        .unwrap()
        .newest_first()
        .map(|(e, _)| e)
        .collect()
}

fn json(s: &Session) -> String {
    serde_json::to_string(s).unwrap()
}

/// `answer` must stop the sign-in for `why`, with everything as it was.
fn refused(setup: &Setup, answer: &AccountKeysResponse, lists: SavedLists, why: RotationError) {
    let store = &setup.store;
    relay(store, vec![ok(answer)]);
    let before = (store.blob(), json(&store.saved()));
    let lists = RefCell::new(Some(lists));
    let got = error(follow_with(store, |_| {
        Ok(lists.borrow_mut().take().expect("asked once"))
    }));
    assert_eq!(got, FollowError::Refused(why));
    assert_eq!((store.blob(), json(&store.saved())), before);
    assert_eq!(json(&load_session(store).unwrap().unwrap()), before.1);
}

fn none_saved() -> SavedLists {
    SavedLists {
        counter: -1,
        removed: RemovedDevices::Nobody,
    }
}

#[test]
fn two_changes_at_once_are_followed_and_saved() {
    let setup = signed_in(1);
    let store = &setup.store;
    let seen = relay(store, vec![ok(&plain_answer(1, 3))]);
    let Ok(Followed::Changed(s, list)) = follow(store) else {
        panic!("the key changed");
    };
    assert!(seen.lock().unwrap()[0].starts_with("GET /account/keys?after=1 "));
    assert_eq!((s.epoch, s.vault_key().unwrap()), (3, key(3)));
    assert_eq!(epochs(&s), [2, 1, 0]);
    for (epoch, k) in s.keyring().unwrap().newest_first() {
        assert_eq!(*k, key(epoch));
    }
    assert_eq!((s.roster_counter, list.counter), (6, 6));
    assert_eq!(
        s.roster_fingerprint,
        Some(sign_roster_for_upload(&list, &key(3)).unwrap().2)
    );
    assert_eq!(json(&store.saved()), json(&s));
    assert_eq!(json(&load_session(store).unwrap().unwrap()), json(&s));
}

#[test]
fn nothing_changed_writes_nothing() {
    for epoch in [0, 2] {
        let setup = signed_in(epoch);
        let store = &setup.store;
        let answer = ok(&plain_answer(epoch, epoch));
        relay(store, vec![answer.clone(), answer]);
        let before = store.blob();
        for _ in 0..2 {
            assert!(matches!(follow(store), Ok(Followed::Current(..))));
        }
        assert_eq!(store.writes.get(), 0);
        assert_eq!(store.blob(), before);
    }
}

#[test]
fn a_first_list_that_names_no_account_is_current() {
    let setup = signed_in(0);
    let mut first = list(0, 0, &[SEED]);
    first.tenant_id = Uuid::nil();
    relay(&setup.store, vec![ok(&answer(0, &first, &Keyring::new()))]);
    assert!(matches!(follow(&setup.store), Ok(Followed::Current(..))));
}

#[test]
fn keys_an_older_app_dropped_come_back_and_own_ones_stay() {
    let setup = signed_in(3);
    let store = &setup.store;
    // Another key with a number the relay's keyring has too, as after a restored relay.
    let mut own = Keyring::new();
    own.add(1, &[55; 32]);
    update_session(store, |s| s.set_keyring(&own)).unwrap();
    relay(store, vec![ok(&plain_answer(3, 3))]);
    assert!(matches!(follow(store), Ok(Followed::Current(..))));
    let saved = store.saved();
    assert_eq!(epochs(&saved), [2, 1, 1, 0]);
    assert!(saved
        .keyring()
        .unwrap()
        .newest_first()
        .any(|(_, k)| *k == [55; 32]));
    assert_eq!((saved.epoch, saved.roster_counter), (3, 5));
}

#[test]
fn own_earlier_keys_stay_through_a_change() {
    let setup = signed_in(1);
    let store = &setup.store;
    let mut own = keys_before(1);
    own.add(0, &[55; 32]);
    update_session(store, |s| s.set_keyring(&own)).unwrap();
    relay(store, vec![ok(&plain_answer(1, 2))]);
    assert!(matches!(follow(store), Ok(Followed::Changed(..))));
    assert_eq!(epochs(&store.saved()), [1, 0, 0]);
}

/// What a relay says about itself. Those from before key changes don't name `key_rotation`.
fn info(key_rotation: &str) -> (u16, String) {
    let body = format!(r#"{{"protocol_version":1,"engine_version":"1"{key_rotation}}}"#);
    (200, body)
}

#[test]
fn a_relay_without_the_route_is_fine_only_at_epoch_0() {
    let no_route = || vec![(404, String::new()), info("")];
    let setup = signed_in(0);
    let seen = relay(&setup.store, no_route());
    assert!(matches!(follow(&setup.store), Ok(Followed::Unsupported(_))));
    assert!(seen.lock().unwrap()[1].starts_with("GET /sync/info "));
    drop(setup);

    // Only a relay that sent the account's keys lets an unsent entry that none opens be dropped.
    for (answers, every_key) in [
        (no_route(), false),
        (vec![ok(&plain_answer(0, 0))], true),
        (vec![ok(&plain_answer(0, 1))], true),
    ] {
        let setup = signed_in(0);
        relay(&setup.store, answers);
        let cipher = follow(&setup.store).ok().unwrap().cipher().unwrap();
        assert_eq!(cipher.has_every_key(), every_key);
    }

    let setup = signed_in(2);
    relay(&setup.store, no_route());
    assert_eq!(
        error(follow(&setup.store)),
        FollowError::RelayWentBack {
            relay: 0,
            device: 2
        }
    );
}

/// A proxy says "not found" while the relay behind it is down.
#[test]
fn a_proxys_not_found_is_no_restored_relay() {
    let setup = signed_in(2);
    let store = &setup.store;
    let not_found = || (404, "404 page not found".to_string());
    // Still down, then up again when it is asked about itself.
    relay(
        store,
        vec![
            not_found(),
            not_found(),
            not_found(),
            info(r#","key_rotation":1"#),
        ],
    );
    for _ in 0..2 {
        assert!(matches!(error(follow(store)), FollowError::TryLater(_)));
    }
}

#[test]
fn a_lower_epoch_is_a_restored_relay() {
    let setup = signed_in(3);
    let store = &setup.store;
    relay(store, vec![ok(&plain_answer(2, 2))]);
    let before = store.blob();
    assert_eq!(
        error(follow(store)),
        FollowError::RelayWentBack {
            relay: 2,
            device: 3
        }
    );
    assert_eq!(store.blob(), before);
}

#[test]
fn a_failed_check_saves_nothing() {
    use RotationError::*;
    let devices = [SEED, OTHER_SEED];

    let setup = signed_in(1);
    let mut gap = plain_answer(1, 3);
    gap.envelopes.remove(0);
    refused(&setup, &gap, none_saved(), Chain);
    let mut none = plain_answer(1, 2);
    none.envelopes.clear();
    refused(&setup, &none, none_saved(), Chain);
    let mut no_keyring = plain_answer(1, 2);
    no_keyring.wrapped_keyring = None;
    refused(&setup, &no_keyring, none_saved(), KeyringIncomplete);
    let lacking = answer(1, &list(2, 6, &devices), &keys_before(1));
    refused(&setup, &lacking, none_saved(), KeyringIncomplete);
    let not_listed = answer(1, &list(2, 6, &[OTHER_SEED]), &keys_before(2));
    refused(&setup, &not_listed, none_saved(), NotListed);
    // The list's counter against the session's, then against what the app saved.
    let same_counter = answer(1, &list(2, 5, &devices), &keys_before(2));
    refused(&setup, &same_counter, none_saved(), ListCounter);
    let seen_6 = SavedLists {
        counter: 6,
        removed: RemovedDevices::Nobody,
    };
    refused(&setup, &plain_answer(1, 2), seen_6, ListCounter);
    let removed = SavedLists {
        counter: 5,
        removed: RemovedDevices::These(vec![DeviceFingerprint::of(&public(&OTHER_SEED))]),
    };
    refused(&setup, &plain_answer(1, 2), removed, BringsBackRemoved);
    drop(setup);

    // At the epoch it has: a list of another key, epoch or account, and a missing keyring.
    let setup = signed_in(2);
    let mut other_key = plain_answer(2, 2);
    other_key.signature = sign_roster_for_upload(&list(2, 6, &devices), &[1; 32])
        .unwrap()
        .1;
    refused(&setup, &other_key, none_saved(), ListSignature);
    let mut other_epoch = plain_answer(2, 2);
    let (device_list, signature, _) =
        sign_roster_for_upload(&list(1, 6, &devices), &key(2)).unwrap();
    (other_epoch.device_list, other_epoch.signature) = (device_list, signature);
    refused(&setup, &other_epoch, none_saved(), ListEpoch);
    let mut elsewhere = list(2, 6, &devices);
    elsewhere.tenant_id = Uuid::from_u128(78);
    let elsewhere = answer(2, &elsewhere, &keys_before(2));
    refused(&setup, &elsewhere, none_saved(), ListAccount);
    let mut no_keyring = plain_answer(2, 2);
    no_keyring.wrapped_keyring = None;
    refused(&setup, &no_keyring, none_saved(), KeyringIncomplete);
    let mut other_keyring = plain_answer(2, 2);
    other_keyring.wrapped_keyring = plain_answer(1, 1).wrapped_keyring;
    refused(&setup, &other_keyring, none_saved(), Open);
}

#[test]
fn an_answer_that_says_nothing_is_asked_for_again_later() {
    let setup = signed_in(0);
    let store = &setup.store;
    relay(
        store,
        vec![
            (500, String::new()),
            (200, "<html>".into()),
            (401, String::new()),
            (403, String::new()),
        ],
    );
    for _ in 0..2 {
        assert!(matches!(error(follow(store)), FollowError::TryLater(_)));
    }
    assert_eq!(error(follow(store)), FollowError::Unauthorized);
    assert_eq!(error(follow(store)), FollowError::NotAllowed);
    // Nobody there.
    update_session(store, |s| s.server_url = "http://127.0.0.1:9".into()).unwrap();
    assert!(matches!(error(follow(store)), FollowError::TryLater(_)));
}

/// An account without a saved list never changed its key. After a change there always is one.
#[test]
fn an_account_without_a_list_is_on_its_first_key() {
    let own_404 = r#"{"code":"not_found","message":"not found"}"#;
    for epoch in [0, 1] {
        let setup = signed_in(epoch);
        let store = &setup.store;
        relay(store, vec![(404, own_404.into())]);
        match follow(store) {
            Ok(Followed::Unsupported(s)) => assert_eq!((epoch, s.epoch), (0, 0)),
            Err(FollowError::TryLater(_)) => assert_eq!(epoch, 1),
            _ => panic!("epoch {epoch}"),
        }
    }
}

/// What the app saved of the lists is for following a change. A device that lost it goes on.
#[test]
fn saved_lists_are_read_only_for_a_change() {
    let setup = signed_in(1);
    let store = &setup.store;
    relay(
        store,
        vec![ok(&plain_answer(1, 1)), ok(&plain_answer(1, 2))],
    );
    let followed = follow_with(store, |_| panic!("nothing changed"));
    assert!(matches!(followed, Ok(Followed::Current(..))));
    let got = error(follow_with(store, |_| Err("locked".into())));
    assert_eq!(got, FollowError::Storage("locked".into()));
}

#[test]
fn storage_that_cant_be_read_is_never_nobody() {
    let setup = signed_in(1);
    let store = &setup.store;
    relay(store, vec![ok(&plain_answer(1, 2)); 3]);
    let before = store.blob();

    // At the start, with nothing in memory yet.
    *cred_cache().write().unwrap() = Default::default();
    store.unreadable.set(true);
    assert!(matches!(error(follow(store)), FollowError::Storage(_)));

    // What the app saved of the lists.
    store.unreadable.set(false);
    let got = error(follow_with(store, |_| Err("locked".into())));
    assert_eq!(got, FollowError::Storage("locked".into()));

    // It read the removed devices, and there is nothing in what it read.
    let got = error(follow_with(store, |_| {
        Ok(SavedLists {
            counter: 5,
            removed: RemovedDevices::These(Vec::new()),
        })
    }));
    assert!(matches!(got, FollowError::Storage(_)));

    // At the save.
    let got = error(follow_with(store, |s| {
        store.unreadable.set(true);
        no_lists(s)
    }));
    assert!(matches!(got, FollowError::Storage(_)));
    store.unreadable.set(false);
    assert_eq!(store.blob(), before);

    // Nobody is nobody.
    store.clear_session_from_store().unwrap();
    *cred_cache().write().unwrap() = Default::default();
    assert_eq!(error(follow(store)), FollowError::NotSignedIn);
}

#[test]
fn a_token_renewed_meanwhile_stays() {
    let setup = signed_in(1);
    let store = &setup.store;
    relay(store, vec![ok(&plain_answer(1, 2))]);
    let followed = follow_with(store, |s| {
        update_session(store, |s| s.bearer = "renewed".into()).unwrap();
        no_lists(s)
    });
    assert!(matches!(followed, Ok(Followed::Changed(..))));
    let saved = store.saved();
    assert_eq!((saved.epoch, saved.bearer.as_str()), (2, "renewed"));
}

#[test]
fn a_sign_in_that_moved_meanwhile_is_checked_again() {
    // Another caller followed the same change.
    let setup = signed_in(1);
    let store = &setup.store;
    let seen = relay(
        store,
        vec![ok(&plain_answer(1, 2)), ok(&plain_answer(2, 2))],
    );
    let followed = follow_with(store, |s| {
        update_session(store, |s| {
            s.vault_key_b64 = B64.encode(key(2));
            s.epoch = 2;
            s.set_keyring(&keys_before(2));
            s.roster_counter = 6;
        })
        .unwrap();
        Ok(SavedLists {
            counter: 6,
            ..no_lists(s)?
        })
    });
    assert!(matches!(followed, Ok(Followed::Current(..))));
    assert!(seen.lock().unwrap()[1].starts_with("GET /account/keys?after=2 "));
    assert_eq!(epochs(&store.saved()), [1, 0]);
    drop(setup);

    // A list saved meanwhile has a higher counter than the one that came with the key.
    let setup = signed_in(1);
    let store = &setup.store;
    relay(store, vec![ok(&plain_answer(1, 2)); 2]);
    let got = error(follow_with(store, |s| {
        update_session(store, |s| s.roster_counter = 9).unwrap();
        no_lists(s)
    }));
    assert_eq!(got, FollowError::Refused(RotationError::ListCounter));
    assert_eq!(store.saved().epoch, 1);
    drop(setup);

    // Signed out, then in to another account: the first one's key must not land there.
    let setup = signed_in(1);
    let store = &setup.store;
    relay(store, vec![ok(&plain_answer(1, 2)); 2]);
    let asked = RefCell::new(Vec::new());
    let got = error(follow_with(store, |s| {
        asked.borrow_mut().push(s.tenant_id);
        update_session(store, |s| s.tenant_id = Uuid::from_u128(78)).unwrap();
        no_lists(s)
    }));
    assert!(matches!(got, FollowError::Refused(_)));
    assert_eq!(*asked.borrow(), [TENANT, Uuid::from_u128(78)]);
    assert_eq!(store.saved().epoch, 1);
    drop(setup);

    // Signed out.
    let setup = signed_in(1);
    let store = &setup.store;
    relay(store, vec![ok(&plain_answer(1, 2))]);
    let got = error(follow_with(store, |s| {
        store.clear_session_from_store().unwrap();
        no_lists(s)
    }));
    assert_eq!(got, FollowError::NotSignedIn);
    assert!(store.load_session_from_store().unwrap().is_none());
}

/// The save writes the file's key twice, with the file in between.
#[test]
fn a_stop_at_any_write_leaves_a_whole_sign_in() {
    for (write, epoch) in [(1, 1), (2, 2)] {
        let setup = signed_in(1);
        let store = &setup.store;
        relay(
            store,
            vec![ok(&plain_answer(1, 2)), ok(&plain_answer(epoch, 2))],
        );
        store.fail_write.set(write);
        assert!(matches!(error(follow(store)), FollowError::Storage(_)));

        // The next start.
        *cred_cache().write().unwrap() = Default::default();
        let saved = store.saved();
        assert_eq!(
            (saved.epoch, saved.vault_key().unwrap()),
            (epoch, key(epoch))
        );
        assert_eq!(epochs(&saved).len() as u32, epoch);
        assert!(follow(store).is_ok());
        assert_eq!(epochs(&store.saved()), [1, 0]);
        assert_eq!(store.saved().epoch, 2);
    }
}

fn in_memory(store: &Store) -> Session {
    load_session(store).unwrap().unwrap()
}

/// The relay won't renew the sign-in.
fn end_sign_in(store: &Store) {
    expire_session_terminally(store);
}

/// The file has the new key, and the app has only the old one in memory: the last write failed,
/// and so did the read after it. Then the sign-in ends, while the file can or can't be read.
#[test]
fn the_end_of_a_sign_in_never_puts_an_old_key_back() {
    for still_unreadable in [false, true] {
        let setup = signed_in(1);
        let store = &setup.store;
        relay(store, vec![ok(&plain_answer(1, 2))]);
        store.fail_write.set(2);
        store.then_unreadable.set(true);
        assert!(matches!(error(follow(store)), FollowError::Storage(_)));
        assert_eq!(in_memory(store).epoch, 1, "the case this is about");

        store.unreadable.set(still_unreadable);
        end_sign_in(store);
        store.unreadable.set(false);
        let s = store.saved();
        assert_eq!((s.epoch, s.vault_key().unwrap()), (2, key(2)));
        if !still_unreadable {
            assert!(s.bearer.is_empty() && s.refresh_token.is_none());
            assert_eq!(json(&in_memory(store)), json(&s));
        }
    }
}

/// As above, but the app goes on running with what it has in memory.
#[test]
fn an_app_that_goes_on_after_a_failed_write_keeps_the_new_key() {
    let next_call: fn(&Store) = |store| assert!(follow(store).is_ok());
    let renewal: fn(&Store) = |store| {
        update_session(store, |s| s.bearer = "renewed".into()).unwrap();
    };
    let orders: [&[fn(&Store)]; 4] = [
        &[next_call, renewal, end_sign_in],
        &[renewal, end_sign_in, next_call],
        &[end_sign_in, next_call],
        &[next_call, end_sign_in],
    ];
    // The file is replaced between the two writes.
    for (write, saved) in [(1, 1), (2, 2)] {
        for steps in orders {
            let setup = signed_in(1);
            let store = &setup.store;
            relay(
                store,
                vec![ok(&plain_answer(1, 2)), ok(&plain_answer(saved, 2))],
            );
            store.fail_write.set(write);
            assert!(matches!(error(follow(store)), FollowError::Storage(_)));
            assert_eq!(store.saved().epoch, saved);
            assert_eq!(json(&in_memory(store)), json(&store.saved()));
            for step in steps {
                step(store);
                assert!(store.saved().epoch >= saved, "the new key is gone");
                assert_eq!(json(&in_memory(store)), json(&store.saved()));
            }
            let s = store.saved();
            assert_eq!((s.epoch, s.vault_key().unwrap()), (2, key(2)));
            assert_eq!(epochs(&s), [1, 0]);
        }
    }
}

/// Whatever left it there, an older sign-in in memory doesn't stay.
#[test]
fn memory_behind_the_file_catches_up() {
    let setup = signed_in(1);
    let store = &setup.store;
    relay(
        store,
        vec![ok(&plain_answer(1, 2)), ok(&plain_answer(2, 2))],
    );
    let old = store.saved();
    let new = {
        let mut s = old.clone();
        s.vault_key_b64 = B64.encode(key(2));
        s.epoch = 2;
        s.set_keyring(&keys_before(2));
        s
    };
    store_session(store, &new).unwrap();
    store.writes.set(0);
    cred_cache().write().unwrap().session = Some(old);
    assert!(matches!(follow(store), Ok(Followed::Current(..))));
    assert_eq!(json(&in_memory(store)), json(&new));
    assert_eq!(store.writes.get(), 0);
}

type Save = fn(&Store) -> Result<(), String>;

/// Otherwise a renewal beside a key change can put the sign-in from before it back in memory.
#[test]
fn memory_is_updated_before_another_save_can_start() {
    let renew = |store: &Store| update_session(store, |s| s.bearer = "renewed".into()).map(|_| ());
    let replace = |store: &Store| store_session(store, &store.saved());
    let saves: [Save; 2] = [renew, replace];
    for save in saves {
        let Setup {
            store,
            _dir,
            _alone,
        } = signed_in(1);
        let (file, before) = (store.file.clone(), store.blob());
        // The save gets as far as memory, and no further.
        let memory = cred_cache().read().unwrap();
        let saving = std::thread::spawn(move || save(&store));
        while std::fs::read(&file).unwrap() == before {
            std::thread::sleep(Duration::from_millis(1));
        }
        for _ in 0..100 {
            assert!(
                session_store_lock().try_lock().is_err(),
                "saved, with memory still to be updated"
            );
            std::thread::sleep(Duration::from_millis(3));
        }
        drop(memory);
        saving.join().unwrap().unwrap();
    }
}

/// The sign-in as alpha.15 reads and saves it, from its `sync.rs`.
#[derive(Deserialize, serde::Serialize)]
#[allow(clippy::struct_field_names)]
struct Alpha15Session {
    server_url: String,
    email: String,
    vault_key_b64: String,
    epoch: u32,
    tenant_id: Uuid,
    bearer: String,
    #[serde(default)]
    refresh_token: Option<String>,
    device_fingerprint: Option<String>,
    sync_enabled: bool,
    #[serde(default)]
    client_id: Uuid,
    #[serde(default)]
    device_sk_b64: String,
    #[serde(default)]
    salt_enc_b64: Option<String>,
    #[serde(default)]
    roster_counter: i64,
    #[serde(default)]
    roster_fingerprint: Option<String>,
}

#[derive(Deserialize)]
struct Alpha15Entry {
    k: String,
    #[serde(default)]
    epoch: u32,
}

/// alpha.15's `load_session_wrapped`: only the recorded epoch opens the file.
fn alpha15_opens(entry: &str, file: &Path) -> Option<Alpha15Session> {
    let entry: Alpha15Entry = serde_json::from_str(entry).unwrap();
    let key: [u8; 32] = B64.decode(entry.k).unwrap().try_into().unwrap();
    let aad = yapstack_crypto::aead::lp(&[
        &[yapstack_crypto::VERSION],
        b"yapstack.session.store.v2",
        &entry.epoch.to_be_bytes(),
    ]);
    let blob = std::fs::read(file).unwrap();
    let json = yapstack_crypto::aead::open_standard(&key, &blob, &aad).ok()?;
    let s: Alpha15Session = serde_json::from_slice(&json).ok()?;
    (s.epoch == entry.epoch).then_some(s)
}

#[test]
fn alpha15_opens_what_was_saved_and_what_it_drops_comes_back() {
    let setup = signed_in(0);
    let store = &setup.store;
    assert!(!json(&store.saved()).contains("keyring"));
    relay(
        store,
        vec![ok(&plain_answer(0, 2)), ok(&plain_answer(2, 2))],
    );
    assert!(matches!(follow(store), Ok(Followed::Changed(..))));

    let entry = store.get(KEYCHAIN_ACCOUNT_SESSION_KEY).unwrap().unwrap();
    let old = alpha15_opens(&entry, &store.file).expect("alpha.15 opens it");
    assert_eq!((old.epoch, old.vault_key_b64), (2, B64.encode(key(2))));

    // alpha.15 saves it, without the field it doesn't know.
    let old = alpha15_opens(&entry, &store.file).unwrap();
    let dropped: Session = serde_json::from_value(serde_json::to_value(old).unwrap()).unwrap();
    assert!(dropped.keyring_b64.is_none());
    store_session(store, &dropped).unwrap();
    assert!(matches!(follow(store), Ok(Followed::Current(..))));
    assert_eq!(epochs(&store.saved()), [1, 0]);
}

#[test]
fn saved_keys_that_are_damaged_are_an_error() {
    let setup = signed_in(1);
    let store = &setup.store;
    let too_long = B64.encode([1; 37]);
    for bad in ["not base64!", "AAAA", too_long.as_str()] {
        update_session(store, |s| s.keyring_b64 = Some(bad.into())).unwrap();
        relay(store, vec![ok(&plain_answer(1, 2))]);
        assert!(matches!(error(follow(store)), FollowError::Storage(_)));
        assert_eq!(store.saved().keyring_b64.as_deref(), Some(bad));
    }
}

// ----- With what the app itself saved -----

/// The anchor saved under one of the account's names, the current one first.
fn anchor(store: &Store, name: usize) -> AccountAnchor {
    let s = store.saved();
    let name = &anchor_names(&s.server_url, &s.email)[name];
    serde_json::from_str(&store.get(name).unwrap().unwrap()).unwrap()
}

fn put_anchor(store: &Store, name: usize, a: &AccountAnchor) {
    let s = store.saved();
    let name = &anchor_names(&s.server_url, &s.email)[name];
    store.set(name, &serde_json::to_string(a).unwrap()).unwrap();
}

/// This device reads a list of its own key's epoch, as in every list check.
fn takes_list(store: &Store, counter: u64, seeds: &[[u8; 32]]) {
    let mut s = store.saved();
    let list = list(s.epoch, counter, seeds);
    save_followed_list(store, &mut s, &list).unwrap();
}

fn run<T>(test: impl std::future::Future<Output = T>) -> T {
    let mut rt = tokio::runtime::Builder::new_current_thread();
    rt.enable_all().build().unwrap().block_on(test)
}

fn change(a: &AccountAnchor, f: impl FnOnce(&mut AccountAnchor)) -> AccountAnchor {
    let mut a = a.clone();
    f(&mut a);
    a
}

/// The other device was on a list and left it. It is on the list the key change comes with.
#[test]
fn a_removed_device_stops_a_change_unless_the_furthest_list_has_it_again() {
    const BOTH: &[[u8; 32]] = &[SEED, OTHER_SEED];
    const ALONE: &[[u8; 32]] = &[SEED];
    /// The anchor that has the other device as removed, at counter 7, and the one that has it as
    /// a member, at counter 8.
    type Arrange = fn(&Store, &AccountAnchor, &AccountAnchor);
    let cases: [(&str, bool, Arrange); 15] = [
        ("removed, nothing since", false, |store, gone, _| {
            update_session(store, |s| s.roster_counter = 7).unwrap();
            put_anchor(store, 0, gone);
        }),
        ("taken back", true, |_, _, _| {}),
        (
            "taken back, an older spelling remembers",
            true,
            |store, gone, _| {
                put_anchor(store, 1, gone);
            },
        ),
        ("taken back, then removed again", false, |store, _, _| {
            takes_list(store, 9, ALONE);
        }),
        (
            "the older spelling is further",
            false,
            |store, gone, back| {
                put_anchor(store, 0, &change(back, |a| a.roster_counter = 5));
                put_anchor(store, 1, gone);
                update_session(store, |s| {
                    s.roster_counter = 7;
                    s.roster_fingerprint.clone_from(&gone.roster_fingerprint);
                })
                .unwrap();
            },
        ),
        ("removed in another account", true, |store, gone, _| {
            put_anchor(
                store,
                1,
                &change(gone, |a| a.tenant_id = Uuid::from_u128(1)),
            );
        }),
        ("removed in a forgotten one", true, |store, gone, _| {
            put_anchor(store, 1, &change(gone, |a| a.forgotten = true));
        }),
        (
            "taken back in another account",
            false,
            |store, gone, back| {
                put_anchor(store, 0, gone);
                put_anchor(
                    store,
                    1,
                    &change(back, |a| a.tenant_id = Uuid::from_u128(1)),
                );
                update_session(store, |s| {
                    s.roster_counter = 7;
                    s.roster_fingerprint.clone_from(&gone.roster_fingerprint);
                })
                .unwrap();
            },
        ),
        (
            "only another account's list has devices",
            false,
            |store, gone, back| {
                let bare = change(gone, |a| {
                    a.members = None;
                    a.roster_counter = back.roster_counter;
                    a.roster_fingerprint.clone_from(&back.roster_fingerprint);
                });
                put_anchor(store, 0, &bare);
                put_anchor(
                    store,
                    1,
                    &change(back, |a| a.tenant_id = Uuid::from_u128(1)),
                );
            },
        ),
        ("two lists with one counter", false, |store, gone, _| {
            put_anchor(store, 1, &change(gone, |a| a.roster_counter = 8));
        }),
        ("the furthest has no devices", false, |store, gone, back| {
            put_anchor(store, 0, &change(back, |a| a.members = None));
            put_anchor(store, 1, gone);
        }),
        (
            "the furthest has no fingerprint",
            false,
            |store, gone, back| {
                put_anchor(store, 0, &change(back, |a| a.roster_fingerprint = None));
                put_anchor(store, 1, gone);
            },
        ),
        (
            "the furthest is under an unknown key",
            false,
            |store, gone, back| {
                let unknown = B64.encode([1; 32]);
                put_anchor(store, 0, &change(back, |a| a.list_key = Some(unknown)));
                put_anchor(store, 1, gone);
            },
        ),
        (
            "the furthest is under an earlier key",
            true,
            |store, gone, back| {
                let signs = yapstack_sync_client::device_list::roster_verifying_pub(&key(0));
                let earlier = B64.encode(signs);
                put_anchor(store, 0, &change(back, |a| a.list_key = Some(earlier)));
                put_anchor(store, 1, gone);
            },
        ),
        (
            "only the sign-in got the last list",
            false,
            |store, gone, _| {
                put_anchor(store, 1, gone);
                update_session(store, |s| {
                    s.roster_counter = 9;
                    s.roster_fingerprint = Some("NEWER".into());
                })
                .unwrap();
                // Starting sync saves the anchor from the sign-in.
                persist_account_anchor(store, &store.saved()).unwrap();
            },
        ),
    ];
    for (case, follows, arrange) in cases {
        let setup = signed_in(1);
        let store = &setup.store;
        let served = answer(1, &list(2, 10, BOTH), &keys_before(2));
        relay(store, vec![ok(&served)]);
        takes_list(store, 6, BOTH);
        takes_list(store, 7, ALONE);
        let gone = anchor(store, 0);
        assert_eq!(gone.removed.len(), 1);
        takes_list(store, 8, BOTH);
        arrange(store, &gone, &anchor(store, 0));

        let before = json(&store.saved());
        match run(follow_with_saved_lists(store)) {
            Ok(Followed::Changed(..)) => assert!(follows, "{case}"),
            Err(FollowError::Refused(RotationError::BringsBackRemoved)) => {
                assert!(!follows, "{case}");
                assert_eq!(json(&store.saved()), before, "{case}");
            }
            Ok(_) => panic!("{case}: no change"),
            Err(e) => panic!("{case}: {e:?}"),
        }
    }
}

#[test]
fn a_change_is_not_followed_without_a_readable_record_of_removed_devices() {
    let spoil: [fn(&Store); 3] = [
        |store| {
            let s = store.saved();
            store
                .delete(&anchor_names(&s.server_url, &s.email)[0], "test")
                .unwrap();
        },
        |store| {
            let s = store.saved();
            store
                .set(&anchor_names(&s.server_url, &s.email)[1], "{")
                .unwrap();
        },
        |store| {
            let damaged = change(&anchor(store, 0), |a| a.removed[0].fingerprint = "?".into());
            put_anchor(store, 0, &damaged);
        },
    ];
    for spoil in spoil {
        let setup = signed_in(1);
        let store = &setup.store;
        relay(
            store,
            vec![ok(&answer(1, &list(2, 10, &[SEED]), &keys_before(2)))],
        );
        takes_list(store, 6, &[SEED, OTHER_SEED]);
        takes_list(store, 7, &[SEED]);
        spoil(store);
        let before = json(&store.saved());
        let stopped = error(run(follow_with_saved_lists(store)));
        assert!(matches!(stopped, FollowError::Storage(_)), "{stopped:?}");
        assert_eq!(json(&store.saved()), before);
    }
}

fn served_list(epoch: u32, counter: u64) -> (u16, String) {
    let list = list(epoch, counter, &[SEED, OTHER_SEED]);
    let (device_list, signature, _) = sign_roster_for_upload(&list, &key(epoch)).unwrap();
    let body = serde_json::json!({
        "device_list": device_list, "signature": signature,
        "counter": counter, "vault_key_epoch": epoch,
    });
    (200, body.to_string())
}

/// What approving, removing and making a recovery code start with.
#[test]
fn a_command_follows_a_change_before_it_signs() {
    let setup = signed_in(1);
    let store = &setup.store;
    let seen = relay(
        store,
        vec![
            served_list(2, 7),
            ok(&answer(
                1,
                &list(2, 7, &[SEED, OTHER_SEED]),
                &keys_before(2),
            )),
            served_list(2, 7),
            served_list(2, 8),
        ],
    );
    takes_list(store, 6, &[SEED]);
    let mut s = store.saved();
    let read = run(reanchor_following(store, &mut s)).unwrap();
    assert_eq!((read.counter, s.epoch), (7, 2));
    assert_eq!(s.vault_key().unwrap(), key(2));
    assert_eq!(json(&store.saved()), json(&s));

    // The account's record has the new key too, and the device that was added is noticed.
    let a = anchor(store, 0);
    assert_eq!((a.epoch, a.roster_counter), (2, 7));
    assert_eq!(a.members.unwrap().len(), 2);
    let added = yapstack_sync_client::remembered::added_devices(store, &s).unwrap();
    assert_eq!(added.len(), 1);

    // Without a change it asks nothing more.
    run(reanchor_following(store, &mut s)).unwrap();
    let paths: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.split(' ').nth(1).unwrap().to_string())
        .collect();
    let list = "/devices/roster";
    assert_eq!(paths, [list, "/account/keys?after=1", list, list]);
}

/// The relay gets its right data back. Its answer about the keys and a list that isn't older end the
/// stop, not a request that worked.
#[test]
fn a_stop_ends_once_key_and_list_are_confirmed() {
    use yapstack_sync_client::key_stop::{clear_key_stop, key_stop, KeyStopKind::RelayWentBack};
    let setup = signed_in(2);
    let store = &setup.store;
    clear_key_stop();
    let keys = |counter| {
        let list = list(2, counter, &[SEED, OTHER_SEED]);
        ok(&answer(2, &list, &keys_before(2)))
    };
    let seen = relay(
        store,
        vec![
            served_list(1, 7),
            ok(&plain_answer(1, 1)),
            // The list is right again, and the keys aren't known, or come with an older list.
            served_list(2, 7),
            (503, String::new()),
            served_list(2, 7),
            keys(5),
            served_list(2, 7),
            keys(7),
            served_list(2, 7),
        ],
    );
    takes_list(store, 6, &[SEED, OTHER_SEED]);
    let mut s = store.saved();
    run(reanchor_following(store, &mut s)).unwrap_err();
    assert_eq!(key_stop(), Some(RelayWentBack));
    for ended in [false, false, true] {
        let read = run(reanchor_following(store, &mut s)).unwrap();
        assert_eq!(read.counter, 7);
        let expected = (!ended).then_some(RelayWentBack);
        assert_eq!(key_stop(), expected);
    }
    // Not stopped, it asks for the list only.
    run(reanchor_following(store, &mut s)).unwrap();
    assert_eq!(seen.lock().unwrap().len(), 9);
}

/// A relay on an earlier key, or a list nobody can explain: the command says why, and nothing
/// changes.
#[test]
fn a_command_that_cannot_follow_changes_nothing() {
    let forged = {
        let mut forged = plain_answer(2, 3);
        forged.signature = B64.encode([1; 64]);
        forged
    };
    use yapstack_sync_client::key_stop::KeyStopKind::{NotConfirmed, RelayWentBack};
    for (epoch, answer, why) in [
        (1, ok(&plain_answer(1, 1)), RelayWentBack.sentence()),
        (3, ok(&forged), NotConfirmed.sentence()),
        (
            3,
            (503, String::new()),
            yapstack_sync_client::renewal::UNREACHABLE,
        ),
    ] {
        let setup = signed_in(2);
        let store = &setup.store;
        relay(
            store,
            vec![served_list(epoch, 7), answer, info(r#","key_rotation":1"#)],
        );
        takes_list(store, 6, &[SEED]);
        let mut s = store.saved();
        let before = json(&s);
        let told = run(reanchor_following(store, &mut s)).unwrap_err();
        assert_eq!(told, why);
        assert_eq!((json(&s), json(&store.saved())), (before.clone(), before));
    }
}
