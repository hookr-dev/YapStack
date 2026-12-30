// SPDX-License-Identifier: AGPL-3.0-only
//! Who may reach which route (CRYPTO_SPEC §7.5 step 3), against a LIVE Postgres:
//! `#[ignore]`-gated like the other relay integration suites. Run with
//!
//! ```text
//! DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/yapstack_test \
//!   cargo test -p yapstack-server --test read_access_flow -- --ignored
//! ```
//!
//! Only an active device may read content or learn how much there is. A waiting, removed or
//! device-less sign-in keeps what it needs to see that it was approved.

mod support;

use std::collections::BTreeSet;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;
use yapstack_server::extract::AuthTenant;
use yapstack_server::sync::capability;
use yapstack_server::{build_router, devices, AppState, Config};

const VAULT_KEY: [u8; 32] = [0x33; 32];

async fn setup() -> AppState {
    setup_with("").await
}

async fn setup_with(more_config: &str) -> AppState {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL for --ignored tests");
    let pool = yapstack_server::db::connect(&url).await.unwrap();
    yapstack_server::db::migrate(&pool).await.unwrap();
    let cfg = Config::from_toml_str(&format!(
        "database_url = \"{url}\"\njwt_secret = \"test-secret\"\nserver_pepper = \"test-pepper\"\n\
         {more_config}"
    ))
    .unwrap();
    AppState::new(pool, cfg)
}

struct Device {
    id: Uuid,
    token: String,
}

struct Account {
    tenant: Uuid,
    user: Uuid,
    auth_key: String,
    owner: Device,
}

fn signed_roster(counter: i64) -> (Value, String) {
    let roster = json!({ "version": 1, "counter": counter, "vault_key_epoch": 0 });
    let sig = yapstack_crypto::sign::sign_roster(&VAULT_KEY, roster.to_string().as_bytes());
    (roster, B64.encode(sig))
}

