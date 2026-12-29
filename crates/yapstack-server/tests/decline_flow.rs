// SPDX-License-Identifier: AGPL-3.0-only
//! Declining a join request (CRYPTO_SPEC §15.10, tests PC23 and the relay half of PC24),
//! against a LIVE Postgres: `#[ignore]`-gated like the other relay integration suites. Run
//! with
//!
//! ```text
//! DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/yapstack_test \
//!   cargo test -p yapstack-server --test decline_flow -- --ignored
//! ```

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
use yapstack_common::auth::DevicesResponse;
use yapstack_server::{build_router, AppState, Config};

const VAULT_KEY: [u8; 32] = [0x33; 32];
const SALT_ENC: [u8; 16] = [0x22; 16];
const RECOVERY_KEY: [u8; 20] = [0x5a; 20];

async fn setup_with(extra: &str) -> AppState {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL for --ignored tests");
    let pool = yapstack_server::db::connect(&url).await.unwrap();
    yapstack_server::db::migrate(&pool).await.unwrap();
    let cfg = Config::from_toml_str(&format!(
        "database_url = \"{url}\"\njwt_secret = \"test-secret\"\nserver_pepper = \"test-pepper\"\n\
         \n[ratelimit]\nlogin_per_minute = 200\n{extra}"
    ))
    .unwrap();
    AppState::new(pool, cfg)
}

#[derive(Clone)]
struct Device {
    id: Uuid,
    access: String,
    refresh: String,
}

struct Account {
    st: AppState,
    app: Router,
    tenant: Uuid,
    email: String,
    auth_key: String,
    owner: Device,
}

fn key_seed(id: Uuid) -> [u8; 32] {
    yapstack_crypto::hkdf::expand(id.as_bytes(), b"test-device-seed", 32)
        .try_into()
        .unwrap()
}

fn public_key(id: Uuid) -> [u8; 32] {
    ed25519_dalek::SigningKey::from_bytes(&key_seed(id))
        .verifying_key()
        .to_bytes()
}

