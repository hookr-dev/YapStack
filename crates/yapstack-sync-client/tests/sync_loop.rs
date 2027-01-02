// SPDX-License-Identifier: AGPL-3.0-only
//! The sync loop as an app starts it, with a small relay on this machine. In its own file,
//! because what the loop reports and the sign-in in memory are one per process.

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use ed25519_dalek::SigningKey;
use serde_json::{json, Value};
use uuid::Uuid;
use yapstack_common::sync::KEY_EPOCH_HEADER;
use yapstack_crypto::roster::{RosterDeviceEntry, SignedRoster};
use yapstack_crypto::rotation::{seal_envelope, Keyring, Recipient, RotationError};
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::transport::HttpTransport;
use yapstack_sync::{conversion, outbox, CrsqlDb, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};
use yapstack_sync_client::cache::{cred_cache, load_session, store_session};
use yapstack_sync_client::device_list::sign_roster_for_upload;
#[cfg(feature = "test-support")]
use yapstack_sync_client::device_watch::{ListWatch, LIST_WATCH_INTERVAL};
use yapstack_sync_client::drain::{spawn_drain, DrainHandle, DrainHost, SyncAppliedEvent};
use yapstack_sync_client::key_check::{key_lets_lanes_run, keys_compared_again};
use yapstack_sync_client::key_follow::FollowError;
use yapstack_sync_client::key_stop::{
    clear_key_stop, forget_key_state, key_stop, signing_out_may_delete_keys, KeyStopKind,
};
#[cfg(feature = "test-support")]
use yapstack_sync_client::pairing::skew_clock;
use yapstack_sync_client::pairing::Background;
use yapstack_sync_client::remembered::{was_removed, KEYCHAIN_ACCOUNT_ANCHOR_PREFIX};
use yapstack_sync_client::removed::{hold_drain_or_end_while_removed, REMOVED};
use yapstack_sync_client::renewal::RenewalHost;
use yapstack_sync_client::saved_list::{follow_with_saved_lists, store_anchor};
use yapstack_sync_client::secrets::{SecretStore, SessionStore};
use yapstack_sync_client::status::*;
use yapstack_sync_client::types::Session;
use yapstack_sync_client::wake::*;
use yapstack_sync_client::B64;

const TENANT: Uuid = Uuid::from_u128(77);
const THIS_DEVICE: Uuid = Uuid::from_u128(7);
const OTHER_DEVICE: Uuid = Uuid::from_u128(8);
const KEY: [u8; 32] = [1; 32];
const PATIENCE: Duration = Duration::from_secs(30);

// ----- The relay -----

struct Asked {
    at: Instant,
    path: String,
    token: String,
}

#[derive(Default)]
struct Relay {
    /// The one access token it takes.
    token: String,
    /// The tokens it hands out, one for each renewal. None left: it refuses.
    renewals: Vec<String>,
    changes: Vec<Value>,
    asked: Vec<Asked>,
    open_streams: usize,
    refuses_streams: bool,
    /// Pulls wait while this is set.
    holds_pulls: bool,
    /// Without this it has no device list.
    list: Option<Value>,
    /// The newest change it says it has, if that isn't the last of `changes`.
    says_newest: Option<usize>,
    /// What it says about the account's key. With none left it has no list of the account, so no
    /// key was ever changed.
    keys: VecDeque<KeyAnswer>,
    /// The number of the account's key.
    key_epoch: u32,
}

#[derive(Clone)]
struct KeyAnswer {
    status: &'static str,
    /// Another header line, if it has one.
    header: &'static str,
    body: String,
    /// It is given again, until the test takes it away.
    stays: bool,
    /// The account's key changes to this number right after the answer.
    then_changes_to: Option<u32>,
}

fn key_answer(status: &'static str, body: impl ToString) -> KeyAnswer {
    KeyAnswer {
        status,
        header: "",
        body: body.to_string(),
        stays: false,
        then_changes_to: None,
    }
}

const SENDING: [&str; 2] = ["/sync/push", "/sync/pull"];

type Shared = Arc<Mutex<Relay>>;

impl Relay {
    fn times(&self, path: &str) -> usize {
        self.asked.iter().filter(|a| a.path == path).count()
    }

    fn reply(
        &mut self,
        path: &str,
        token: &str,
        since: usize,
        body: &str,
        key_epoch: u32,
    ) -> (&str, Value) {
        if path == "/auth/refresh" {
            if self.renewals.is_empty() {
                return ("401 Unauthorized", json!({}));
            }
            self.token = self.renewals.remove(0);
            let tokens = json!({
                "access_token": self.token, "refresh_token": "refresh", "tenant_id": TENANT,
            });
            return ("200 OK", tokens);
        }
        // An older relay has no route for keys, and says so when asked about itself.
        if path == "/sync/info" {
            return (
                "200 OK",
                json!({ "protocol_version": 1, "engine_version": "1" }),
            );
        }
        if token != self.token {
            return ("401 Unauthorized", json!({}));
        }
        let newest = self.changes.len();
        let body = match path {
            "/sync/push" if key_epoch != self.key_epoch => {
                let stale = json!({
                    "code": "key_epoch_stale", "message": "", "vault_key_epoch": self.key_epoch,
                });
                return ("409 Conflict", stale);
            }
            "/sync/push" => {
                let sent: Value = serde_json::from_str(body).unwrap();
                let mut acks = Vec::new();
                for change in sent["changes"].as_array().unwrap() {
                    let mut ack = change.clone();
                    ack["changeset_seq"] = json!(self.changes.len() + 1);
                    ack["deduplicated"] = json!(false);
                    ack["committed_at"] = json!("");
                    self.changes.push(ack.clone());
                    acks.push(ack);
                }
                json!({ "acks": acks, "max_changeset_seq": self.changes.len() })
            }
            "/sync/pull" => json!({
                "changes": self.changes[since.min(newest)..],
                "next_seq": newest,
                "has_more": false,
                "vault_key_epoch": self.key_epoch,
            }),
            "/sync/completeness" => json!({
                "max_changeset_seq": self.says_newest.unwrap_or(newest),
                "count": newest,
                "contiguous": true,
                "per_client": [],
            }),
            "/devices/roster" if self.list.is_some() => self.list.clone().unwrap(),
            _ => return ("404 Not Found", json!({})),
        };
        ("200 OK", body)
    }
}

fn serve(relay: Relay) -> (String, Shared) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let relay = Arc::new(Mutex::new(relay));
    let shared = relay.clone();
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let shared = shared.clone();
            // An app that hangs up in the middle is no failure.
            std::thread::spawn(move || answer(sock.ok()?, &shared).ok());
        }
    });
    (url, relay)
}

fn answer(sock: TcpStream, relay: &Shared) -> std::io::Result<()> {
    let mut sock = BufReader::new(sock);
    let (mut path, mut since, mut token, mut length) = (String::new(), 0, String::new(), 0);
    let mut key_epoch = 0;
    loop {
        let mut line = String::new();
        if sock.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if path.is_empty() {
            let target = line.split(' ').nth(1).unwrap_or_default();
            let (at, query) = target.split_once('?').unwrap_or((target, ""));
            path = at.to_string();
            let after = query.split('&').find_map(|q| q.strip_prefix("since="));
            since = after.map_or(0, |n| n.parse().unwrap());
        } else if let Some((name, value)) = line.split_once(": ") {
            match name.to_ascii_lowercase().as_str() {
                "authorization" => token = value.trim_start_matches("Bearer ").to_string(),
                "content-length" => length = value.parse().unwrap(),
                KEY_EPOCH_HEADER => key_epoch = value.parse().unwrap(),
                _ => {}
            }
        }
    }
    let mut body = vec![0; length];
    sock.read_exact(&mut body)?;
    let body = String::from_utf8_lossy(&body);

    relay.lock().unwrap().asked.push(Asked {
        at: Instant::now(),
        path: path.clone(),
        token: token.clone(),
    });
    if path == "/sync/stream" {
        return stream(sock.into_inner(), relay, &token);
    }
    while path == "/sync/pull" && relay.lock().unwrap().holds_pulls {
        std::thread::sleep(Duration::from_millis(10));
    }
    let (status, reply) = {
        let mut relay = relay.lock().unwrap();
        if path == "/account/keys" && token == relay.token {
            let answer = match relay.keys.front().cloned() {
                Some(a) if a.stays => a,
                Some(_) => relay.keys.pop_front().unwrap(),
                None => key_answer("404 Not Found", r#"{"code":"not_found","message":""}"#),
            };
            if let Some(epoch) = answer.then_changes_to {
                relay.key_epoch = epoch;
            }
            drop(relay);
            return write!(
                sock.get_mut(),
                "HTTP/1.1 {}\r\n{}connection: close\r\n\r\n{}",
                answer.status,
                answer.header,
                answer.body
            );
        }
        let (status, reply) = relay.reply(&path, &token, since, &body, key_epoch);
        (status.to_string(), reply.to_string())
    };
    write!(
        sock.get_mut(),
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{reply}",
        reply.len()
    )
}

/// An address where no connection comes about, and how often one was tried. Someone takes it and
/// hangs up before it is encrypted, which the app counts as no relay there. A closed port would
/// do the same, but Windows tries that for two seconds.
fn nobody() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}", listener.local_addr().unwrap());
    let tried = Arc::<AtomicUsize>::default();
    let count = tried.clone();
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            drop(sock);
            count.fetch_add(1, Ordering::SeqCst);
        }
    });
    (url, tried)
}