async fn signup(st: &AppState, app: &Router) -> Account {
    let salt_enc = [0x22u8; 16];
    let stretch = yapstack_crypto::kdf::client_stretch(b"pw", &salt_enc).unwrap();
    let auth_key = B64.encode(yapstack_crypto::kdf::split_keys(&stretch).0);
    let wrapped = B64.encode([0x01u8; 73]);
    let id = Uuid::new_v4();
    let key = yapstack_crypto::sign::roster_signing_key(&VAULT_KEY);
    let (roster, signature) = signed_roster(0);
    let body = json!({
        "email": format!("read-{}@example.com", Uuid::new_v4()),
        "auth_key": auth_key, "salt_enc": B64.encode(salt_enc),
        "recovery_auth_key": B64.encode([0x5au8; 20]),
        "wrapped_vault_key_password": wrapped, "wrapped_vault_key_recovery": wrapped,
        "device_list": {
            "device_list": roster, "signature": signature,
            "counter": 0, "vault_key_epoch": 0, "client_id": id,
            "ed25519_pub": B64.encode(key.verifying_key().to_bytes()), "label": "owner"
        }
    });
    let resp = send(app, "POST", "/auth/signup", None, Some(body)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let v = body_json(resp).await;
    let (user,): (Uuid,) = sqlx::query_as("SELECT user_id FROM devices WHERE client_id = $1")
        .bind(id)
        .fetch_one(&st.pool)
        .await
        .unwrap();
    Account {
        tenant: v["tenant_id"].as_str().unwrap().parse().unwrap(),
        user,
        auth_key,
        owner: Device {
            id,
            token: v["access_token"].as_str().unwrap().to_string(),
        },
    }
}

/// Add another device with `status`, and a token for it.
async fn add_device(st: &AppState, a: &Account, status: &str) -> Device {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO devices (client_id, workspace_id, user_id, ed25519_pub, label, platform, \
                              status) \
         VALUES ($1, $2, $3, $4, 'other', 'windows', $5)",
    )
    .bind(id)
    .bind(a.tenant)
    .bind(a.user)
    .bind(vec![7u8; 32])
    .bind(status)
    .execute(&st.pool)
    .await
    .unwrap();
    let token = st
        .jwt
        .issue_access(a.user, a.tenant, Some(id), Uuid::new_v4())
        .unwrap();
    Device { id, token }
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> Response {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    let body = body.map_or_else(Body::empty, |v| Body::from(v.to_string()));
    app.clone().oneshot(b.body(body).unwrap()).await.unwrap()
}

async fn get(app: &Router, path: &str, token: &str) -> Response {
    send(app, "GET", path, Some(token), None).await
}

async fn body_json(resp: Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

fn push_body(device: Uuid, client_seq: i64) -> Value {
    json!({ "changes": [{
        "client_id": device, "client_seq": client_seq, "ciphertext": B64.encode(b"opaque"),
        "schema_version": 22, "engine_version": 16003
    }]})
}

async fn push(app: &Router, d: &Device, client_seq: i64) {
    let body = push_body(d.id, client_seq);
    let resp = send(app, "POST", "/sync/push", Some(&d.token), Some(body)).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

/// The owner uploads roster `counter`, approving `approve` or removing `remove`.
async fn change_roster(
    app: &Router,
    a: &Account,
    counter: i64,
    approve: &[Uuid],
    remove: &[Uuid],
) -> StatusCode {
    let (roster, signature) = signed_roster(counter);
    let active: Vec<Uuid> = approve.iter().copied().chain([a.owner.id]).collect();
    let body = json!({
        "device_list": roster, "signature": signature, "counter": counter,
        "vault_key_epoch": 0, "active_devices": active, "revoked_devices": remove,
        "current_auth_key": a.auth_key
    });
    send(
        app,
        "PUT",
        "/devices/roster",
        Some(&a.owner.token),
        Some(body),
    )
    .await
    .status()
}

/// The next thing a stream says: `Some(text)`, or `None` once the relay ended it. Panics if
/// it stays silent and open.
async fn next_event(stream: &mut Body) -> Option<String> {
    let frame = tokio::time::timeout(Duration::from_secs(5), stream.frame())
        .await
        .expect("the stream is silent and still open")?;
    let data = frame.unwrap().into_data().unwrap();
    Some(String::from_utf8(data.to_vec()).unwrap())
}

/// Wait until `n` requests are waiting for a lock the connection `pid` holds.
async fn wait_for_waiters(st: &AppState, pid: i32, n: i64) {
    for _ in 0..500 {
        let (waiting,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE wait_event_type = 'Lock' AND $1 = ANY(pg_blocking_pids(pid))",
        )
        .bind(pid)
        .fetch_one(&st.pool)
        .await
        .unwrap();
        if waiting >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("expected {n} requests to wait for the lock");
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// No device sign-in involved: public, or checked by its own credentials.
    NoDevice,
    /// Any signed-in device, also one that is waiting or was removed.
    AnySignIn,
    /// Active devices only. Everything that reveals content, or how much there is, and every
    /// write. (A device that just used the recovery code may also upload one roster.)
    ActiveOnly,
}
use Access::{ActiveOnly, AnySignIn, NoDevice};

/// Every route the relay serves. A new one must be added here, which is the moment to decide
/// whether a device that hasn't been approved may use it.
const ROUTES: &[(&str, &str, Access)] = &[
    ("GET", "/health", NoDevice),
    ("GET", "/version", NoDevice),
    ("GET", "/sync/info", NoDevice),
    ("POST", "/auth/signup", NoDevice),
    ("POST", "/auth/login/begin", NoDevice),
    ("POST", "/auth/login/finish", NoDevice),
    ("POST", "/auth/refresh", NoDevice),
    ("POST", "/auth/sign-out", NoDevice),
    ("POST", "/auth/recover", NoDevice),
    // The new device's one sign-in, with its own proof.
    ("POST", "/auth/pair/finish", NoDevice),
    ("PUT", "/auth/password", ActiveOnly),
    ("POST", "/auth/password/check", ActiveOnly),
    ("GET", "/auth/recovery-code", ActiveOnly),
    ("PUT", "/auth/recovery-code", ActiveOnly),
    ("POST", "/auth/recovery-code/saved", ActiveOnly),
    ("GET", "/account/keys", ActiveOnly),
    ("POST", "/account/rotate", ActiveOnly),
    ("GET", "/devices", AnySignIn),
    ("GET", "/devices/roster", AnySignIn),
    ("PUT", "/devices/roster", ActiveOnly),
    ("POST", "/devices/decline", ActiveOnly),
    ("POST", "/pair/session", ActiveOnly),
    // Only for the sign-in that holds an open permission, which only an active device can
    // open, and which a removal deletes.
    ("POST", "/pair/password", NoDevice),
    ("DELETE", "/pair/session", NoDevice),
    // Whoever has the session id; the opener's slots also need its token.
    ("GET", "/pair/message", NoDevice),
    ("PUT", "/pair/message", NoDevice),
    ("POST", "/sync/push", ActiveOnly),
    ("GET", "/sync/pull", ActiveOnly),
    ("PUT", "/sync/capability", ActiveOnly),
    ("GET", "/sync/completeness", ActiveOnly),
    ("GET", "/sync/stream", ActiveOnly),
    ("POST", "/audio/presign", ActiveOnly),
    ("GET", "/audio/part/{part_id}", ActiveOnly),
    ("POST", "/snapshot/presign", ActiveOnly),
    ("GET", "/snapshot", ActiveOnly),
    ("PUT", "/admin/v1/tenants/{id}/limits", NoDevice),
    ("GET", "/admin/v1/tenants/{id}/usage", NoDevice),
];

/// The content reads, which are also checked against a removal in progress.
const READS: [&str; 5] = [
    "/sync/pull?since=0",
    "/sync/completeness",
    "/sync/stream",
    "/snapshot",
    "/audio/part/7f0c1a52-6b1e-4d55-9b0a-0d8f3c1f2a11",
];

/// `(method, path)` for every `.route(…)` in `build_router`. Routes added any other way can't
/// be seen here, so that fails.
fn served_routes() -> BTreeSet<(String, String)> {
    let source: String = include_str!("../src/lib.rs")
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect();
    for other in [
        "merge",
        "nest",
        "nest_service",
        "route_service",
        "fallback",
        "fallback_service",
    ] {
        assert!(
            !source.contains(&format!(".{other}(")),
            "routes added with .{other}() are missing from this test: use .route(), or teach it"
        );
    }
    let mut found = BTreeSet::new();
    for route in source.split(".route(").skip(1) {
        let path = route.split('"').nth(1).unwrap().to_string();
        let before = found.len();
        for method in ["get", "post", "put", "patch", "delete", "any"] {
            let call = format!("{method}(");
            let is_call = |(i, _): (usize, &str)| {
                !route[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_')
            };
            if route.match_indices(&call).any(is_call) {
                found.insert((method.to_uppercase(), path.clone()));
            }
        }
        assert!(found.len() > before, "no method found for {path}");
    }
    found
}

/// Every route is classified, and each does what its class says for a waiting, a
/// removed, a device-less and an active sign-in.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn every_route_is_classified_and_content_needs_an_active_device() {
    let listed: BTreeSet<(String, String)> = ROUTES
        .iter()
        .map(|(m, p, _)| ((*m).to_string(), (*p).to_string()))
        .collect();
    assert_eq!(served_routes(), listed, "classify every route in ROUTES");
    for path in READS {
        assert!(ROUTES.iter().any(|(m, p, access)| *m == "GET"
            && *access == ActiveOnly
            && path.starts_with(p.split('{').next().unwrap())));
    }

    let st = setup().await;
    let app = build_router(st.clone());
    let a = signup(&st, &app).await;
    push(&app, &a.owner, 1).await;
    let waiting = add_device(&st, &a, "pending").await;
    let removed = add_device(&st, &a, "revoked").await;
    let no_device = st
        .jwt
        .issue_access(a.user, a.tenant, None, Uuid::new_v4())
        .unwrap();

    // A floor above what these requests report: the levels must not be told to a caller that
    // isn't active, so the 403 has to come first.
    sqlx::query(
        "UPDATE tenant_sync_capability SET required_sync_capability = 1 WHERE workspace_id = $1",
    )
    .bind(a.tenant)
    .execute(&st.pool)
    .await
    .unwrap();

    let (roster, signature) = signed_roster(1);
    let auth_key = &a.auth_key;
    for (method, route, access) in ROUTES {
        let (path, body) = match (*method, *route) {
            (_, "/auth/password") => (
                (*route).to_string(),
                Some(json!({
                    "current_auth_key": auth_key, "auth_key": auth_key,
                    "wrapped_vault_key_password": B64.encode([0x01u8; 105])
                })),
            ),
            (_, "/auth/password/check") => {
                ((*route).to_string(), Some(json!({ "auth_key": auth_key })))
            }
            ("PUT", "/auth/recovery-code") => (
                (*route).to_string(),
                Some(json!({
                    "version": 1, "vault_key_epoch": 0,
                    "wrapped_vault_key_recovery": B64.encode([0x01u8; 105]),
                    "recovery_auth_key": B64.encode([0x02u8; 32]),
                    "proof": B64.encode([0x03u8; 64])
                })),
            ),
            (_, "/auth/recovery-code/saved") => {
                ((*route).to_string(), Some(json!({ "version": 0 })))
            }
            (_, "/account/keys") => (format!("{route}?after=0"), None),
            (_, "/account/rotate") => (
                (*route).to_string(),
                Some(json!({
                    "from_epoch": 0,
                    "device_list": {
                        "version": 1, "tenant_id": a.tenant, "vault_key_epoch": 1, "counter": 1,
                        "devices": []
                    },
                    "signature": signature, "current_auth_key": auth_key,
                    "wrapped_vault_key_password": B64.encode([0x01u8; 105]),
                    "wrapped_vault_key_recovery": B64.encode([0x01u8; 105]),
                    "recovery_auth_key": B64.encode([0x02u8; 32]),
                    "wrapped_keyring": B64.encode([0x01u8; 109]),
                    "envelopes": [], "proof": B64.encode([0x03u8; 64])
                })),
            ),
            ("PUT", "/devices/roster") => (
                (*route).to_string(),
                Some(json!({
                    "device_list": roster, "signature": signature, "counter": 1,
                    "vault_key_epoch": 0, "active_devices": [waiting.id, a.owner.id]
                })),
            ),
            (_, "/devices/decline") => (
                (*route).to_string(),
                Some(json!({ "client_id": waiting.id, "request_id": Uuid::new_v4() })),
            ),
            (_, "/sync/push") => ((*route).to_string(), Some(push_body(waiting.id, 1))),
            (_, "/sync/capability") => (
                (*route).to_string(),
                Some(json!({ "required_sync_capability": 1 })),
            ),
            (_, "/audio/presign") => (
                format!(
                    "{route}?sha256={}&size=10&part_id={}&session_id={}",
                    "00".repeat(32),
                    Uuid::new_v4(),
                    Uuid::new_v4()
                ),
                None,
            ),
            (_, "/snapshot/presign") => (
                (*route).to_string(),
                Some(json!({
                    "sha256": "00".repeat(32), "size": 10, "generation": 1, "baseline_seq": 1
                })),
            ),
            (_, "/audio/part/{part_id}") => (READS[4].to_string(), None),
            _ => ((*route).to_string(), None),
        };
        for (who, token) in [
            ("waiting", &waiting.token),
            ("removed", &removed.token),
            ("device-less", &no_device),
        ] {
            let resp = send(&app, method, &path, Some(token), body.clone()).await;
            match access {
                NoDevice => {}
                AnySignIn => {
                    assert_eq!(resp.status(), StatusCode::OK, "{who}: {method} {route}");
                }
                ActiveOnly => {
                    assert_eq!(
                        resp.status(),
                        StatusCode::FORBIDDEN,
                        "{who}: {method} {route}"
                    );
                    assert_eq!(
                        body_json(resp).await,
                        json!({ "code": "forbidden", "message": "forbidden" }),
                        "{who}: {method} {route} says nothing else"
                    );
                }
            }
        }
    }

    // The active device isn't refused for its standing on any read. (No storage is set up
    // here, and the floor is above it.)
    for path in READS {
        let status = get(&app, path, &a.owner.token).await.status();
        assert_ne!(status, StatusCode::FORBIDDEN, "active: {path}");
    }
}

/// What the app does while it waits: it sees that it is pending, then that it was approved,
/// and the same sign-in can read from then on.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_waiting_device_sees_its_approval_and_can_then_read() {
    let st = setup().await;
    let app = build_router(st.clone());
    let a = signup(&st, &app).await;
    push(&app, &a.owner, 1).await;
    let d = add_device(&st, &a, "pending").await;

    let status_shown = || async {
        let v = body_json(get(&app, "/devices", &d.token).await).await;
        let devices = v["devices"].as_array().unwrap();
        let me = devices.iter().find(|r| r["client_id"] == json!(d.id));
        me.unwrap()["status"].as_str().unwrap().to_string()
    };
    assert_eq!(status_shown().await, "pending");
    let resp = get(&app, "/sync/stream", &d.token).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    assert_eq!(
        change_roster(&app, &a, 1, &[d.id], &[]).await,
        StatusCode::OK
    );
    assert_eq!(status_shown().await, "active");
    let v = body_json(get(&app, "/sync/pull?since=0", &d.token).await).await;
    assert_eq!(v["changes"].as_array().unwrap().len(), 1);
    let v = body_json(get(&app, "/sync/completeness", &d.token).await).await;
    assert_eq!(v["count"], 1);
    let resp = get(&app, "/sync/stream", &d.token).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut stream = resp.into_body();
    push(&app, &a.owner, 2).await;
    assert!(next_event(&mut stream).await.unwrap().contains("data: 2"));
}

/// A removal ends the removed device's open stream at once, with nothing else going on, and
/// leaves the other devices' streams alone.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_removal_ends_that_devices_open_stream() {
    let st = setup().await;
    let app = build_router(st.clone());
    let a = signup(&st, &app).await;
    let d = add_device(&st, &a, "active").await;
    let mut theirs = get(&app, "/sync/stream", &d.token).await.into_body();
    let mut owners = get(&app, "/sync/stream", &a.owner.token).await.into_body();

    push(&app, &a.owner, 1).await;
    assert!(next_event(&mut theirs).await.unwrap().contains("data: 1"));

    assert_eq!(
        change_roster(&app, &a, 1, &[], &[d.id]).await,
        StatusCode::OK
    );
    assert_eq!(next_event(&mut theirs).await, None, "the stream ended");
    let resp = get(&app, "/sync/stream", &d.token).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    push(&app, &a.owner, 2).await;
    assert!(next_event(&mut owners).await.unwrap().contains("data: 1"));
    assert!(next_event(&mut owners).await.unwrap().contains("data: 2"));
}

/// A stream whose client reads too slowly loses old events, and one of them can be its own
/// removal. It ends instead of carrying on.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_stream_that_fell_behind_ends() {
    let st = setup().await;
    let app = build_router(st.clone());
    let a = signup(&st, &app).await;
    let d = add_device(&st, &a, "active").await;
    let mut stream = get(&app, "/sync/stream", &d.token).await.into_body();

    assert_eq!(
        change_roster(&app, &a, 1, &[], &[d.id]).await,
        StatusCode::OK
    );
    for seq in 1..=200 {
        st.sse.wake(a.tenant, seq);
    }
    assert_eq!(next_event(&mut stream).await, None);
}

/// A removal between a stream's check and its first event is heard: the stream subscribes
/// before it checks.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_removal_while_a_stream_opens_is_not_missed() {
    let st = setup().await;
    let app = build_router(st.clone());
    let a = signup(&st, &app).await;

    // Hold the open at its check.
    let mut hold = st.pool.begin().await.unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *hold)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM devices WHERE client_id = $1 FOR UPDATE")
        .bind(a.owner.id)
        .execute(&mut *hold)
        .await
        .unwrap();
    let opening = tokio::spawn({
        let (app, token) = (app.clone(), a.owner.token.clone());
        async move { get(&app, "/sync/stream", &token).await }
    });
    wait_for_waiters(&st, pid, 1).await;
    st.sse.end_streams(a.tenant, &[a.owner.id]);
    hold.rollback().await.unwrap();

    let mut stream = opening.await.unwrap().into_body();
    assert_eq!(next_event(&mut stream).await, None);
}

