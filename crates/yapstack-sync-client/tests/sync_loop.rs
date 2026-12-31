// SPDX-License-Identifier: AGPL-3.0-only
//! The sync loop as an app starts it, with a small relay on this machine. In its own file,
//! because what the loop reports and the sign-in in memory are one per process.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use uuid::Uuid;
use yapstack_crypto::roster::{RosterDeviceEntry, SignedRoster};
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::transport::HttpTransport;
use yapstack_sync::{conversion, outbox, CrsqlDb, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};
use yapstack_sync_client::cache::{cred_cache, load_session, store_session};
use yapstack_sync_client::device_list::sign_roster_for_upload;
#[cfg(feature = "test-support")]
use yapstack_sync_client::device_watch::{ListWatch, LIST_WATCH_INTERVAL};
use yapstack_sync_client::drain::{spawn_drain, DrainHandle, DrainHost, SyncAppliedEvent};
#[cfg(feature = "test-support")]
use yapstack_sync_client::pairing::skew_clock;
use yapstack_sync_client::pairing::Background;
use yapstack_sync_client::remembered::{was_removed, KEYCHAIN_ACCOUNT_ANCHOR_PREFIX};
use yapstack_sync_client::removed::{hold_drain_or_end_while_removed, REMOVED};
use yapstack_sync_client::renewal::RenewalHost;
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
}

type Shared = Arc<Mutex<Relay>>;

impl Relay {
    fn times(&self, path: &str) -> usize {
        self.asked.iter().filter(|a| a.path == path).count()
    }

    fn reply(&mut self, path: &str, token: &str, since: usize, body: &str) -> (&str, Value) {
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
        if token != self.token {
            return ("401 Unauthorized", json!({}));
        }
        let newest = self.changes.len();
        let body = match path {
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
        let (status, reply) = relay.reply(&path, &token, since, &body);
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
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("yapstack.db");
    add_tag(&library(&path), "this", "Work");
    let (renewal, session) = signed_in(url, token);
    let (tell, applied) = channel();
    let drain = spawn_drain(
        DrainHost {
            renewal,
            version: "1.0.0",
            removed_recheck: Duration::from_secs(60),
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
        KEY,
        0,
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
    let dir = tempfile::tempdir().unwrap();
    let db = library(&dir.path().join("other.db"));
    add_tag(&db, id, name);
    let cipher = ChangesetCipher::new(KEY, 0, TENANT, SYNC_SCHEMA_VERSION, CRSQLITE_ENGINE_VERSION);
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
    let roster = SignedRoster {
        version: 1,
        tenant_id: TENANT,
        vault_key_epoch: 0,
        counter: 1,
        devices: vec![RosterDeviceEntry {
            client_id: THIS_DEVICE,
            ed25519_pub: B64.encode([5; 32]),
            label: "This".into(),
            added_at: "2026-12-31T00:00:00Z".into(),
        }],
    };
    let (device_list, signature, _) = sign_roster_for_upload(&roster, &KEY).unwrap();
    json!({
        "device_list": device_list, "signature": signature, "counter": 1, "vault_key_epoch": 0,
    })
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