/// Stays open until the app hangs up, and tells it of each change stored meanwhile.
fn stream(mut sock: TcpStream, relay: &Shared, token: &str) -> std::io::Result<()> {
    let mut told = {
        let mut relay = relay.lock().unwrap();
        let refused = match () {
            () if token != relay.token => Some("401 Unauthorized"),
            () if relay.refuses_streams => Some("503 Service Unavailable"),
            () => None,
        };
        if let Some(status) = refused {
            drop(relay);
            return write!(
                sock,
                "HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
        }
        relay.open_streams += 1;
        relay.changes.len()
    };
    let ended = (|| {
        sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n")?;
        sock.set_read_timeout(Some(Duration::from_millis(20)))?;
        loop {
            match sock.read(&mut [0; 1]) {
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock) => {}
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut) => {}
                _ => return Ok(()),
            }
            let newest = relay.lock().unwrap().changes.len();
            if newest > told {
                told = newest;
                write!(sock, "event: wakeup\ndata: {newest}\n\n")?;
            }
        }
    })();
    relay.lock().unwrap().open_streams -= 1;
    ended
}

// ----- The device -----

/// Everything in memory.
#[derive(Default)]
struct Store {
    secrets: Mutex<BTreeMap<String, String>>,
    /// How often the saved device list was looked for.
    looked_for_anchors: AtomicUsize,
    session: Mutex<Option<Session>>,
    /// The sign-in can't be read.
    locked: AtomicBool,
}

impl SecretStore for Store {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        if account.starts_with(KEYCHAIN_ACCOUNT_ANCHOR_PREFIX) {
            self.looked_for_anchors.fetch_add(1, Ordering::SeqCst);
        }
        Ok(self.secrets.lock().unwrap().get(account).cloned())
    }
    fn set(&self, account: &str, value: &str) -> Result<(), String> {
        let mut secrets = self.secrets.lock().unwrap();
        secrets.insert(account.into(), value.into());
        Ok(())
    }
    fn delete(&self, account: &str, _reason: &str) -> Result<(), String> {
        self.secrets.lock().unwrap().remove(account);
        Ok(())
    }
}

impl SessionStore for Store {
    fn load_session_from_store(&self) -> Result<Option<Session>, String> {
        if self.locked.load(Ordering::SeqCst) {
            return Err("locked".into());
        }
        Ok(self.session.lock().unwrap().clone())
    }
    fn store_session_to_store(&self, s: &Session) -> Result<(), String> {
        self.store_session_to_store_locked(s)
    }
    fn store_session_to_store_locked(&self, s: &Session) -> Result<(), String> {
        *self.session.lock().unwrap() = Some(s.clone());
        Ok(())
    }
    fn clear_session_from_store(&self) -> Result<(), String> {
        *self.session.lock().unwrap() = None;
        Ok(())
    }
    fn log_session_boot_trace(&self, _read_error: bool) {}
}

type Renewal = RenewalHost<Store, fn(&Session, &str)>;

/// The file of a library before sync is turned on. Made once: each migration waits for the disk,
/// which is slow on Windows. Turning on sync gives each copy its own id.
fn plain_library() -> &'static [u8] {
    static FILE: OnceLock<Vec<u8>> = OnceLock::new();
    FILE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA synchronous=OFF").unwrap();
        yapstack_schema::run_migrations(
            &conn,
            &yapstack_schema::migrations(),
            &|_, _| Ok(()),
            |_, e| Err(e),
        )
        .unwrap();
        conn.close().unwrap();
        std::fs::read(&path).unwrap()
    })
}

/// A library that is ready to sync.
fn library(path: &Path) -> CrsqlDb {
    std::fs::write(path, plain_library()).unwrap();
    let db = CrsqlDb::open(path).unwrap();
    db.conn().execute_batch("PRAGMA synchronous=OFF").unwrap();
    conversion::convert_library(db.conn()).unwrap();
    db
}

fn tags(conn: &rusqlite::Connection) -> Vec<String> {
    let mut query = conn.prepare("SELECT id FROM tags ORDER BY id").unwrap();
    let rows = query.query_map([], |r| r.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

fn add_tag(db: &CrsqlDb, id: &str, name: &str) {
    db.conn()
        .execute("INSERT INTO tags (id, name) VALUES (?1, ?2)", [id, name])
        .unwrap();
}

struct ThisDevice {
    drain: DrainHandle,
    store: &'static Store,
    library: PathBuf,
    applied: Receiver<SyncAppliedEvent>,
    _dir: tempfile::TempDir,
    _alone: MutexGuard<'static, ()>,
}

/// Also when a test fails, so that its loop can't upset the next one.
impl Drop for ThisDevice {
    fn drop(&mut self) {
        self.drain.stop();
        nothing_from_before();
    }
}

/// The counter of the saved list, each time the app was told that the list was read. A panic in
/// the step itself would be lost with its task, so the tests look here.
static LIST_READS: Mutex<Vec<i64>> = Mutex::new(Vec::new());

fn list_reads() -> Vec<i64> {
    LIST_READS.lock().unwrap().clone()
}

fn after_list_read(s: Session) -> Background {
    Box::pin(async move {
        LIST_READS.lock().unwrap().push(s.roster_counter);
    })
}

fn nothing_from_before() {
    LIST_READS.lock().unwrap().clear();
    #[cfg(feature = "test-support")]
    skew_clock(Duration::ZERO);
    reset_published_lane_state(None);
    forget_key_state();
    *cred_cache().write().unwrap() = Default::default();
}

/// One test at a time.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    nothing_from_before();
    alone
}

/// This device with sync on, signed in with `token` at `url`.
fn signed_in(url: &str, token: &str) -> (&'static Renewal, Session) {
    let session = Session {
        server_url: url.into(),
        email: "loop@example.com".into(),
        vault_key_b64: B64.encode(KEY),
        epoch: 0,
        tenant_id: TENANT,
        bearer: token.into(),
        refresh_token: Some("refresh".into()),
        device_fingerprint: None,
        sync_enabled: true,
        client_id: THIS_DEVICE,
        device_sk_b64: B64.encode([7; 32]),
        salt_enc_b64: None,
        roster_counter: 0,
        roster_fingerprint: None,
        keyring_b64: None,
    };
    let on_refused: fn(&Session, &str) = |_, _| {};
    let renewal: &'static Renewal = Box::leak(Box::new(RenewalHost {
        store: Store::default(),
        timeout: Duration::from_secs(5),
        on_refused,
    }));
    store_session(&renewal.store, &session).unwrap();
    (renewal, session)
}

fn start(alone: MutexGuard<'static, ()>, url: &str, token: &str) -> ThisDevice {
    start_as(alone, signed_in(url, token), Duration::from_secs(60))
}