/// Every read that meets a removal or an approval half-way waits for it and follows its
/// outcome.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn reads_wait_for_a_removal_or_approval_in_progress() {
    let st = setup().await;
    let app = build_router(st.clone());
    let a = signup(&st, &app).await;
    push(&app, &a.owner, 1).await;

    for (from, to) in [("active", "revoked"), ("pending", "active")] {
        let d = add_device(&st, &a, from).await;
        for path in READS {
            sqlx::query("UPDATE devices SET status = $2 WHERE client_id = $1")
                .bind(d.id)
                .bind(from)
                .execute(&st.pool)
                .await
                .unwrap();
            let mut change = st.pool.begin().await.unwrap();
            let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
                .fetch_one(&mut *change)
                .await
                .unwrap();
            sqlx::query("UPDATE devices SET status = $2 WHERE client_id = $1")
                .bind(d.id)
                .bind(to)
                .execute(&mut *change)
                .await
                .unwrap();
            let read = tokio::spawn({
                let (app, token) = (app.clone(), d.token.clone());
                async move { get(&app, path, &token).await.status() }
            });
            wait_for_waiters(&st, pid, 1).await;
            change.commit().await.unwrap();
            assert_eq!(
                read.await.unwrap() == StatusCode::FORBIDDEN,
                to == "revoked",
                "{from} to {to}: {path}"
            );
        }
    }
}