/// A signed roster that lists `devices`, like the app's.
fn signed_roster(counter: i64, devices: &[Uuid]) -> (Value, String) {
    let roster = json!({
        "version": 1, "counter": counter, "vault_key_epoch": 0, "devices": devices
    });
    let sig = yapstack_crypto::sign::sign_roster(&VAULT_KEY, roster.to_string().as_bytes());
    (roster, B64.encode(sig))
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    let body = body.map_or_else(Body::empty, |v| Body::from(v.to_string()));
    let resp: Response = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

impl Account {
    async fn new() -> Self {
        Self::with(setup_with("").await).await
    }

    async fn with(st: AppState) -> Self {
        let app = build_router(st.clone());
        let stretch = yapstack_crypto::kdf::client_stretch(b"pw", &SALT_ENC).unwrap();
        let auth_key = B64.encode(yapstack_crypto::kdf::split_keys(&stretch).0);
        let email = format!("decline-{}@example.com", Uuid::new_v4());
        let wrapped = B64.encode([0x01u8; 73]);
        let id = Uuid::new_v4();
        let (roster, signature) = signed_roster(0, &[id]);
        let body = json!({
            "email": email, "auth_key": auth_key, "salt_enc": B64.encode(SALT_ENC),
            "recovery_auth_key": B64.encode(RECOVERY_KEY),
            "wrapped_vault_key_password": wrapped, "wrapped_vault_key_recovery": wrapped,
            "device_list": {
                "device_list": roster, "signature": signature,
                "counter": 0, "vault_key_epoch": 0, "client_id": id,
                "ed25519_pub": B64.encode(public_key(id)), "label": "owner"
            }
        });
        let (status, v) = send(&app, "POST", "/auth/signup", None, Some(body)).await;
        assert_eq!(status, StatusCode::OK);
        Self {
            st,
            app,
            tenant: v["tenant_id"].as_str().unwrap().parse().unwrap(),
            email,
            auth_key,
            owner: device(id, &v),
        }
    }

    /// Sign in as `id` with the password, or with the recovery code.
    async fn sign_in(&self, id: Uuid, recovery: bool) -> Device {
        let (_, v) = send(
            &self.app,
            "POST",
            "/auth/login/begin",
            None,
            Some(json!({ "email": self.email })),
        )
        .await;
        let nonce = v["nonce"].as_str().unwrap().to_string();
        let message = yapstack_crypto::sign::login_pop_message(
            &B64.decode(&nonce).unwrap(),
            id.as_bytes(),
            &public_key(id),
            &self.email,
        );
        let proof = yapstack_crypto::sign::sign_login_pop(&key_seed(id), &message);
        let mut body = json!({
            "email": self.email, "client_id": id, "ed25519_pub": B64.encode(public_key(id)),
            "label": "other", "platform": "windows", "nonce": nonce, "proof": B64.encode(proof)
        });
        let path = if recovery {
            body["recovery_auth_key"] = json!(B64.encode(RECOVERY_KEY));
            "/auth/recover"
        } else {
            body["auth_key"] = json!(self.auth_key);
            "/auth/login/finish"
        };
        let (status, v) = send(&self.app, "POST", path, None, Some(body)).await;
        assert_eq!(status, StatusCode::OK);
        device(id, &v)
    }

    /// The id of `id`'s request in the device list. Any id, if it isn't listed.
    async fn request_id(&self, id: Uuid) -> Uuid {
        let token = Some(self.owner.access.as_str());
        let (_, v) = send(&self.app, "GET", "/devices", token, None).await;
        let rows = v["devices"].as_array().unwrap();
        rows.iter()
            .find(|r| r["client_id"] == json!(id))
            .map_or_else(Uuid::new_v4, |r| {
                serde_json::from_value(r["request_id"].clone()).unwrap()
            })
    }

    /// Decline the request that is in the list now.
    async fn decline(&self, by: &Device, target: Uuid) -> (StatusCode, Value) {
        let request = self.request_id(target).await;
        self.decline_request(by, target, request).await
    }

    async fn decline_request(
        &self,
        by: &Device,
        target: Uuid,
        request: Uuid,
    ) -> (StatusCode, Value) {
        let body = json!({ "client_id": target, "request_id": request });
        let path = "/devices/decline";
        send(&self.app, "POST", path, Some(&by.access), Some(body)).await
    }

    /// `by` uploads roster `counter` listing `devices`.
    async fn put_roster(
        &self,
        by: &Device,
        counter: i64,
        devices: &[Uuid],
        removed: &[Uuid],
    ) -> (StatusCode, Value) {
        let (roster, signature) = signed_roster(counter, devices);
        let body = json!({
            "device_list": roster, "signature": signature, "counter": counter,
            "vault_key_epoch": 0, "active_devices": devices, "revoked_devices": removed,
            "current_auth_key": self.auth_key
        });
        let path = "/devices/roster";
        send(&self.app, "PUT", path, Some(&by.access), Some(body)).await
    }

    async fn refresh(&self, token: &str) -> (StatusCode, Value) {
        let body = json!({ "refresh_token": token });
        send(&self.app, "POST", "/auth/refresh", None, Some(body)).await
    }

    /// `(status, declined)` of `id`, as `viewer` sees it in the device list.
    async fn listed(&self, viewer: &Device, id: Uuid) -> (String, bool) {
        let (status, v) = send(&self.app, "GET", "/devices", Some(&viewer.access), None).await;
        assert_eq!(status, StatusCode::OK);
        let rows = v["devices"].as_array().unwrap();
        let mine: Vec<&Value> = rows
            .iter()
            .filter(|r| r["client_id"] == json!(id))
            .collect();
        assert_eq!(mine.len(), 1, "one entry per device");
        (
            mine[0]["status"].as_str().unwrap().to_string(),
            mine[0]["declined"].as_bool().unwrap(),
        )
    }

    async fn roster_lists(&self, id: Uuid) -> bool {
        let (_, v) = send(
            &self.app,
            "GET",
            "/devices/roster",
            Some(&self.owner.access),
            None,
        )
        .await;
        let devices = v["device_list"]["devices"].as_array().unwrap();
        devices.contains(&json!(id))
    }

    /// Wait until `n` requests are queued behind the connection `pid`.
    async fn wait_for_queue(&self, pid: i32, n: i64) {
        for _ in 0..500 {
            let (queued,): (i64,) = sqlx::query_as(
                "WITH RECURSIVE q(pid) AS ( \
                     SELECT $1::int UNION \
                     SELECT a.pid FROM pg_stat_activity a \
                     JOIN q ON q.pid = ANY(pg_blocking_pids(a.pid)) \
                 ) SELECT count(*) - 1 FROM q",
            )
            .bind(pid)
            .fetch_one(&self.st.pool)
            .await
            .unwrap();
            if queued >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("expected {n} requests to be waiting");
    }

    /// Lock the rows `sql` selects, for the account (`$1`), until the transaction ends.
    async fn hold(&self, sql: &str) -> (sqlx::Transaction<'static, sqlx::Postgres>, i32) {
        let mut tx = self.st.pool.begin().await.unwrap();
        let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        sqlx::query(sql)
            .bind(self.tenant)
            .execute(&mut *tx)
            .await
            .unwrap();
        (tx, pid)
    }
}

fn device(id: Uuid, tokens: &Value) -> Device {
    Device {
        id,
        access: tokens["access_token"].as_str().unwrap().to_string(),
        refresh: tokens["refresh_token"].as_str().unwrap().to_string(),
    }
}

fn revoked(declined: bool) -> (String, bool) {
    ("revoked".into(), declined)
}

fn push_body(id: Uuid) -> Value {
    json!({ "changes": [{
        "client_id": id, "client_seq": 1, "ciphertext": B64.encode(b"opaque"),
        "schema_version": 22, "engine_version": 16003
    }]})
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn only_an_active_device_declines_and_only_a_waiting_one() {
    let a = Account::new().await;
    let other = Account::new().await;
    let waiting = a.sign_in(Uuid::new_v4(), false).await;
    let second = a.sign_in(Uuid::new_v4(), false).await;
    let removed = a.sign_in(Uuid::new_v4(), false).await;
    let all = [a.owner.id, second.id, removed.id];
    assert_eq!(a.put_roster(&a.owner, 1, &all, &[]).await.0, StatusCode::OK);
    let kept = [a.owner.id, second.id];
    let (status, _) = a.put_roster(&a.owner, 2, &kept, &[removed.id]).await;
    assert_eq!(status, StatusCode::OK);
    let (user,): (Uuid,) = sqlx::query_as("SELECT id FROM users WHERE email = $1")
        .bind(&a.email)
        .fetch_one(&a.st.pool)
        .await
        .unwrap();
    let device_less = Device {
        access: a
            .st
            .jwt
            .issue_access(user, a.tenant, None, Uuid::new_v4())
            .unwrap(),
        ..a.owner.clone()
    };

    for (who, by) in [
        ("itself", &waiting),
        ("a removed device", &removed),
        ("a device-less sign-in", &device_less),
    ] {
        let (status, _) = a.decline(by, waiting.id).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "declined by {who}");
    }
    assert_eq!(a.listed(&a.owner, waiting.id).await.0, "pending");

    for id in [second.id, a.owner.id] {
        let (status, v) = a.decline(&a.owner, id).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(v["code"], "already_approved");
        assert_eq!(a.listed(&a.owner, id).await, ("active".into(), false));
    }
    // Not waiting, not in this account, or not known at all: the same answer.
    let theirs = other.sign_in(Uuid::new_v4(), false).await;
    for id in [removed.id, theirs.id, Uuid::new_v4()] {
        let (status, _) = a.decline(&a.owner, id).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    assert_eq!(a.listed(&a.owner, removed.id).await, revoked(false));
    assert_eq!(other.listed(&other.owner, theirs.id).await.0, "pending");

    // Any active device may, also one that isn't the account's first.
    assert_eq!(a.decline(&second, waiting.id).await.0, StatusCode::OK);
    assert_eq!(a.listed(&a.owner, waiting.id).await, revoked(true));
    assert!(!a.roster_lists(waiting.id).await);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_declined_device_loses_its_sign_in_and_is_told_why() {
    let a = Account::new().await;
    let d = a.sign_in(Uuid::new_v4(), false).await;
    let approved = a.sign_in(Uuid::new_v4(), false).await;
    let ids = [a.owner.id, approved.id];
    assert_eq!(a.put_roster(&a.owner, 1, &ids, &[]).await.0, StatusCode::OK);
    // Its last renewal went through, but it may not have got the reply.
    let (status, renewed) = a.refresh(&d.refresh).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(a.decline(&a.owner, d.id).await.0, StatusCode::OK);

    // While its access token still runs, the device list tells it.
    assert_eq!(a.listed(&d, d.id).await, revoked(true));
    for (method, path, body) in [
        ("GET", "/sync/pull?since=0", None),
        ("POST", "/sync/push", Some(push_body(d.id))),
    ] {
        let (status, _) = send(&a.app, method, path, Some(&d.access), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    // After that, the refused renewal does, and a removed device's says it was removed.
    for token in [&d.refresh, renewed["refresh_token"].as_str().unwrap()] {
        let (status, v) = a.refresh(token).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(v["code"], "device_declined");
    }
    let (status, _) = a
        .put_roster(&a.owner, 2, &[a.owner.id], &[approved.id])
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, v) = a.refresh(&approved.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(v["code"], "device_removed");
    // A token that isn't the relay's learns nothing.
    let (status, v) = a.refresh("not a token").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(v["code"], "unauthorized");

    // The list as a released app reads it, which knows nothing of `declined`.
    let (_, v) = send(&a.app, "GET", "/devices", Some(&a.owner.access), None).await;
    let list: DevicesResponse = serde_json::from_value(v).unwrap();
    let row = list.devices.iter().find(|r| r.client_id == d.id).unwrap();
    assert_eq!(row.status, "revoked");

    // A second decline, or one whose reply was lost, succeeds and changes nothing.
    let stamp = || async {
        let (at,): (Option<chrono::DateTime<chrono::Utc>>,) =
            sqlx::query_as("SELECT declined_at FROM devices WHERE client_id = $1")
                .bind(d.id)
                .fetch_one(&a.st.pool)
                .await
                .unwrap();
        at.unwrap()
    };
    let first = stamp().await;
    assert_eq!(a.decline(&a.owner, d.id).await.0, StatusCode::OK);
    assert_eq!(stamp().await, first);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn asking_again_makes_one_request_that_can_be_approved() {
    let a = Account::new().await;
    let d = a.sign_in(Uuid::new_v4(), false).await;
    assert_eq!(a.decline(&a.owner, d.id).await.0, StatusCode::OK);

    // While it is declined it can't be approved, and the roster stays as it was.
    let ids = [a.owner.id, d.id];
    let (status, v) = a.put_roster(&a.owner, 1, &ids, &[]).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(v["code"], "device_declined");
    assert!(!a.roster_lists(d.id).await);

    // `listed` checks that there is one entry.
    let again = a.sign_in(d.id, false).await;
    assert_eq!(a.listed(&again, d.id).await, ("pending".into(), false));
    let (status, v) = a.refresh(&d.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "the old sign-in is over");
    assert_eq!(v["code"], "unauthorized", "and it isn't declined any more");
    assert_eq!(a.refresh(&again.refresh).await.0, StatusCode::OK);

    assert_eq!(a.put_roster(&a.owner, 1, &ids, &[]).await.0, StatusCode::OK);
    assert_eq!(a.listed(&again, d.id).await, ("active".into(), false));
    // Its past doesn't block the next approval, which names every member.
    let third = a.sign_in(Uuid::new_v4(), false).await;
    let ids = [a.owner.id, d.id, third.id];
    assert_eq!(a.put_roster(&a.owner, 2, &ids, &[]).await.0, StatusCode::OK);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn recovery_works_after_a_decline_and_cannot_be_interrupted_by_one() {
    let a = Account::new().await;
    let id = a.sign_in(Uuid::new_v4(), false).await.id;
    assert_eq!(a.decline(&a.owner, id).await.0, StatusCode::OK);

    // Between the recovery sign-in and the roster it uploads, a decline is refused.
    let d = a.sign_in(id, true).await;
    assert_eq!(a.listed(&d, id).await, ("pending".into(), false));
    let (status, v) = a.decline(&a.owner, id).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(v["code"], "recovering");
    let ids = [a.owner.id, id];
    assert_eq!(a.put_roster(&d, 1, &ids, &[]).await.0, StatusCode::OK);
    assert_eq!(a.listed(&d, id).await, ("active".into(), false));

    // A removed device still gets no grant (SYNC_SPEC §15.D), so it can be declined.
    let (status, _) = a.put_roster(&a.owner, 2, &[a.owner.id], &[id]).await;
    assert_eq!(status, StatusCode::OK);
    let d = a.sign_in(id, true).await;
    let (status, _) = a.put_roster(&d, 3, &ids, &[]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(a.decline(&a.owner, id).await.0, StatusCode::OK);
}

/// Two people decide on the same request, and one decision arrives late. The device has asked
/// again by then, and nobody has looked at that request.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_late_decline_leaves_a_newer_request_alone() {
    let a = Account::new().await;
    let id = a.sign_in(Uuid::new_v4(), false).await.id;
    let first = a.request_id(id).await;
    let other = a.sign_in(Uuid::new_v4(), false).await.id;
    assert_ne!(a.request_id(other).await, first);
    // Another sign-in while it is waiting is still the same request.
    a.sign_in(id, false).await;
    assert_eq!(a.request_id(id).await, first);

    // Asking again by password, and with the recovery code.
    for recovery in [false, true] {
        let seen = a.request_id(id).await;
        for _ in 0..2 {
            let (status, _) = a.decline_request(&a.owner, id, seen).await;
            assert_eq!(status, StatusCode::OK);
        }
        let d = a.sign_in(id, recovery).await;
        let now = a.request_id(id).await;
        assert_ne!(now, seen);
        let (status, v) = a.decline_request(&a.owner, id, seen).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(v["code"], "request_changed");
        assert_eq!(a.listed(&a.owner, id).await, ("pending".into(), false));
        assert_eq!(a.refresh(&d.refresh).await.0, StatusCode::OK);
        assert_eq!(a.request_id(id).await, now);
    }

    // Once it is approved or removed, that is the answer, whatever the request.
    let both = [a.owner.id, id];
    assert_eq!(
        a.put_roster(&a.owner, 1, &both, &[]).await.0,
        StatusCode::OK
    );
    let (_, v) = a.decline_request(&a.owner, id, first).await;
    assert_eq!(v["code"], "already_approved");
    let (status, _) = a.put_roster(&a.owner, 2, &[a.owner.id], &[id]).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = a.decline_request(&a.owner, id, first).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A removed device that asks again makes a new request too.
    let removed = a.request_id(id).await;
    a.sign_in(id, false).await;
    let (_, v) = a.decline_request(&a.owner, id, removed).await;
    assert_eq!(v["code"], "request_changed");
}

/// The late decline is already waiting for the row when the device asks again.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_decline_that_waits_for_a_new_request_does_not_turn_it_down() {
    let a = Account::new().await;
    let id = a.sign_in(Uuid::new_v4(), false).await.id;
    let first = a.request_id(id).await;
    assert_eq!(a.decline(&a.owner, id).await.0, StatusCode::OK);

    let (tx, pid) = a
        .hold("SELECT 1 FROM devices WHERE workspace_id = $1 AND status = 'revoked' FOR UPDATE")
        .await;
    let late = async {
        a.wait_for_queue(pid, 1).await;
        a.decline_request(&a.owner, id, first).await
    };
    let release = async {
        a.wait_for_queue(pid, 2).await;
        tx.commit().await.unwrap();
    };
    let (_, (status, v), ()) = tokio::join!(a.sign_in(id, false), late, release);
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(v["code"], "request_changed");
    assert_eq!(a.listed(&a.owner, id).await, ("pending".into(), false));
}

/// A recovery that was given up can be declined once its grant has run out. The leftovers go.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn an_expired_recovery_can_be_declined() {
    let a = Account::new().await;
    let d = a.sign_in(Uuid::new_v4(), true).await;
    let set_age = |minutes: i32| {
        sqlx::query(
            "UPDATE devices SET recovery_grant_at = now() - make_interval(mins => $2) \
             WHERE client_id = $1",
        )
        .bind(d.id)
        .bind(minutes)
        .execute(&a.st.pool)
    };
    set_age(14).await.unwrap();
    assert_eq!(a.decline(&a.owner, d.id).await.1["code"], "recovering");
    set_age(16).await.unwrap();
    assert_eq!(a.decline(&a.owner, d.id).await.0, StatusCode::OK);
    let (left,): (bool,) = sqlx::query_as(
        "SELECT recovery_grant_at IS NOT NULL OR recovered_at IS NOT NULL \
         FROM devices WHERE client_id = $1",
    )
    .bind(d.id)
    .fetch_one(&a.st.pool)
    .await
    .unwrap();
    assert!(!left);
}

/// Decline and a recovery sign-in at the same moment. Whichever comes first, the device ends
/// up waiting with a grant that works.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn decline_against_recovery_never_stops_the_recovery() {
    for recovery_first in [true, false] {
        let a = Account::new().await;
        let id = a.sign_in(Uuid::new_v4(), false).await.id;
        let (held, pid) = a
            .hold("SELECT 1 FROM devices WHERE workspace_id = $1 AND status = 'pending' FOR UPDATE")
            .await;
        let recover = async {
            if !recovery_first {
                a.wait_for_queue(pid, 1).await;
            }
            a.sign_in(id, true).await
        };
        let decline = async {
            if recovery_first {
                a.wait_for_queue(pid, 1).await;
            }
            a.decline(&a.owner, id).await
        };
        let release = async {
            a.wait_for_queue(pid, 2).await;
            held.commit().await.unwrap();
        };
        let (d, declined, ()) = tokio::join!(recover, decline, release);
        if recovery_first {
            assert_eq!(declined.0, StatusCode::CONFLICT);
            assert_eq!(declined.1["code"], "recovering");
        } else {
            assert_eq!(declined.0, StatusCode::OK);
        }
        assert_eq!(a.listed(&d, id).await, ("pending".into(), false));
        let ids = [a.owner.id, id];
        assert_eq!(a.put_roster(&d, 1, &ids, &[]).await.0, StatusCode::OK);
        assert_eq!(a.refresh(&d.refresh).await.0, StatusCode::OK);
    }
}

/// Decline and approve at the same moment: the first in the queue for the roster wins, and
/// the device row and the signed roster agree.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn decline_against_approve_has_one_winner() {
    for approve_first in [true, false] {
        let a = Account::new().await;
        let d = a.sign_in(Uuid::new_v4(), false).await;
        let ids = [a.owner.id, d.id];
        let (held, pid) = a
            .hold("SELECT 1 FROM device_roster WHERE workspace_id = $1 FOR UPDATE")
            .await;
        let approve = async {
            if !approve_first {
                a.wait_for_queue(pid, 1).await;
            }
            a.put_roster(&a.owner, 1, &ids, &[]).await
        };
        let decline = async {
            if approve_first {
                a.wait_for_queue(pid, 1).await;
            }
            a.decline(&a.owner, d.id).await
        };
        let release = async {
            a.wait_for_queue(pid, 2).await;
            held.commit().await.unwrap();
        };
        let (approved, declined, ()) = tokio::join!(approve, decline, release);

        let loser = if approve_first {
            assert_eq!(approved.0, StatusCode::OK);
            assert_eq!(a.listed(&a.owner, d.id).await, ("active".into(), false));
            (declined, "already_approved")
        } else {
            assert_eq!(declined.0, StatusCode::OK);
            assert_eq!(a.listed(&a.owner, d.id).await, revoked(true));
            (approved, "device_declined")
        };
        assert_eq!(loser.0 .0, StatusCode::CONFLICT);
        assert_eq!(loser.0 .1["code"], loser.1);
        assert_eq!(a.roster_lists(d.id).await, approve_first);
    }
}

/// A removal of the declining device that commits first is seen by the decline.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_device_being_removed_cannot_still_decline() {
    let a = Account::new().await;
    let thief = a.sign_in(Uuid::new_v4(), false).await;
    let ids = [a.owner.id, thief.id];
    assert_eq!(a.put_roster(&a.owner, 1, &ids, &[]).await.0, StatusCode::OK);
    let d = a.sign_in(Uuid::new_v4(), false).await;

    let (held, pid) = a
        .hold("SELECT 1 FROM device_roster WHERE workspace_id = $1 FOR UPDATE")
        .await;
    let (kept, gone) = ([a.owner.id], [thief.id]);
    let decline = async {
        a.wait_for_queue(pid, 1).await;
        a.decline(&thief, d.id).await.0
    };
    let release = async {
        a.wait_for_queue(pid, 2).await;
        held.commit().await.unwrap();
    };
    let (removal, declined, ()) =
        tokio::join!(a.put_roster(&a.owner, 2, &kept, &gone), decline, release);
    assert_eq!(removal.0, StatusCode::OK);
    assert_eq!(declined, StatusCode::FORBIDDEN);
    assert_eq!(a.listed(&a.owner, d.id).await.0, "pending");
}

/// A renewal that is running when the device is declined can't leave it a working sign-in.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_renewal_racing_a_decline_does_not_survive_it() {
    let a = Account::new().await;
    let d = a.sign_in(Uuid::new_v4(), false).await;
    let (held, pid) = a
        .hold("SELECT 1 FROM refresh_tokens WHERE workspace_id = $1 FOR UPDATE")
        .await;
    let decline = async {
        a.wait_for_queue(pid, 1).await;
        a.decline(&a.owner, d.id).await.0
    };
    let release = async {
        a.wait_for_queue(pid, 2).await;
        held.commit().await.unwrap();
    };
    let (renewed, declined, ()) = tokio::join!(a.refresh(&d.refresh), decline, release);
    assert_eq!(renewed.0, StatusCode::OK, "the renewal was first");
    assert_eq!(declined, StatusCode::OK);
    let (live,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM refresh_tokens WHERE client_id = $1 AND NOT revoked")
            .bind(d.id)
            .fetch_one(&a.st.pool)
            .await
            .unwrap();
    assert_eq!(live, 0);
    let renewed = renewed.1["refresh_token"].as_str().unwrap().to_string();
    assert_eq!(a.refresh(&renewed).await.1["code"], "device_declined");
}

/// The database's own rules, which also hold for routes added later: `declined_at` only on a
/// `revoked` row, and gone as soon as the row leaves `revoked`.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_database_keeps_declined_on_revoked_rows_only() {
    let a = Account::new().await;
    let d = a.sign_in(Uuid::new_v4(), false).await;
    let refused = sqlx::query("UPDATE devices SET declined_at = now() WHERE client_id = $1")
        .bind(d.id)
        .execute(&a.st.pool)
        .await
        .unwrap_err();
    assert!(refused
        .to_string()
        .contains("devices_declined_only_when_revoked"));

    for status in ["pending", "active"] {
        sqlx::query(
            "UPDATE devices SET status = 'revoked', declined_at = now() WHERE client_id = $1",
        )
        .bind(d.id)
        .execute(&a.st.pool)
        .await
        .unwrap();
        // A statement that doesn't mention `declined_at`, like those of an older relay.
        sqlx::query("UPDATE devices SET status = $2 WHERE client_id = $1")
            .bind(d.id)
            .bind(status)
            .execute(&a.st.pool)
            .await
            .unwrap();
        assert_eq!(a.listed(&a.owner, d.id).await, (status.into(), false));
    }
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn declines_are_advertised_and_rate_limited() {
    let a = Account::with(setup_with("push_per_minute = 2\n").await).await;
    let (_, v) = send(&a.app, "GET", "/sync/info", None, None).await;
    assert_eq!(v["decline"], 1);

    let id = Uuid::new_v4();
    for expected in [
        StatusCode::NOT_FOUND,
        StatusCode::NOT_FOUND,
        StatusCode::TOO_MANY_REQUESTS,
    ] {
        assert_eq!(a.decline(&a.owner, id).await.0, expected);
    }
}