/// A held loop asks again after `recheck`.
fn start_as(
    alone: MutexGuard<'static, ()>,
    (renewal, session): (&'static Renewal, Session),
    recheck: Duration,
) -> ThisDevice {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("yapstack.db");
    add_tag(&library(&path), "this", "Work");
    let (tell, applied) = channel();
    let drain = spawn_drain(
        DrainHost {
            renewal,
            version: "1.0.0",
            removed_recheck: recheck,
            after_list_read,
        },
        move |event| {
            let _ = tell.send(event);
        },
        // No recordings here.
        || Ok((Arc::<AtomicBool>::default(), std::thread::spawn(|| {}))),
        path.clone(),
        session.server_url.clone(),
        session.bearer.clone(),
        TENANT,
        THIS_DEVICE,
    )
    .unwrap();
    ThisDevice {
        drain,
        store: &renewal.store,
        library: path,
        applied,
        _dir: dir,
        _alone: alone,
    }
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < PATIENCE, "never {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Also hurries the loop, so nobody waits for its next turn.
fn cycle_until(what: &str, done: impl Fn() -> bool) {
    wait_until(what, || {
        drain_wake().notify_one();
        done()
    });
}

fn normal() -> Relay {
    Relay {
        token: "access".into(),
        ..Default::default()
    }
}

fn up_to_date() -> bool {
    let progress = DRAIN_PROGRESS.get();
    progress.last_success.is_some() && progress.pending_entries == 0 && !progress.catching_up
}

/// A second device of the account sends a tag. Returns how many changes the relay has then.
fn another_device_sends_a_tag(url: &str, relay: &Shared, id: &str, name: &str) -> i64 {
    another_device_sends_under(url, relay, (&KEY, 0), id, name)
}

fn another_device_sends_under(
    url: &str,
    relay: &Shared,
    (key, epoch): (&[u8; 32], u32),
    id: &str,
    name: &str,
) -> i64 {
    let dir = tempfile::tempdir().unwrap();
    let db = library(&dir.path().join("other.db"));
    add_tag(&db, id, name);
    let cipher = ChangesetCipher::new(
        *key,
        epoch,
        TENANT,
        SYNC_SCHEMA_VERSION,
        CRSQLITE_ENGINE_VERSION,
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let report = rt
        .block_on(outbox::drain_once(
            db.conn(),
            &cipher,
            &HttpTransport::new(url, "access"),
            OTHER_DEVICE,
            SYNC_SCHEMA_VERSION as i32,
            CRSQLITE_ENGINE_VERSION as i32,
        ))
        .unwrap();
    assert!(report.pushed > 0, "{report:?}");
    relay.lock().unwrap().changes.len() as i64
}

// ----- What the loop must do -----

/// Turned off or signed out, nothing may stay connected under the old sign-in.
#[test]
fn nothing_listens_once_sync_is_stopped() {
    let alone = alone();
    let (url, relay) = serve(normal());
    let mut this = start(alone, &url, "access");
    wait_until("listening", || relay.lock().unwrap().open_streams == 1);

    this.drain.stop();
    wait_until("hung up", || relay.lock().unwrap().open_streams == 0);
    relay.lock().unwrap().asked.clear();
    // Longer than a dropped stream takes to come back.
    std::thread::sleep(SSE_BACKOFF_INITIAL + Duration::from_millis(500));
    assert!(relay.lock().unwrap().asked.is_empty());
}

/// A relay in trouble isn't asked for the stream every second, and the regular pulls go on.
#[test]
fn a_refused_stream_is_asked_for_less_and_less_often() {
    let alone = alone();
    let (url, relay) = serve(Relay {
        refuses_streams: true,
        ..normal()
    });
    let _this = start(alone, &url, "access");
    wait_until("asked three times, with pulls going on", || {
        let relay = relay.lock().unwrap();
        relay.times("/sync/stream") >= 3 && relay.times("/sync/pull") >= 2
    });

    let relay = relay.lock().unwrap();
    let streams = relay.asked.iter().filter(|a| a.path == "/sync/stream");
    let at: Vec<Instant> = streams.map(|a| a.at).collect();
    // Two seconds and then four, or with no growth one and one. Half of it is enough, because a
    // slow machine can note the first request late.
    let took = at[2] - at[0];
    assert!(took >= SSE_BACKOFF_INITIAL * 3, "{took:?}");
}

/// A device that was removed and signs in again starts afresh. With "removed" left over it would
/// hold still, and with an old error the status would be wrong.
#[test]
fn a_new_start_forgets_what_the_last_one_reported() {
    let alone = alone();
    REMOVED.set(true);
    DRAIN_HEALTH.set_if_changed(DrainHealth::AuthExpired);
    DRAIN_PROGRESS.set(DrainProgress {
        acked_this_session: 1_000,
        ..Default::default()
    });
    let (url, relay) = serve(normal());
    let _this = start(alone, &url, "access");
    wait_until("up to date", up_to_date);
    wait_until("listening", || relay.lock().unwrap().open_streams == 1);
    assert_eq!(DRAIN_HEALTH.get(), DrainHealth::Ok);
    assert!(DRAIN_PROGRESS.get().acked_this_session < 1_000);
}

/// An access token that ran out a minute ago.
fn ran_out() -> String {
    let claims = json!({ "exp": chrono::Utc::now().timestamp() - 60 }).to_string();
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!("h.{}.s", b64.encode(claims))
}

/// What the loop itself asked for with a token. The stream has a thread of its own, which takes
/// the saved token as it is.
fn asked_by_the_loop(relay: &Relay) -> Vec<(&str, &str)> {
    let asked = relay.asked.iter();
    let asked = asked.filter(|a| {
        a.path.starts_with("/sync/") && !matches!(&*a.path, "/sync/stream" | "/sync/info")
    });
    asked.map(|a| (&*a.path, &*a.token)).collect()
}

#[test]
fn a_token_that_ran_out_is_renewed_before_the_first_request() {
    let alone = alone();
    let (url, relay) = serve(Relay {
        token: "nothing yet".into(),
        renewals: vec!["renewed".into()],
        ..Default::default()
    });
    let this = start(alone, &url, &ran_out());
    wait_until("up to date", up_to_date);
    {
        let relay = relay.lock().unwrap();
        let asked = asked_by_the_loop(&relay);
        assert!(asked.iter().all(|(_, t)| *t == "renewed"), "{asked:?}");
        assert_eq!(relay.times("/auth/refresh"), 1);
    }
    let saved = load_session(this.store).unwrap().unwrap();
    assert_eq!(saved.bearer, "renewed");
}

/// Then the sign-in is over, and the loop asks for nothing with it.
#[test]
fn a_refused_renewal_at_the_start_ends_the_sign_in_at_once() {
    let alone = alone();
    let (url, relay) = serve(Relay {
        token: "another".into(),
        ..Default::default()
    });
    let this = start(alone, &url, &ran_out());
    wait_until("ended", || DRAIN_HEALTH.get() == DrainHealth::AuthExpired);
    let relay = relay.lock().unwrap();
    assert_eq!(asked_by_the_loop(&relay), []);
    assert_eq!(relay.times("/auth/refresh"), 1);
    let saved = load_session(this.store).unwrap().unwrap();
    assert_eq!((saved.bearer.as_str(), saved.refresh_token), ("", None));
}

/// After a sleep the status says how much there is to fetch before the first page is in, never
/// "up to date".
#[test]
fn after_a_sleep_it_says_catching_up_before_the_first_page() {
    let alone = alone();
    let (url, relay) = serve(normal());
    let _this = start(alone, &url, "access");
    wait_until("up to date", up_to_date);

    // As if its wait had begun two minutes ago. It can't take a turn meanwhile.
    wait_until("waiting for its next turn", || {
        let mut relay = relay.lock().unwrap();
        let since = DRAIN_IDLE_SINCE_MS.load(Ordering::SeqCst);
        let slept = since > 0
            && DRAIN_IDLE_SINCE_MS
                .compare_exchange(since, since - 120_000, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok();
        if slept {
            (relay.holds_pulls, relay.says_newest) = (true, Some(relay.changes.len() + 40));
        }
        slept
    });
    drain_wake().notify_one();
    wait_until("catching up", || {
        let progress = DRAIN_PROGRESS.get();
        progress.catching_up && progress.pull_behind == 40
    });

    {
        let mut relay = relay.lock().unwrap();
        (relay.holds_pulls, relay.says_newest) = (false, None);
    }
    cycle_until("up to date again", up_to_date);
}

/// What was held back because of another device is tried again once that device has updated.
#[cfg(feature = "test-support")]
#[test]
fn a_request_to_try_a_refused_level_again_reaches_the_loop() {
    let alone = alone();
    let (url, _relay) = serve(normal());
    let _this = start(alone, &url, "access");
    wait_until("up to date", up_to_date);
    CAPABILITY_RESETS.request_raise_backoff_reset();
    cycle_until("taken", || !CAPABILITY_RESETS.pending());
}

/// The same tag made on two devices becomes one, and the app is told that something came in.
/// The relay's wake-ups are compared with how far this device has got.
#[test]
fn a_change_from_another_device_is_merged_tidied_and_announced() {
    let alone = alone();
    let (url, relay) = serve(normal());
    let this = start(alone, &url, "access");
    // The first cycle tidies in any case. After this only a merge makes it do so again.
    wait_until("up to date", up_to_date);
    wait_until("listening", || relay.lock().unwrap().open_streams == 1);
    // Its own changes come back from the relay, and count.
    while this.applied.try_recv().is_ok() {}

    let newest = another_device_sends_a_tag(&url, &relay, "other", "Work");
    let event = this.applied.recv_timeout(PATIENCE).expect("announced");
    assert!(event.applied > 0);
    let conn = CrsqlDb::open(&this.library).unwrap();
    wait_until("one tag", || tags(conn.conn()).len() == 1);
    cycle_until("up to date again", up_to_date);
    // Compared with what the relay has at that moment: tidying up sends changes too. So the
    // relay's newest change isn't worth waking up for, and the next one is.
    cycle_until("where the relay is", || {
        let there = relay.lock().unwrap().changes.len() as i64;
        let here = pull_watermark_pub().load(Ordering::SeqCst);
        there >= newest && !should_wake(there, here) && should_wake(there + 1, here)
    });
}

/// The list the relay has: this device, signed with the account's key.
fn signed_list() -> Value {
    list_signed_with(&KEY, 0)
}

fn this_devices_key() -> [u8; 32] {
    SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes()
}

fn roster(epoch: u32, counter: u64) -> SignedRoster {
    SignedRoster {
        version: 1,
        tenant_id: TENANT,
        vault_key_epoch: epoch,
        counter,
        devices: vec![RosterDeviceEntry {
            client_id: THIS_DEVICE,
            ed25519_pub: B64.encode(this_devices_key()),
            label: "This".into(),
            added_at: "2026-12-31T00:00:00Z".into(),
        }],
    }
}

fn list_signed_with(key: &[u8; 32], epoch: u32) -> Value {
    let counter = u64::from(epoch) + 1;
    let (device_list, signature, _) = sign_roster_for_upload(&roster(epoch, counter), key).unwrap();
    json!({
        "device_list": device_list, "signature": signature, "counter": counter,
        "vault_key_epoch": epoch, "envelopes": [],
    })
}

/// What the relay says while the account has this device's key.
fn right_key() -> KeyAnswer {
    key_answer("200 OK", signed_list())
}

/// What it says when another key signed the list, although the account never changed its key.
fn another_key() -> KeyAnswer {
    KeyAnswer {
        stays: true,
        ..key_answer("200 OK", list_signed_with(&[2; 32], 0))
    }
}

fn asked_to_send(relay: &Shared) -> usize {
    let relay = relay.lock().unwrap();
    SENDING.iter().map(|path| relay.times(path)).sum()
}

/// For as long as cycles take that would otherwise follow each other.
fn nothing_is_sent(relay: &Shared) {
    let before = asked_to_send(relay);
    for _ in 0..50 {
        drain_wake().notify_one();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(asked_to_send(relay), before);
    assert!(!key_lets_lanes_run());
}

/// CRYPTO_SPEC §16.9. It costs one request, once.
#[test]
fn the_key_is_checked_once_before_anything_is_sent() {
    let alone = alone();
    let (url, relay) = serve(Relay {
        keys: [right_key()].into(),
        ..normal()
    });
    let _this = start(alone, &url, "access");
    cycle_until("up to date", up_to_date);
    assert!(key_lets_lanes_run());
    let cycles = asked_to_send(&relay);
    cycle_until("more cycles", || asked_to_send(&relay) > cycles + 2);
    let relay = relay.lock().unwrap();
    assert_eq!(relay.times("/account/keys"), 1);
    let first = |path: &str| relay.asked.iter().position(|a| a.path == path).unwrap();
    assert!(SENDING
        .iter()
        .all(|path| first(path) > first("/account/keys")));
}

/// Another key than this device's signed the list, and there is no change to follow. Nothing is
/// sent or pulled until the relay's answer fits again.
#[test]
fn a_list_signed_by_another_key_holds_the_loop() {
    let alone = alone();
    let (url, relay) = serve(Relay {
        keys: [another_key()].into(),
        ..normal()
    });
    let recheck = Duration::from_millis(300);
    let _this = start_as(alone, signed_in(&url, "access"), recheck);
    wait_until("stopped", || key_stop() == Some(KeyStopKind::ListDoesntFit));
    nothing_is_sent(&relay);
    assert_eq!(asked_to_send(&relay), 0);
    assert!(!up_to_date());
    assert_eq!(DRAIN_HEALTH.get(), DrainHealth::Ok, "the stop says it");
    wait_until("asked again", || {
        relay.lock().unwrap().times("/account/keys") >= 3
    });

    relay.lock().unwrap().keys = [right_key()].into();
    wait_until("up to date", up_to_date);
    assert_eq!(key_stop(), None);
    assert!(key_lets_lanes_run());
}

/// None of these says that the account has another key, so none of them stops sync as one. What
/// says nothing is asked again within the time a failed pull takes, and the rest goes on at once.
#[test]
fn no_answer_and_no_list_are_no_other_key() {
    let bare_404 = KeyAnswer {
        stays: true,
        ..key_answer("404 Not Found", "404 page not found")
    };
    let mut cut_off = signed_list().to_string();
    cut_off.truncate(cut_off.len() / 2);
    let mut malformed = signed_list();
    malformed["signature"] = json!("no base64!");
    let cases: [(&str, Vec<KeyAnswer>, bool); 7] = [
        ("no saved list", vec![], false),
        ("a relay without the route", vec![bare_404], false),
        ("429", vec![key_answer("429 Too Many Requests", "{}")], true),
        (
            "500",
            vec![key_answer("500 Internal Server Error", "")],
            true,
        ),
        ("503", vec![key_answer("503 Service Unavailable", "")], true),
        (
            "a cut-off answer",
            vec![key_answer("200 OK", cut_off)],
            true,
        ),
        (
            "a signature that is none",
            vec![key_answer("200 OK", malformed)],
            false,
        ),
    ];
    for (case, answers, asks_again) in cases {
        let alone = alone();
        let (url, relay) = serve(Relay {
            keys: answers.into(),
            ..normal()
        });
        let _this = start(alone, &url, "access");
        wait_until(case, || {
            assert_eq!(key_stop(), None, "{case}");
            up_to_date()
        });
        let relay = relay.lock().unwrap();
        let asked = relay.asked.iter().filter(|a| a.path == "/account/keys");
        let at: Vec<Instant> = asked.map(|a| a.at).collect();
        assert_eq!(at.len(), 1 + usize::from(asks_again), "{case}");
        if asks_again {
            let pause = at[1] - at[0];
            let usual = DRAIN_INTERVAL..DRAIN_INTERVAL * 2;
            assert!(usual.contains(&pause), "{case}: {pause:?}");
        }
    }
}

/// The relay's word counts, also when there is something to send.
#[test]
fn a_relay_that_asks_for_time_gets_it() {
    let alone = alone();
    let (url, relay) = serve(Relay {
        keys: [KeyAnswer {
            header: "retry-after: 2\r\n",
            ..key_answer("429 Too Many Requests", "{}")
        }]
        .into(),
        ..normal()
    });
    let _this = start(alone, &url, "access");
    wait_until("asked", || {
        relay.lock().unwrap().times("/account/keys") == 1
    });
    assert!(!key_lets_lanes_run(), "nothing is known yet");
    cycle_until("asked again", || {
        relay.lock().unwrap().times("/account/keys") == 2
    });
    {
        let relay = relay.lock().unwrap();
        let mut asked = relay.asked.iter().filter(|a| a.path == "/account/keys");
        let (first, second) = (asked.next().unwrap().at, asked.next().unwrap().at);
        let waited = second - first;
        assert!(waited >= Duration::from_secs(2), "{waited:?}");
        assert!(waited < DRAIN_INTERVAL, "no longer than asked: {waited:?}");
    }
    cycle_until("up to date", up_to_date);
}

/// The key is the account's and nothing has to be saved, so sync goes on with what is in memory.
#[test]
fn a_sign_in_that_cannot_be_read_again_is_no_other_key() {
    let alone = alone();
    let (url, _relay) = serve(Relay {
        keys: [KeyAnswer {
            stays: true,
            ..right_key()
        }]
        .into(),
        ..normal()
    });
    let signed_in = signed_in(&url, "access");
    signed_in.0.store.locked.store(true, Ordering::SeqCst);
    let _this = start_as(alone, signed_in, Duration::from_secs(60));
    cycle_until("up to date", up_to_date);
    assert_eq!(key_stop(), None);
}

/// A restored relay has an older list under the same key. Sync goes on, because it puts back what
/// the relay lost. That doesn't end a stop.
#[test]
fn an_older_list_under_the_right_key_stops_nothing_and_ends_no_stop() {
    for stopped in [false, true] {
        let alone = alone();
        let (url, relay) = serve(Relay {
            keys: [KeyAnswer {
                stays: true,
                ..right_key()
            }]
            .into(),
            ..normal()
        });
        let signed_in = signed_in(&url, "access");
        let store = &signed_in.0.store;
        let newer = roster(0, 9);
        let mut saved = signed_in.1.clone();
        (saved.roster_counter, saved.roster_fingerprint) = (9, Some("newer".into()));
        store_anchor(store, &saved, Some(&newer)).unwrap();
        if stopped {
            relay.lock().unwrap().keys.push_front(KeyAnswer {
                stays: false,
                ..another_key()
            });
            find_the_stop(store);
        }
        let _this = start_as(alone, signed_in, Duration::from_millis(300));
        if stopped {
            wait_until("asked again", || {
                relay.lock().unwrap().times("/account/keys") >= 3
            });
            nothing_is_sent(&relay);
        } else {
            cycle_until("up to date", up_to_date);
        }
        assert_eq!(key_stop().is_some(), stopped);
    }
}

/// As a command finds it.
fn find_the_stop(store: &'static Store) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let Err(e) = rt.block_on(follow_with_saved_lists(store)) else {
        panic!("it was taken");
    };
    assert_eq!(e, FollowError::NoChange(RotationError::ListSignature));
    assert!(key_stop().is_some());
}

/// A command can find the stop while the loop runs, and another one can end it. Then the loop goes
/// on without waiting for its next turn, and checks the key again first.
#[test]
fn a_running_loop_obeys_a_stop_and_goes_on_when_it_ends() {
    let alone = alone();
    let (url, relay) = serve(normal());
    let this = start(alone, &url, "access");
    cycle_until("up to date", up_to_date);
    relay.lock().unwrap().keys = [another_key()].into();
    find_the_stop(this.store);
    assert!(!key_lets_lanes_run(), "also before the loop looks again");
    let asked = || relay.lock().unwrap().times("/account/keys");
    cycle_until("held", || asked() == 3);
    nothing_is_sent(&relay);

    let pulls = asked_to_send(&relay);
    relay.lock().unwrap().keys = [right_key()].into();
    clear_key_stop();
    // The next turn of a held loop is a minute away.
    wait_until("going on", || asked_to_send(&relay) > pulls);
    assert_eq!(asked(), 4);
}

/// The relay went back to before a change of the key. Nothing of this device's may go there.
#[test]
fn a_relay_on_an_earlier_key_holds_the_loop() {
    let alone = alone();
    let (url, relay) = serve(Relay {
        keys: [KeyAnswer {
            stays: true,
            ..right_key()
        }]
        .into(),
        ..normal()
    });
    let _this = start_as(alone, after_a_change(&url), Duration::from_secs(60));
    wait_until("stopped", || key_stop() == Some(KeyStopKind::RelayWentBack));
    nothing_is_sent(&relay);
    assert_eq!(asked_to_send(&relay), 0);
}

const NEW_KEY: [u8; 32] = [3; 32];

/// Signed in after the key changed from [`KEY`] to [`NEW_KEY`], and the earlier one is gone, as
/// an older app leaves it.
fn after_a_change(url: &str) -> (&'static Renewal, Session) {
    let (renewal, mut session) = signed_in(url, "access");
    (session.vault_key_b64, session.epoch) = (B64.encode(NEW_KEY), 1);
    store_session(&renewal.store, &session).unwrap();
    (renewal, session)
}

/// The relay's list and keys after the account's key changed from [`KEY`] to [`NEW_KEY`]. With
/// `envelope`, for this device that hasn't followed yet.
fn changed(envelope: bool) -> KeyAnswer {
    changed_to(1, envelope)
}

fn key_number(epoch: u32) -> [u8; 32] {
    match epoch {
        0 => KEY,
        1 => NEW_KEY,
        _ => [10 + epoch as u8; 32],
    }
}

/// The same after the change to key number `epoch` from the one before it.
fn changed_to(epoch: u32, envelope: bool) -> KeyAnswer {
    let mut keyring = Keyring::new();
    for earlier in 0..epoch {
        keyring.add(earlier, &key_number(earlier));
    }
    let account = TENANT.as_bytes();
    let (before, key) = (epoch - 1, key_number(epoch));
    let mut answer = list_signed_with(&key, epoch);
    answer["wrapped_keyring"] = json!(B64.encode(keyring.seal(&key, account, epoch).unwrap()));
    if envelope {
        let me = Recipient {
            client_id: THIS_DEVICE.as_bytes(),
            public_key: &this_devices_key(),
        };
        let sealed = seal_envelope(account, before, &key_number(before), &key, &me).unwrap();
        answer["envelopes"] = json!([{
            "from_epoch": before, "to_epoch": epoch, "envelope": B64.encode(sealed),
        }]);
    }
    key_answer("200 OK", answer)
}

/// The account's key changes while this device runs. Asked once more, the relay says that the
/// device is on it.
fn change_the_key(relay: &Shared) {
    change_the_key_unnoticed(relay);
    relay.lock().unwrap().key_epoch = 1;
}

/// The same while no push or pull names the new number yet.
fn change_the_key_unnoticed(relay: &Shared) {
    let mut relay = relay.lock().unwrap();
    let then = KeyAnswer {
        stays: true,
        ..changed(false)
    };
    relay.keys = [changed(true), then].into();
    relay.list = Some(list_signed_with(&NEW_KEY, 1));
}

/// This device, up to date under the first key and with a saved list, as every sign-in has it.
fn running(relay: Relay) -> (ThisDevice, String, Shared) {
    let alone = alone();
    let (url, relay) = serve(relay);
    let signed_in = signed_in(&url, "access");
    store_anchor(&signed_in.0.store, &signed_in.1, Some(&roster(0, 0))).unwrap();
    let this = start_as(alone, signed_in, Duration::from_secs(60));
    cycle_until("up to date", up_to_date);
    (this, url, relay)
}

fn key_checks(relay: &Shared) -> Vec<Instant> {
    let relay = relay.lock().unwrap();
    let asked = relay.asked.iter().filter(|a| a.path == "/account/keys");
    asked.map(|a| a.at).collect()
}

fn is_on_the_new_key(this: &ThisDevice) -> bool {
    is_on_key(this, 1)
}

fn is_on_key(this: &ThisDevice, epoch: u32) -> bool {
    let saved = load_session(this.store).unwrap().unwrap();
    saved.epoch == epoch && saved.vault_key_b64 == B64.encode(key_number(epoch))
}

/// Nobody notices: no error, and no wait for the loop's next turn.
#[test]
fn a_change_while_the_loop_runs_is_followed_at_once() {
    let (this, url, relay) = running(normal());
    // Until no wake is left from before, so that only the loop itself can hurry.
    std::thread::sleep(Duration::from_secs(1));
    change_the_key(&relay);
    // The relay's stream wakes the loop, once.
    another_device_sends_under(&url, &relay, (&NEW_KEY, 1), "other", "After the change");
    let woken = Instant::now();
    wait_until("their note", || {
        let conn = CrsqlDb::open(&this.library).unwrap();
        assert_eq!(DRAIN_HEALTH.get(), DrainHealth::Ok);
        tags(conn.conn()) == ["other", "this"]
    });
    assert!(woken.elapsed() < DRAIN_INTERVAL, "it waited");
    assert!(is_on_the_new_key(&this));
    assert_eq!(key_checks(&relay).len(), 2);
    assert!(key_lets_lanes_run());

    // What this device writes now arrives under the new key.
    let before = relay.lock().unwrap().changes.len();
    add_tag(&CrsqlDb::open(&this.library).unwrap(), "later", "Later");
    cycle_until("sent", || relay.lock().unwrap().changes.len() > before);
}

/// Waits as a recording does whose key this device doesn't have. Returns how long.
fn wait_for_a_key() -> Duration {
    let started = Instant::now();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(keys_compared_again());
    started.elapsed()
}

const AT_ONCE: Duration = Duration::from_millis(500);

/// Several recordings that miss a key together are one question, and the next ones none.
#[test]
fn recordings_without_their_key_have_the_keys_compared_once() {
    let (this, _, relay) = running(normal());
    // Until no wake is left from before.
    std::thread::sleep(Duration::from_secs(1));
    change_the_key(&relay);
    let waiting = [(); 3].map(|()| {
        std::thread::spawn(|| {
            let waited = wait_for_a_key();
            (waited, load_key_number())
        })
    });
    for one in waiting {
        let (waited, key) = one.join().unwrap();
        assert!(waited < Duration::from_secs(2), "{waited:?}");
        assert_eq!(key, 1, "it went on before the key was here");
    }
    assert!(is_on_the_new_key(&this));
    assert!(wait_for_a_key() < AT_ONCE);
    assert_eq!(key_checks(&relay).len(), 2);
}

/// The number of the key that a part of the app reads now.
fn load_key_number() -> u32 {
    let cache = cred_cache().read().unwrap();
    cache.session.as_ref().unwrap().epoch
}

/// No answer can come then, so the app says at once that the key isn't here.
#[test]
fn nobody_waits_for_a_key_while_sync_is_stopped_or_offline() {
    let (this, _, relay) = running(normal());
    std::thread::sleep(Duration::from_secs(1));
    for health in [
        DrainHealth::Unreachable(String::new()),
        DrainHealth::AuthExpired,
    ] {
        DRAIN_HEALTH.set(health);
        assert!(wait_for_a_key() < AT_ONCE);
    }
    DRAIN_HEALTH.set(DrainHealth::Ok);
    REMOVED.set(true);
    assert!(wait_for_a_key() < AT_ONCE);
    REMOVED.set(false);
    assert_eq!(key_checks(&relay).len(), 1);

    relay.lock().unwrap().keys = [another_key()].into();
    find_the_stop(this.store);
    cycle_until("held", || key_checks(&relay).len() == 3);
    assert!(wait_for_a_key() < AT_ONCE);
    assert_eq!(key_checks(&relay).len(), 3);
}

/// The relay's word counts here too, and nobody waits longer than a failed pull would take.
#[test]
fn waiting_for_a_key_ends_while_the_relay_asks_for_time() {
    let alone = alone();
    let (url, relay) = serve(Relay {
        keys: [KeyAnswer {
            header: "retry-after: 30\r\n",
            ..key_answer("429 Too Many Requests", "{}")
        }]
        .into(),
        ..normal()
    });
    let _this = start(alone, &url, "access");
    wait_until("asked", || key_checks(&relay).len() == 1);
    std::thread::sleep(Duration::from_millis(500));
    let waited = wait_for_a_key();
    let limit = DRAIN_INTERVAL - AT_ONCE..DRAIN_INTERVAL + AT_ONCE;
    assert!(limit.contains(&waited), "{waited:?}");
    assert!(wait_for_a_key() < AT_ONCE, "once for all of them");
    assert_eq!(key_checks(&relay).len(), 1);
}

/// The same when the change is met after a renewal of the sign-in, in the second try of a cycle.
#[test]
fn a_change_met_after_a_renewal_is_followed_too() {
    let (this, _, relay) = running(normal());
    change_the_key(&relay);
    {
        let mut relay = relay.lock().unwrap();
        relay.token = "another".into();
        relay.renewals = vec!["renewed".into()];
    }
    cycle_until("followed", || is_on_the_new_key(&this));
    cycle_until("lanes", key_lets_lanes_run);
    assert_eq!(relay.lock().unwrap().times("/auth/refresh"), 1);
    assert_eq!(DRAIN_HEALTH.get(), DrainHealth::Ok);
}

/// The key can change between the check and the cycle right after it. That is no contradiction,
/// however often the relay gave no answer before.
#[test]
fn a_change_right_after_the_check_is_followed() {
    for failed_asks in 0..4 {
        let alone = alone();
        let mut keys = vec![key_answer("503 Service Unavailable", ""); failed_asks];
        keys.extend([
            KeyAnswer {
                then_changes_to: Some(1),
                ..right_key()
            },
            changed(true),
            KeyAnswer {
                stays: true,
                ..changed(false)
            },
        ]);
        let (url, _relay) = serve(Relay {
            keys: keys.into(),
            ..normal()
        });
        let this = start(alone, &url, "access");
        cycle_until("followed", || {
            assert_eq!(key_stop(), None, "after {failed_asks} failed asks");
            is_on_the_new_key(&this) && up_to_date()
        });
        assert_eq!(DRAIN_HEALTH.get(), DrainHealth::Ok);
    }
}

/// As when several devices are removed one after the other: the next change comes before the cycle
/// after each check.
#[test]
fn changes_close_together_are_all_followed() {
    let (this, _, relay) = running(normal());
    {
        let mut relay = relay.lock().unwrap();
        relay.key_epoch = 1;
        let then = |epoch, next| KeyAnswer {
            then_changes_to: next,
            ..changed_to(epoch, true)
        };
        relay.keys = [then(1, Some(2)), then(2, Some(3)), then(3, None)].into();
    }
    drain_wake().notify_one();
    // Not hurried, so that an error would stay long enough to be seen.
    wait_until("followed", || {
        assert_eq!(key_stop(), None);
        assert_eq!(DRAIN_HEALTH.get(), DrainHealth::Ok);
        is_on_key(&this, 3) && key_lets_lanes_run() && up_to_date()
    });
    assert_eq!(key_checks(&relay).len(), 1 + 3);
}

/// Two contradictions with a cycle between them in which the relay agreed are not "keeps naming".
#[test]
fn a_cycle_that_agrees_ends_the_run_of_contradictions() {
    let then = |epoch| KeyAnswer {
        then_changes_to: Some(epoch),
        ..right_key()
    };
    let alone = alone();
    let (url, relay) = serve(Relay {
        keys: [then(1), then(0)].into(),
        ..normal()
    });
    let _this = start(alone, &url, "access");
    for checks in [2, 4] {
        cycle_until("they agree", || {
            assert_eq!(key_stop(), None);
            key_checks(&relay).len() == checks && key_lets_lanes_run() && up_to_date()
        });
        let mut relay = relay.lock().unwrap();
        relay.key_epoch = 1;
        relay.keys = [right_key(), then(0)].into();
    }
}

/// The relay answered, so only the stop is shown, whichever request led to it.
#[test]
fn a_stop_ends_the_error_of_failed_asks() {
    let agreeing = KeyAnswer {
        stays: true,
        ..right_key()
    };
    for (answer, named, stop) in [
        (another_key(), 0, KeyStopKind::ListDoesntFit),
        (agreeing, 1, KeyStopKind::NotConfirmed),
    ] {
        let alone = alone();
        let no_answer = key_answer("503 Service Unavailable", "");
        let (url, _relay) = serve(Relay {
            keys: [no_answer.clone(), no_answer, answer].into(),
            key_epoch: named,
            ..normal()
        });
        let _this = start(alone, &url, "access");
        wait_until("the error", || DRAIN_HEALTH.get() != DrainHealth::Ok);
        cycle_until("only the stop", || {
            key_stop() == Some(stop) && DRAIN_HEALTH.get() == DrainHealth::Ok
        });
    }
}

/// A relay can name another number in every page than the one it gives the key for. After two
/// cycles sync stops with the sentence that fits, and the relay is asked once in each recheck.
#[test]
fn a_relay_that_contradicts_itself_stops_sync() {
    for (named, given, stop) in [
        (1, 0, KeyStopKind::NotConfirmed),
        (0, 1, KeyStopKind::RelayWentBack),
    ] {
        let alone = alone();
        let (url, relay) = serve(Relay {
            keys: [KeyAnswer {
                stays: true,
                ..if given == 0 {
                    right_key()
                } else {
                    changed(false)
                }
            }]
            .into(),
            key_epoch: named,
            ..normal()
        });
        let signed_in = if given == 0 {
            signed_in(&url, "access")
        } else {
            after_a_change(&url)
        };
        let _this = start_as(alone, signed_in, Duration::from_secs(60));
        wait_until("stopped", || {
            assert_eq!(DRAIN_HEALTH.get(), DrainHealth::Ok, "the stop says it");
            key_stop().is_some()
        });
        assert_eq!(key_stop(), Some(stop));
        assert_eq!(key_checks(&relay).len(), 2);
        nothing_is_sent(&relay);

        // Once the relay agrees with itself, sync goes on.
        relay.lock().unwrap().key_epoch = given;
        clear_key_stop();
        cycle_until("up to date", up_to_date);
        assert_eq!(key_stop(), None);
    }
}

/// The relay goes back to before the change while the loop runs, so it names a lower number.
#[test]
fn a_running_loop_stops_when_the_relay_goes_back() {
    let alone = alone();
    let (url, relay) = serve(Relay {
        keys: [changed(false)].into(),
        key_epoch: 1,
        ..normal()
    });
    let _this = start_as(alone, after_a_change(&url), Duration::from_secs(60));
    cycle_until("up to date", up_to_date);
    {
        let mut relay = relay.lock().unwrap();
        relay.key_epoch = 0;
        let back = KeyAnswer {
            stays: true,
            ..right_key()
        };
        relay.keys = [back].into();
    }
    drain_wake().notify_one();
    wait_until("stopped", || {
        assert_eq!(DRAIN_HEALTH.get(), DrainHealth::Ok, "the stop says it");
        key_stop().is_some()
    });
    assert_eq!(key_stop(), Some(KeyStopKind::RelayWentBack));
    nothing_is_sent(&relay);
}

/// A command followed the change first. Nothing but the saved sign-in tells the loop.
#[test]
fn the_loop_notices_that_a_command_followed() {
    let (this, _, relay) = running(normal());
    // Until no wake is left from before, so that the command is first.
    std::thread::sleep(Duration::from_secs(1));
    change_the_key_unnoticed(&relay);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert!(rt.block_on(follow_with_saved_lists(this.store)).is_ok());
    assert!(is_on_the_new_key(&this));
    let before = {
        let mut relay = relay.lock().unwrap();
        relay.key_epoch = 1;
        relay.asked.len()
    };
    let sent = asked_to_send(&relay);
    cycle_until("more cycles", || asked_to_send(&relay) > sent + 2);
    assert_eq!(key_checks(&relay).len(), 3, "start, command, loop");
    // After a push or pull under the old key, the relay's answer would have told the loop.
    let relay = relay.lock().unwrap();
    let mut asked = relay.asked[before..].iter().map(|a| &*a.path);
    let first = asked.find(|path| *path == "/account/keys" || SENDING.contains(path));
    assert_eq!(first, Some("/account/keys"));
}

/// The relay lost changes while the loop runs. This device sends them back, but only once it knows
/// that its key is still the account's: another one can have the same number (CRYPTO_SPEC §16.9).
#[test]
fn changes_the_relay_lost_go_back_only_under_the_accounts_key() {
    for (answer, stop) in [
        (right_key(), None),
        (another_key(), Some(KeyStopKind::ListDoesntFit)),
    ] {
        let (this, _, relay) = running(normal());
        let here = CrsqlDb::open(&this.library).unwrap();
        let sent = || relay.lock().unwrap().changes.len();
        let before = sent();
        add_tag(&here, "lost", "Lost");
        cycle_until("sent", || sent() > before && up_to_date());
        let checks = key_checks(&relay).len();

        {
            let mut relay = relay.lock().unwrap();
            relay.changes.clear();
            relay.keys = [KeyAnswer {
                stays: true,
                ..answer
            }]
            .into();
        }
        add_tag(&here, "new", "New");
        if stop.is_none() {
            // The new tag, and what was lost.
            cycle_until("sent back", || sent() > 1 && up_to_date());
            assert_eq!(key_checks(&relay).len(), checks + 1);
        } else {
            cycle_until("stopped", || key_stop().is_some());
            nothing_is_sent(&relay);
            assert_eq!(sent(), 1, "only the new tag, from before the check");
        }
        assert_eq!(key_stop(), stop);
        assert_eq!(DRAIN_HEALTH.get(), DrainHealth::Ok);
    }
}

/// The keys are compared at once then, and that the sending back has to wait is no failed turn:
/// with the failed question after it, it isn't the second in a row.
#[test]
fn waiting_to_send_back_what_the_relay_lost_is_short_and_no_error() {
    let (this, _, relay) = running(normal());
    let here = CrsqlDb::open(&this.library).unwrap();
    let sent = || relay.lock().unwrap().changes.len();
    let before = sent();
    add_tag(&here, "lost", "Lost");
    cycle_until("sent", || sent() > before && up_to_date());
    // Until no wake is left from before, so that only the loop itself can hurry.
    std::thread::sleep(Duration::from_secs(1));
    let checks = key_checks(&relay).len();
    {
        let mut relay = relay.lock().unwrap();
        relay.changes.clear();
        relay.keys = [key_answer("503 Service Unavailable", ""), right_key()].into();
    }
    add_tag(&here, "new", "New");
    wait_until("sent back", || {
        assert_eq!(DRAIN_HEALTH.get(), DrainHealth::Ok);
        sent() > 1 && up_to_date()
    });
    let asked = key_checks(&relay);
    assert_eq!(asked.len(), checks + 2);
    let relay = relay.lock().unwrap();
    let pulls = relay.asked.iter().filter(|a| a.path == "/sync/pull");
    let met = pulls.map(|a| a.at).filter(|at| *at < asked[checks]).max();
    let waited = asked[checks] - met.unwrap();
    assert!(waited < Duration::from_secs(2), "{waited:?}");
}

/// The list read that runs every 15 minutes finds a list another key signed. No page says so.
#[cfg(feature = "test-support")]
#[test]
fn a_list_read_that_meets_another_key_makes_the_loop_ask() {
    // Older than the list of the change.
    let (device_list, signature, _) = sign_roster_for_upload(&roster(0, 0), &KEY).unwrap();
    let (this, _, relay) = running(Relay {
        list: Some(json!({
            "device_list": device_list, "signature": signature, "counter": 0,
            "vault_key_epoch": 0, "envelopes": [],
        })),
        ..normal()
    });
    cycle_until("the first read", || !list_reads().is_empty());
    change_the_key_unnoticed(&relay);
    skew_clock(LIST_WATCH_INTERVAL);
    cycle_until("followed", || is_on_the_new_key(&this));
}

/// The relay was restored and the key changed again, so another key has a lower number than this
/// device's, or the same one. After a sign-in in place the running loop goes on under it
/// (CRYPTO_SPEC §16.9).
#[test]
fn a_running_loop_goes_to_another_key_with_a_lower_or_the_same_number() {
    const THIRD_KEY: [u8; 32] = [4; 32];
    for epoch in [0, 1] {
        let alone = alone();
        let (url, relay) = serve(Relay {
            keys: [changed(false)].into(),
            key_epoch: 1,
            ..normal()
        });
        let (renewal, mut session) = after_a_change(&url);
        let this = start_as(alone, (renewal, session.clone()), Duration::from_secs(60));
        cycle_until("up to date", up_to_date);

        (session.vault_key_b64, session.epoch) = (B64.encode(THIRD_KEY), epoch);
        let mut answer = list_signed_with(&THIRD_KEY, epoch);
        if epoch > 0 {
            let mut keyring = Keyring::new();
            keyring.add(0, &KEY);
            let sealed = keyring.seal(&THIRD_KEY, TENANT.as_bytes(), epoch).unwrap();
            answer["wrapped_keyring"] = json!(B64.encode(sealed));
        }
        let before = {
            let mut relay = relay.lock().unwrap();
            relay.key_epoch = epoch;
            relay.keys = [key_answer("200 OK", answer)].into();
            store_session(&renewal.store, &session).unwrap();
            relay.changes.len()
        };
        add_tag(&CrsqlDb::open(&this.library).unwrap(), "later", "Later");
        // The relay takes it only under its own number.
        cycle_until("sent", || relay.lock().unwrap().changes.len() > before);
        assert_eq!(key_stop(), None);
        let sent = relay.lock().unwrap().changes.last().unwrap().clone();
        let blob = B64.decode(sent["ciphertext"].as_str().unwrap()).unwrap();
        let third = ChangesetCipher::new(
            THIRD_KEY,
            epoch,
            TENANT,
            SYNC_SCHEMA_VERSION,
            CRSQLITE_ENGINE_VERSION,
        );
        let seq = sent["client_seq"].as_i64().unwrap();
        assert!(third.decrypt(THIS_DEVICE, seq, &blob).is_ok(), "{epoch}");
    }
}

/// Signing out deletes this device's keys, and a relay that went back doesn't have the newer ones.
/// So the app has to warn before it could ask the relay, and whenever it was told so.
#[test]
fn signing_out_warns_until_the_relay_has_confirmed_a_changed_key() {
    let alone = alone();
    let (url, relay) = serve(Relay {
        keys: [key_answer("503 Service Unavailable", ""), changed(false)].into(),
        key_epoch: 1,
        ..normal()
    });
    let (renewal, session) = after_a_change(&url);
    let first_key = Session {
        epoch: 0,
        keyring_b64: None,
        ..session.clone()
    };
    assert!(signing_out_may_delete_keys(&session));
    assert!(!signing_out_may_delete_keys(&first_key));
    let _this = start_as(alone, (renewal, session.clone()), Duration::from_secs(60));
    wait_until("no answer", || key_checks(&relay).len() == 1);
    assert!(signing_out_may_delete_keys(&session));
    cycle_until("up to date", up_to_date);
    assert!(!signing_out_may_delete_keys(&session));

    relay.lock().unwrap().keys = [right_key()].into();
    relay.lock().unwrap().key_epoch = 0;
    cycle_until("stopped", || key_stop().is_some());
    assert!(signing_out_may_delete_keys(&session));

    forget_key_state();
    assert!(
        signing_out_may_delete_keys(&session),
        "after another sign-in"
    );
}

/// What the loop seals and opens with comes from the check, so what was sent before the change can
/// be read.
#[test]
fn the_check_brings_back_an_earlier_key() {
    let alone = alone();
    let (url, relay) = serve(Relay {
        keys: [changed(false)].into(),
        ..normal()
    });
    another_device_sends_a_tag(&url, &relay, "other", "Before the change");
    relay.lock().unwrap().key_epoch = 1;
    let this = start_as(alone, after_a_change(&url), Duration::from_secs(60));
    cycle_until("up to date", up_to_date);
    let conn = CrsqlDb::open(&this.library).unwrap();
    assert_eq!(tags(conn.conn()), ["other", "this"]);
    assert_eq!(DRAIN_PROGRESS.get().crypto_quarantined, 0);
}

/// The first request that needs a token that is still good. The renewed one goes on to the pulls.
#[test]
fn a_token_refused_at_the_key_check_is_renewed_once() {
    for renewals in [vec!["renewed".to_string()], vec![]] {
        let alone = alone();
        let goes_on = !renewals.is_empty();
        let (url, relay) = serve(Relay {
            token: "another".into(),
            renewals,
            ..Default::default()
        });
        let _this = start(alone, &url, "access");
        if goes_on {
            cycle_until("up to date", up_to_date);
        } else {
            wait_until("ended", || DRAIN_HEALTH.get() == DrainHealth::AuthExpired);
            assert_eq!(asked_to_send(&relay), 0);
        }
        let relay = relay.lock().unwrap();
        assert_eq!(relay.times("/auth/refresh"), 1);
        let sent = relay.asked.iter().filter(|a| SENDING.contains(&&*a.path));
        assert!(sent.clone().all(|a| a.token == "renewed"));
    }
}

/// That is how a device added or removed elsewhere is noticed.
#[test]
fn the_loop_reads_the_device_list_only_when_the_relay_is_there() {
    {
        let alone = alone();
        let (url, relay) = serve(Relay {
            list: Some(signed_list()),
            ..normal()
        });
        let _this = start(alone, &url, "access");
        cycle_until("the first read", || !list_reads().is_empty());
        // Later cycles look at the time again.
        let cycles = relay.lock().unwrap().times("/sync/pull");
        cycle_until("two more cycles", || {
            relay.lock().unwrap().times("/sync/pull") >= cycles + 2
        });
        assert_eq!(relay.lock().unwrap().times("/devices/roster"), 1);
        assert_eq!(list_reads(), [1], "the sign-in as the list left it");
        #[cfg(feature = "test-support")]
        {
            skew_clock(LIST_WATCH_INTERVAL);
            cycle_until("the next read", || list_reads() == [1, 1]);
        }
    }
    let alone = alone();
    let (url, tried) = nobody();
    let this = start(alone, &url, "access");
    // `Unreachable` is said before the first cycle too, so that alone wouldn't do.
    assert!(
        wait_for_first_drain_cycle(&AtomicBool::new(false), PATIENCE),
        "never finished a cycle"
    );
    let health = DRAIN_HEALTH.get();
    assert!(matches!(health, DrainHealth::Unreachable(_)), "{health:?}");
    assert!(tried.load(Ordering::SeqCst) > 0);
    // A read that the first cycle started would have run by the end of the next one. The first
    // thing it does is look for the saved list.
    let before = tried.load(Ordering::SeqCst);
    cycle_until("another try", || tried.load(Ordering::SeqCst) > before + 1);
    assert_eq!(this.store.looked_for_anchors.load(Ordering::SeqCst), 0);
}

/// A list signed with another key is refused, and the app isn't told of a read.
#[test]
fn the_app_is_not_told_of_a_list_that_was_refused() {
    let alone = alone();
    let mut list = signed_list();
    list["signature"] = json!(B64.encode([0; 64]));
    let (url, relay) = serve(Relay {
        list: Some(list),
        ..normal()
    });
    let _this = start(alone, &url, "access");
    cycle_until("the read", || {
        relay.lock().unwrap().times("/devices/roster") == 1
    });
    let cycles = relay.lock().unwrap().times("/sync/pull");
    cycle_until("two more cycles", || {
        relay.lock().unwrap().times("/sync/pull") >= cycles + 2
    });
    assert!(list_reads().is_empty());
}

/// When the sign-in of a removed device can't be renewed either, the loop ends it and remembers
/// the removal, so that the app still says so after a restart.
#[test]
fn a_removed_device_is_remembered_when_its_sign_in_ends() {
    let _alone = alone();
    let (url, _relay) = serve(Relay::default());
    let (renewal, session) = signed_in(&url, "access");
    REMOVED.set(true);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let stop = AtomicBool::new(false);
    let held = hold_drain_or_end_while_removed(renewal, Duration::from_millis(1), &stop);
    assert!(rt.block_on(held).is_err());
    assert!(was_removed(&renewal.store, &session).unwrap());
    let left = load_session(&renewal.store).unwrap().unwrap();
    assert!(left.refresh_token.is_none());
    nothing_from_before();
}

/// A relay that stops answering doesn't hold up the sync loop: the read runs on its own, and
/// a second one doesn't start while it does.
#[cfg(feature = "test-support")]
#[test]
fn the_list_read_never_holds_up_the_sync_loop() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _alone = alone();
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", silent.local_addr().unwrap());
    let store = &signed_in(&url, "access").0.store;
    let mut watch = ListWatch::new();
    let started = Instant::now();
    watch.tick(&rt, store, after_list_read, started);
    assert!(started.elapsed() < Duration::from_millis(500));
    assert!(watch.reading());
    // Due again, but the first read is still waiting.
    watch.tick(&rt, store, after_list_read, started + LIST_WATCH_INTERVAL);
    assert!(watch.reading());
    nothing_from_before();
}