/// The other order: a removal isn't confirmed while a read for that device is still running.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_removal_waits_for_a_read_in_progress() {
    let st = setup().await;
    let app = build_router(st.clone());
    let a = signup(&st, &app).await;
    let d = add_device(&st, &a, "active").await;

    let caller = AuthTenant {
        user_id: a.user,
        tenant_id: a.tenant,
        client_id: Some(d.id),
        sign_in: None,
        expires_at: i64::MAX,
    };
    // Stamp first, so the held read below doesn't lock the row by stamping it.
    let resp = get(&app, "/sync/pull?since=0", &d.token).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (mut read, _) = capability::begin_gated_read(&st.pool, &caller, &Default::default())
        .await
        .unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *read)
        .await
        .unwrap();

    let remove = [d.id];
    let (removal, ()) = tokio::join!(change_roster(&app, &a, 1, &[], &remove), async {
        wait_for_waiters(&st, pid, 1).await;
        read.commit().await.unwrap();
    });
    assert_eq!(removal, StatusCode::OK);
    let resp = get(&app, "/sync/pull?since=0", &d.token).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

/// A device can't hold off its own removal by reading again and again: a read that arrives
/// while the removal waits for an earlier one queues behind it.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_new_read_does_not_overtake_a_waiting_removal() {
    let st = setup().await;
    let app = build_router(st.clone());
    let a = signup(&st, &app).await;
    for path in READS {
        let d = add_device(&st, &a, "active").await;
        let (counter,): (i64,) =
            sqlx::query_as("SELECT counter FROM device_roster WHERE workspace_id = $1")
                .bind(a.tenant)
                .fetch_one(&st.pool)
                .await
                .unwrap();
        // Stamp first, so the read below doesn't lock the row by stamping it.
        get(&app, "/sync/pull?since=0", &d.token).await;

        let mut earlier = st.pool.begin().await.unwrap();
        devices::require_active_caller_locked(&mut earlier, a.tenant, Some(d.id))
            .await
            .unwrap();
        let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
            .fetch_one(&mut *earlier)
            .await
            .unwrap();
        let remove = [d.id];
        let (removal, read) = tokio::join!(change_roster(&app, &a, counter + 1, &[], &remove), {
            let (st, app, d) = (&st, &app, &d);
            async move {
                wait_for_waiters(st, pid, 1).await;
                let (removal_pid,): (i32,) = sqlx::query_as(
                    "SELECT pid FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
                )
                .bind(pid)
                .fetch_one(&st.pool)
                .await
                .unwrap();
                let release = async {
                    wait_for_waiters(st, removal_pid, 1).await;
                    earlier.commit().await.unwrap();
                };
                tokio::join!(get(app, path, &d.token), release).0.status()
            }
        });
        assert_eq!(removal, StatusCode::OK);
        assert_eq!(read, StatusCode::FORBIDDEN, "{path}");
    }
}

