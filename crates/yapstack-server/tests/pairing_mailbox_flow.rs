// SPDX-License-Identifier: AGPL-3.0-only
//! The pairing mailbox's routes (CRYPTO_SPEC §15.8), against a LIVE Postgres and as the
//! restricted role that the default deployment serves with. Its limits and timers are tested
//! in `src/mailbox.rs`.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;
use yapstack_common::auth::PAIR_SESSION_HEADER;
use yapstack_server::{build_router, db, AppState, Config};

const SEED: [u8; 32] = [0x44; 32];

struct Account {
    app: Router,
    st: AppState,
    /// Bypasses row-level security, for the test's own questions.
    owner: PgPool,
    email: String,
    auth_key: String,
    device: Uuid,
    /// The device's first sign-in.
    tokens: Value,
}

async fn send(app: &Router, path: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
    let method = if body.is_null() { "GET" } else { "POST" };
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    let body = Body::from(body.to_string());
    let resp = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn public_key() -> String {
    let key = ed25519_dalek::SigningKey::from_bytes(&SEED);
    B64.encode(key.verifying_key().to_bytes())
}

impl Account {
    async fn new() -> Self {
        Self::with("").await
    }

    /// `extra` goes into the relay's `[ratelimit]` section.
    async fn with(extra: &str) -> Self {
        let url = std::env::var("DATABASE_URL").expect("DATABASE_URL for --ignored tests");
        let owner = db::connect(&url).await.unwrap();
        db::migrate(&owner).await.unwrap();
        let pool = db::connect(&format!("{url}?options=-c%20role%3Dyapstack_app"))
            .await
            .unwrap();
        let config = format!(
            "database_url = \"{url}\"\njwt_secret = \"a-test-secret-of-a-realistic-length\"\nserver_pepper = \"a-test-pepper-of-a-realistic-length\"\n\
             [ratelimit]\nlogin_per_minute = 200\n{extra}"
        );
        let st = AppState::new(pool, Config::from_toml_str(&config).unwrap());
        let app = build_router(st.clone());
        let (email, device) = (format!("{}@example.com", Uuid::new_v4()), Uuid::new_v4());
        let (auth_key, wrap) = (B64.encode([7u8; 32]), B64.encode([1u8; 73]));
        let (status, tokens) = send(
            &app,
            "/auth/signup",
            None,
            json!({
                "email": email, "auth_key": auth_key, "salt_enc": B64.encode([2u8; 16]),
                "recovery_auth_key": B64.encode([3u8; 20]),
                "wrapped_vault_key_password": wrap, "wrapped_vault_key_recovery": wrap,
                "device_list": {
                    "device_list": { "devices": [device] }, "signature": B64.encode([4u8; 64]),
                    "counter": 0, "vault_key_epoch": 0, "client_id": device,
                    "ed25519_pub": public_key(), "label": "first"
                }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{tokens}");
        Self {
            app,
            st,
            owner,
            email,
            auth_key,
            device,
            tokens,
        }
    }

    /// Sign in with the password, as `device`. Every device here has the same key.
    async fn sign_in(&self, device: Uuid) -> Value {
        let body = json!({ "email": self.email });
        let (_, v) = send(&self.app, "/auth/login/begin", None, body).await;
        let message = yapstack_crypto::sign::login_pop_message(
            &B64.decode(v["nonce"].as_str().unwrap()).unwrap(),
            device.as_bytes(),
            &B64.decode(public_key()).unwrap().try_into().unwrap(),
            &self.email,
        );
        let proof = yapstack_crypto::sign::sign_login_pop(&SEED, &message);
        let body = json!({
            "email": self.email, "auth_key": self.auth_key, "client_id": device,
            "ed25519_pub": public_key(), "nonce": v["nonce"], "proof": B64.encode(proof)
        });
        let (status, v) = send(&self.app, "/auth/login/finish", None, body).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        v
    }

    async fn renew(&self, tokens: &Value) -> (StatusCode, Value) {
        let body = json!({ "refresh_token": tokens["refresh_token"] });
        send(&self.app, "/auth/refresh", None, body).await
    }

    async fn sign_out(&self, refresh_token: &Value) {
        let body = json!({ "refresh_token": refresh_token });
        let answer = send(&self.app, "/auth/sign-out", None, body).await;
        assert_eq!(answer, (StatusCode::OK, json!({ "status": "ok" })));
    }
}

/// A `/pair/` request.
async fn mail(
    app: &Router,
    method: &str,
    path: &str,
    session: &str,
    token: Option<&str>,
    body: impl Into<Body>,
) -> (StatusCode, Vec<u8>) {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header(PAIR_SESSION_HEADER, session);
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    let resp = app
        .clone()
        .oneshot(b.body(body.into()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, bytes.to_vec())
}

async fn open(app: &Router, session: &str, token: &str) -> StatusCode {
    mail(app, "POST", "/pair/session", session, Some(token), "")
        .await
        .0
}

/// Open a session as a client at `address`.
async fn open_from(app: &Router, address: &str, token: &str) -> StatusCode {
    let peer: std::net::SocketAddr = format!("{address}:4000").parse().unwrap();
    let request = Request::builder()
        .method("POST")
        .uri("/pair/session")
        .header(PAIR_SESSION_HEADER, new_session())
        .header("authorization", format!("Bearer {token}"))
        .extension(axum::extract::ConnectInfo(peer))
        .body(Body::empty())
        .unwrap();
    app.clone().oneshot(request).await.unwrap().status()
}

fn new_session() -> String {
    Uuid::new_v4().simple().to_string()
}

fn access(tokens: &Value) -> &str {
    tokens["access_token"].as_str().unwrap()
}

impl Account {
    /// A second device, approved.
    async fn second_device(&self) -> Value {
        let id = Uuid::new_v4();
        let tokens = self.sign_in(id).await;
        // Everything already approved stays so.
        let mut active: Vec<Uuid> = sqlx::query_scalar(
            "SELECT client_id FROM devices WHERE status = 'active' AND user_id = \
             (SELECT user_id FROM devices WHERE client_id = $1)",
        )
        .bind(self.device)
        .fetch_all(&self.owner)
        .await
        .unwrap();
        active.push(id);
        let counter = active.len() - 1;
        let body = json!({
            "device_list": { "devices": active }, "signature": B64.encode([4u8; 64]),
            "counter": counter, "vault_key_epoch": 0, "active_devices": active
        });
        let resp = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/devices/roster")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", access(&self.tokens)))
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        tokens
    }
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn only_an_approved_device_that_is_still_signed_in_opens_a_session() {
    let a = Account::with("push_per_minute = 8\n").await;
    let waiting = a.sign_in(Uuid::new_v4()).await;
    let removed = a.second_device().await;
    let other = a.second_device().await;
    // The same device signed in again: only the sign-in that a token names counts.
    let newer = a.sign_in(a.device).await;
    let claims = |t: &Value| a.st.jwt.verify_access(access(t)).unwrap();
    sqlx::query("UPDATE devices SET status = 'revoked' WHERE client_id = $1")
        .bind(claims(&removed).client_id)
        .execute(&a.owner)
        .await
        .unwrap();
    a.sign_out(&a.tokens["refresh_token"]).await;
    let me = claims(&newer);
    let device_less =
        a.st.jwt
            .issue_access(me.sub, me.tenant, None, Uuid::new_v4())
            .unwrap();
    // From a relay that didn't name the sign-in yet.
    let unnamed = jsonwebtoken::encode(
        &jsonwebtoken::Header::default(),
        &json!({
            "sub": me.sub, "tenant": me.tenant, "client_id": me.client_id,
            "typ": "access", "iat": me.iat, "exp": me.exp
        }),
        &jsonwebtoken::EncodingKey::from_secret(b"a-test-secret-of-a-realistic-length"),
    )
    .unwrap();
    let session = new_session();
    for (who, token, expected) in [
        ("waiting", access(&waiting), StatusCode::FORBIDDEN),
        ("removed", access(&removed), StatusCode::FORBIDDEN),
        ("device-less", &device_less, StatusCode::FORBIDDEN),
        ("signed out", access(&a.tokens), StatusCode::UNAUTHORIZED),
        ("unnamed sign-in", &unnamed, StatusCode::UNAUTHORIZED),
    ] {
        assert_eq!(open(&a.app, &session, token).await, expected, "{who}");
    }
    let put = || mail(&a.app, "PUT", "/pair/message?slot=1", &session, None, "m1");
    assert_eq!(
        put().await.0,
        StatusCode::NOT_FOUND,
        "no session was opened"
    );

    assert_eq!(open(&a.app, &session, access(&newer)).await, StatusCode::OK);
    assert_eq!(put().await.0, StatusCode::OK);
    // A session id is used once, also by the device that opened it.
    assert_eq!(
        open(&a.app, &session, access(&newer)).await,
        StatusCode::CONFLICT
    );
    // Opening is limited per account and address, like other writes.
    assert_eq!(
        open(&a.app, &new_session(), access(&other)).await,
        StatusCode::OK
    );
    assert_eq!(
        open(&a.app, &new_session(), access(&other)).await,
        StatusCode::TOO_MANY_REQUESTS
    );
}

/// The device's sign-in ends, as by a password change, while the session is being opened.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_sign_in_ended_while_the_session_opens_opens_nothing() {
    let a = Account::new().await;
    let mut tx = a.owner.begin().await.unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "SELECT 1 FROM users WHERE id = (SELECT user_id FROM devices WHERE client_id = $1) \
         FOR UPDATE",
    )
    .bind(a.device)
    .execute(&mut *tx)
    .await
    .unwrap();
    let session = new_session();
    let ending = async {
        wait_for_queue(&a.owner, pid, 1).await;
        sqlx::query("UPDATE refresh_tokens SET revoked = true WHERE client_id = $1")
            .bind(a.device)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    let (status, ()) = tokio::join!(open(&a.app, &session, access(&a.tokens)), ending);
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = mail(&a.app, "GET", "/pair/message?slot=1", &session, None, "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_session_keeps_everyone_else_out() {
    let a = Account::new().await;
    let second = a.second_device().await;
    let other = Account::new().await;
    let app = &a.app;
    let session = new_session();
    assert_eq!(open(app, &session, access(&a.tokens)).await, StatusCode::OK);
    let token = access(&a.tokens);
    let strangers = [access(&second), access(&other.tokens)];

    for slot in [2, 4, 5] {
        let path = format!("/pair/message?slot={slot}");
        let put = |token| mail(app, "PUT", &path, &session, token, "x");
        // An access token that ran out can be renewed, so this isn't "no such session".
        assert_eq!(put(None).await.0, StatusCode::UNAUTHORIZED);
        for stranger in strangers {
            assert_eq!(put(Some(stranger)).await.0, StatusCode::NOT_FOUND);
        }
        for _ in 0..2 {
            assert_eq!(put(Some(token)).await.0, StatusCode::OK);
        }
        let (status, v) = mail(app, "PUT", &path, &session, Some(token), "y").await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(String::from_utf8(v).unwrap().contains("already_written"));
        let (status, read) = mail(app, "GET", &path, &session, None, "").await;
        assert_eq!((status, read.as_slice()), (StatusCode::OK, &b"x"[..]));
    }
    // PC5: two new devices with one code. The first message stays.
    let path = "/pair/message?slot=1";
    let hello = |m: &'static str| mail(app, "PUT", path, &session, None, m);
    let (x, y) = tokio::join!(hello("from one"), hello("from another"));
    let mut both = [x.0, y.0];
    both.sort();
    assert_eq!(both, [StatusCode::OK, StatusCode::CONFLICT]);

    // Nobody else can end or take over the session.
    for stranger in strangers {
        let (status, _) = mail(app, "DELETE", "/pair/session", &session, Some(stranger), "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(open(app, &session, stranger).await, StatusCode::CONFLICT);
    }
    let (status, _) = mail(app, "GET", "/pair/message?slot=2", &session, None, "").await;
    assert_eq!(status, StatusCode::OK);

    // A message of one session isn't in another.
    let elsewhere = new_session();
    assert_eq!(open(app, &elsewhere, access(&second)).await, StatusCode::OK);
    let (status, _) = mail(
        app,
        "PUT",
        "/pair/message?slot=2",
        &elsewhere,
        Some(token),
        "x",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A device has one session: a new one ends the one before.
    let newer = new_session();
    assert_eq!(open(app, &newer, token).await, StatusCode::OK);
    let (status, _) = mail(app, "GET", "/pair/message?slot=2", &session, None, "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    for _ in 0..2 {
        let (status, _) = mail(app, "DELETE", "/pair/session", &newer, Some(token), "").await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = mail(app, "GET", "/pair/message?slot=1", &newer, None, "").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_stranger_stores_nothing_and_pairing_limits_leave_sync_alone() {
    let a = Account::with("pair_per_minute = 5\n").await;
    let session = new_session();
    let (app, path) = (&a.app, "/pair/message?slot=1");
    let put = |session: String, m: Vec<u8>| async move {
        mail(app, "PUT", path, &session, None, m).await.0
    };
    // Guessed ids: no answer but this, however often, and it costs nobody their allowance.
    for _ in 0..20 {
        assert_eq!(put(new_session(), vec![1]).await, StatusCode::NOT_FOUND);
    }
    for id in ["", "xyz", &"0".repeat(31), &"0".repeat(34)] {
        assert_eq!(put(id.into(), vec![1]).await, StatusCode::BAD_REQUEST);
    }
    assert_eq!(open(app, &session, access(&a.tokens)).await, StatusCode::OK);
    for slot in ["0", "7", "-1", "x"] {
        let path = format!("/pair/message?slot={slot}");
        let (status, _) = mail(app, "PUT", &path, &session, None, "x").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(
        put(session.clone(), vec![1; 4097]).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(put(session.clone(), vec![]).await, StatusCode::BAD_REQUEST);
    for _ in 0..4 {
        assert_eq!(put(session.clone(), vec![1; 4096]).await, StatusCode::OK);
    }
    let limited = StatusCode::TOO_MANY_REQUESTS;
    assert_eq!(put(session.clone(), vec![1; 4096]).await, limited);
    let (status, _) = mail(app, "GET", path, &session, None, "").await;
    assert_eq!(status, limited);

    // The device syncs as before.
    for _ in 0..10 {
        let (status, _) = send(
            app,
            "/sync/pull?since=0",
            Some(access(&a.tokens)),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    assert_eq!(a.renew(&a.tokens).await.0, StatusCode::OK);
}

// ------------------------------------------------------------------------ the real program

struct Relay {
    child: Child,
    url: String,
    log: std::path::PathBuf,
}

impl Relay {
    async fn start(dir: &Path, port: u16, part: u8) -> Self {
        let url = std::env::var("DATABASE_URL").unwrap();
        let config = dir.join("relay.toml");
        std::fs::write(
            &config,
            format!(
                "bind_addr = \"127.0.0.1:{port}\"\n\
                 database_url = \"{url}?options=-c%20role%3Dyapstack_app\"\n\
                 jwt_secret = \"a-test-secret-of-a-realistic-length\"\nserver_pepper = \"a-test-pepper-of-a-realistic-length\"\n"
            ),
        )
        .unwrap();
        let log = dir.join(format!("{part}.log"));
        let child = Command::new(env!("CARGO_BIN_EXE_yapstack-server"))
            .env("YAPSTACK_RELAY_CONFIG", &config)
            .env("RUST_LOG", "debug")
            .env("NO_COLOR", "1")
            .env_remove("YAPSTACK_MIGRATE_ONLY")
            .stdout(std::fs::File::create(&log).unwrap())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let relay = Self {
            child,
            url: format!("http://127.0.0.1:{port}"),
            log,
        };
        for _ in 0..500 {
            if reqwest::get(format!("{}/health", relay.url)).await.is_ok() {
                return relay;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{}", std::fs::read_to_string(&relay.log).unwrap());
    }

    /// A router that passes every request on to the program, so that the helpers above work.
    fn router(&self) -> Router {
        let url = self.url.clone();
        Router::new().fallback(move |req: Request<Body>| async move {
            let (parts, body) = req.into_parts();
            let body = body.collect().await.unwrap().to_bytes();
            let got = reqwest::Client::new()
                .request(parts.method, format!("{url}{}", parts.uri))
                .headers(parts.headers)
                .body(body)
                .send()
                .await
                .unwrap();
            (got.status(), got.bytes().await.unwrap())
        })
    }

    fn stop(mut self) -> String {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
        std::fs::read_to_string(&self.log).unwrap()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

/// A restart ends every session, and neither the log nor the database keeps anything that went
/// through one (PC19, PC21).
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_restart_ends_the_session_and_no_trace_of_it_is_left() {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("mailbox-{}", Uuid::new_v4().simple()));
    std::fs::create_dir(&dir).unwrap();
    let mut a = Account::new().await;
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let relay = Relay::start(&dir, port, 1).await;
    a.app = relay.router();

    let session = new_session();
    assert_eq!(
        open(&a.app, &session, access(&a.tokens)).await,
        StatusCode::OK
    );
    let token = Some(access(&a.tokens));
    for slot in 1..=5u8 {
        let path = format!("/pair/message?slot={slot}");
        let m = format!("marker-m{slot}");
        assert_eq!(
            mail(&a.app, "PUT", &path, &session, token, m).await.0,
            StatusCode::OK
        );
    }
    let cancelled = new_session();
    assert_eq!(
        open(&a.app, &cancelled, access(&a.tokens)).await,
        StatusCode::OK
    );
    mail(&a.app, "DELETE", "/pair/session", &cancelled, token, "").await;
    let mut log = relay.stop();

    let relay = Relay::start(&dir, port, 2).await;
    a.app = relay.router();
    let (status, _) = mail(&a.app, "GET", "/pair/message?slot=5", &session, None, "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The device that opened it is still signed in, and starts again.
    assert_eq!(
        open(&a.app, &new_session(), access(&a.tokens)).await,
        StatusCode::OK
    );
    log += &relay.stop();

    assert!(
        log.contains("pairing session ended"),
        "the log is the one to search"
    );
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = 'public' AND table_type = 'BASE TABLE'",
    )
    .fetch_all(&a.owner)
    .await
    .unwrap();
    let mut database = String::new();
    for table in tables {
        let rows: Vec<String> = sqlx::query_scalar(&format!("SELECT t::text FROM {table} t"))
            .fetch_all(&a.owner)
            .await
            .unwrap();
        database += &rows.join("\n");
    }
    assert!(database.contains(&a.email), "the dump is the one to search");
    let claims = a.st.jwt.verify_access(access(&a.tokens)).unwrap();
    for (what, value) in [
        ("session id", session.clone()),
        ("session id", cancelled),
        ("message", "marker-m".into()),
        ("message", hex::encode("marker-m")),
        ("email", a.email.clone()),
        ("device", a.device.to_string()),
        ("account", claims.tenant.to_string()),
        ("token", access(&a.tokens).into()),
    ] {
        assert!(!log.contains(&value), "{what} in the log");
        if what == "session id" || what == "message" {
            assert!(!database.contains(&value), "{what} in the database");
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Wait until `n` requests are queued behind the connection `pid`.
async fn wait_for_queue(pool: &PgPool, pid: i32, n: i64) {
    for _ in 0..500 {
        let (queued,): (i64,) = sqlx::query_as(
            "WITH RECURSIVE q(pid) AS ( \
                 SELECT $1::int UNION \
                 SELECT a.pid FROM pg_stat_activity a \
                 JOIN q ON q.pid = ANY(pg_blocking_pids(a.pid)) \
             ) SELECT count(*) - 1 FROM q",
        )
        .bind(pid)
        .fetch_one(pool)
        .await
        .unwrap();
        if queued >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("expected {n} requests to be waiting");
}

/// Accounts made by one client hold only that address's share of the relay. Someone at another
/// address can still pair.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn one_address_holds_only_its_share_of_sessions() {
    let first = Account::new().await;
    let mut tokens = vec![first.tokens.clone(), first.second_device().await];
    let mut second = Account::new().await;
    // Both accounts on one relay.
    second.st = first.st.clone();
    second.app = first.app.clone();
    let (more, again) = (second.second_device().await, second.second_device().await);
    tokens.extend([second.tokens.clone(), more]);
    for t in &tokens {
        assert_eq!(
            open_from(&first.app, "203.0.113.5", access(t)).await,
            StatusCode::OK
        );
    }
    assert_eq!(
        open_from(&first.app, "203.0.113.5", access(&again)).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        open_from(&first.app, "198.51.100.9", access(&again)).await,
        StatusCode::OK
    );
}

/// The message limit counts an IPv6 client as its /64: changing address within it doesn't
/// give a fresh allowance.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_message_limit_counts_a_64_once() {
    let a = Account::with("pair_per_minute = 2\n").await;
    let session = new_session();
    assert_eq!(
        open(&a.app, &session, access(&a.tokens)).await,
        StatusCode::OK
    );
    let put_from = |address: &'static str| {
        let peer: std::net::SocketAddr = format!("[{address}]:4000").parse().unwrap();
        let request = Request::builder()
            .method("PUT")
            .uri("/pair/message?slot=1")
            .header(PAIR_SESSION_HEADER, session.clone())
            .extension(axum::extract::ConnectInfo(peer))
            .body(Body::from("m1"))
            .unwrap();
        let app = a.app.clone();
        async move { app.oneshot(request).await.unwrap().status() }
    };
    assert_eq!(put_from("2001:db8:1:2::1").await, StatusCode::OK);
    assert_eq!(put_from("2001:db8:1:2::2").await, StatusCode::OK);
    assert_eq!(
        put_from("2001:db8:1:2::3").await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(put_from("2001:db8:1:3::1").await, StatusCode::OK);
}