/// The person removing a device hangs up while the removal is being saved. It was saved, so
/// the removed device's open stream must have ended.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn hanging_up_during_a_removal_still_ends_the_stream() {
    let st = setup().await;
    let app = build_router(st.clone());
    let a = signup(&st, &app).await;

    // Run the removal one step at a time, looking in between whether it has been saved. The
    // step that would hear so from the database never runs: the request is dropped instead.
    // The pause lets the database handle what a step sent. On a slow machine it can be too
    // short to catch that moment, so try again with a longer one.
    for (counter, pause) in [(1, 20), (2, 200), (3, 2000)] {
        let d = add_device(&st, &a, "active").await;
        let mut theirs = get(&app, "/sync/stream", &d.token).await.into_body();
        let remove = [d.id];
        let mut removal = Box::pin(change_roster(&app, &a, counter, &[], &remove));
        let mut saved = false;
        while !saved {
            if futures_util::poll!(removal.as_mut()).is_ready() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(pause)).await;
            (saved,) =
                sqlx::query_as("SELECT status = 'revoked' FROM devices WHERE client_id = $1")
                    .bind(d.id)
                    .fetch_one(&st.pool)
                    .await
                    .unwrap();
        }
        drop(removal);
        if saved {
            push(&app, &a.owner, 1).await;
            assert_eq!(next_event(&mut theirs).await, None, "the stream ended");
            return;
        }
    }
    panic!("never caught the removal between its commit and the answer");
}

/// The device is removed while storage is asked whether the snapshot is there. It gets no
/// download link, no link to upload the same snapshot again, and can't put another in its
/// place.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_device_removed_while_storage_is_asked_gets_no_snapshot_link() {
    let storage = support::StubStorage::start().await;
    let st = setup_with(&format!(
        "[storage]\nendpoint = \"{}\"\nregion = \"us-east-1\"\nbucket = \"yapstack\"\n\
         access_key_id = \"k\"\nsecret_access_key = \"s\"\n",
        storage.endpoint
    ))
    .await;
    let app = build_router(st.clone());
    let a = signup(&st, &app).await;
    push(&app, &a.owner, 1).await;
    let snapshot = |hash: &str| json!({ "sha256": hash.repeat(32), "size": 10, "generation": 1, "baseline_seq": 1 });
    let (path, token) = ("/snapshot/presign", Some(a.owner.token.as_str()));
    let resp = send(&app, "POST", path, token, Some(snapshot("ab"))).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let key = body_json(resp).await["object_key"]
        .as_str()
        .unwrap()
        .to_string();

    // The uploads come first, while the object is still missing.
    for (counter, method, path, body) in [
        (1, "POST", path, Some(snapshot("ab"))),
        (2, "POST", path, Some(snapshot("cd"))),
        (3, "GET", "/snapshot", None),
    ] {
        if method == "GET" {
            storage.put(&key);
            let v = body_json(get(&app, path, &a.owner.token).await).await;
            assert_eq!(v["present"], true);
        }
        let d = add_device(&st, &a, "active").await;
        let paused = storage.pause().await;
        let request = send(&app, method, path, Some(&d.token), body);
        let (resp, removal) = tokio::join!(request, async {
            storage.asked().await;
            let removal = change_roster(&app, &a, counter, &[], &[d.id]).await;
            drop(paused);
            removal
        });
        assert_eq!(removal, StatusCode::OK);
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{counter}: {path}");
    }
}

/// One device's requests arriving together don't deadlock on its row, also on the first one
/// after an app update, when each wants to record the new level.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn one_devices_reads_at_the_same_time_all_succeed() {
    let st = setup().await;
    let app = build_router(st.clone());
    let a = signup(&st, &app).await;
    for round in 0..20 {
        sqlx::query("UPDATE devices SET capability_seen_at = NULL WHERE client_id = $1")
            .bind(a.owner.id)
            .execute(&st.pool)
            .await
            .unwrap();
        let pull = || get(&app, "/sync/pull?since=0", &a.owner.token);
        let (r1, r2, r3, r4) = tokio::join!(pull(), pull(), pull(), pull());
        for r in [r1, r2, r3, r4] {
            assert_eq!(r.status(), StatusCode::OK, "round {round}");
        }
    }
}
