// SPDX-License-Identifier: AGPL-3.0-only
//! `POST /auth/sign-out`, against a LIVE Postgres and as the restricted role that the default
//! deployment serves with.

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
use yapstack_server::auth::require_live_sign_in;
use yapstack_server::error::AppError;
use yapstack_server::extract::AuthTenant;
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
        let url = std::env::var("DATABASE_URL").expect("DATABASE_URL for --ignored tests");
        let owner = db::connect(&url).await.unwrap();
        db::migrate(&owner).await.unwrap();
        let pool = db::connect(&format!("{url}?options=-c%20role%3Dyapstack_app"))
            .await
            .unwrap();
        let config = format!(
            "database_url = \"{url}\"\njwt_secret = \"test-secret\"\nserver_pepper = \"p\"\n"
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

    /// Sign in as an older app does, without naming a device.
    async fn sign_in_without_device(&self) -> Value {
        let body = json!({ "email": self.email });
        let (_, v) = send(&self.app, "/auth/login/begin", None, body).await;
        let body = json!({ "email": self.email, "auth_key": self.auth_key, "nonce": v["nonce"] });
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

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn signing_out_ends_this_devices_sign_ins_and_nothing_else() {
    let a = Account::new().await;
    let other = a.sign_in(Uuid::new_v4()).await;
    let older = a.sign_in(a.device).await;
    let (status, renewed) = a.renew(&a.tokens).await;
    assert_eq!(status, StatusCode::OK);
    let (_, info) = send(&a.app, "/sync/info", None, Value::Null).await;
    assert_eq!(info["sign_out"], 1);

    let latest = a.sign_in(a.device).await;
    for _ in 0..2 {
        a.sign_out(&latest["refresh_token"]).await;
    }
    for (what, tokens) in [
        ("latest", &latest),
        ("older", &older),
        ("renewed", &renewed),
    ] {
        let (status, _) = a.renew(tokens).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{what}");
    }
    assert_eq!(a.renew(&other).await.0, StatusCode::OK);

    // It is still an approved device on the same list, and signs in as before.
    let row: (String, Value) = sqlx::query_as(
        "SELECT d.status, r.device_list FROM devices d \
         JOIN device_roster r USING (workspace_id) WHERE d.client_id = $1",
    )
    .bind(a.device)
    .fetch_one(&a.owner)
    .await
    .unwrap();
    assert_eq!(row, ("active".into(), json!({ "devices": [a.device] })));
    let again = a.sign_in(a.device).await;
    assert_eq!(a.renew(&again).await.0, StatusCode::OK);
}

/// A renewal whose reply was lost can be asked for again, but not once the device signed out,
/// whichever of the two tokens the sign-out showed.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_lost_renewal_cannot_be_asked_for_again_after_signing_out() {
    for with_the_new_one in [true, false] {
        let a = Account::new().await;
        let (status, renewed) = a.renew(&a.tokens).await;
        assert_eq!(status, StatusCode::OK);
        let shown = if with_the_new_one {
            &renewed
        } else {
            &a.tokens
        };
        a.sign_out(&shown["refresh_token"]).await;
        for tokens in [&a.tokens, &renewed] {
            assert_eq!(a.renew(tokens).await.0, StatusCode::UNAUTHORIZED);
        }
    }
}

/// The app was offline when it signed out, and its request arrives after the next sign-in.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_late_sign_out_leaves_a_newer_sign_in_alone() {
    let a = Account::new().await;
    let newer = a.sign_in(a.device).await;
    a.sign_out(&a.tokens["refresh_token"]).await;
    assert_eq!(a.renew(&a.tokens).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(a.renew(&newer).await.0, StatusCode::OK);
}

/// Whatever is presented, the answer says nothing about it.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn every_answer_is_the_same_and_a_foreign_token_ends_nothing() {
    let (a, b) = (Account::new().await, Account::new().await);
    let (user, tenant) = sqlx::query_as::<_, (Uuid, Uuid)>(
        "SELECT user_id, workspace_id FROM devices WHERE client_id = $1",
    )
    .bind(a.device)
    .fetch_one(&a.owner)
    .await
    .unwrap();
    let unknown =
        a.st.jwt
            .issue_refresh(user, tenant, Some(a.device), Uuid::new_v4(), Uuid::new_v4())
            .unwrap();
    let forged = yapstack_server::jwt::JwtKeys::new(b"another secret")
        .issue_refresh(user, tenant, Some(a.device), Uuid::new_v4(), Uuid::new_v4())
        .unwrap();
    for token in [
        json!("not a token"),
        json!(unknown),
        json!(forged),
        // An access token can't stand in for a refresh token.
        a.tokens["access_token"].clone(),
        b.tokens["refresh_token"].clone(),
    ] {
        a.sign_out(&token).await;
    }
    assert_eq!(b.renew(&b.tokens).await.0, StatusCode::UNAUTHORIZED);
    let (status, renewed) = a.renew(&a.tokens).await;
    assert_eq!(status, StatusCode::OK);

    // A token that was already exchanged still ends its own sign-in, as a reused one does.
    a.sign_out(&a.tokens["refresh_token"]).await;
    assert_eq!(a.renew(&renewed).await.0, StatusCode::UNAUTHORIZED);
}

/// A renewal that is running at the same moment can't leave a working sign-in behind.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn signing_out_against_a_renewal() {
    // An older app's sign-in has no device, so no device row to wait on either.
    for (device_less, renewal_first) in [(true, true), (true, false), (false, true), (false, false)]
    {
        let mut a = Account::new().await;
        if device_less {
            a.tokens = a.sign_in_without_device().await;
        }
        let jti =
            a.st.jwt
                .verify_refresh(a.tokens["refresh_token"].as_str().unwrap())
                .unwrap()
                .jti;
        let mut tx = a.owner.begin().await.unwrap();
        let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        sqlx::query("SELECT 1 FROM refresh_tokens WHERE id = $1 FOR UPDATE")
            .bind(jti)
            .execute(&mut *tx)
            .await
            .unwrap();
        let place = |n| wait_for_queue(&a.owner, pid, n);
        let renewal = async {
            place(i64::from(!renewal_first)).await;
            a.renew(&a.tokens).await
        };
        let sign_out = async {
            place(i64::from(renewal_first)).await;
            a.sign_out(&a.tokens["refresh_token"]).await;
        };
        let release = async {
            place(2).await;
            tx.commit().await.unwrap();
        };
        let ((status, renewed), (), ()) = tokio::join!(renewal, sign_out, release);
        let case = format!("device-less {device_less}, renewal first {renewal_first}");
        if renewal_first {
            assert_eq!(status, StatusCode::OK, "{case}");
            assert_eq!(
                a.renew(&renewed).await.0,
                StatusCode::UNAUTHORIZED,
                "{case}"
            );
        } else {
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{case}");
        }
    }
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

/// User, device, tokens, like the routes it can meet, so that they can't block each other.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn signing_out_takes_its_locks_in_the_usual_order() {
    let user = "SELECT 1 FROM users WHERE id = \
                (SELECT user_id FROM devices WHERE client_id = $1) FOR UPDATE";
    let device = "SELECT 1 FROM devices WHERE client_id = $1 FOR UPDATE NOWAIT";
    let tokens = "SELECT 1 FROM refresh_tokens WHERE client_id = $1 FOR UPDATE NOWAIT";
    for (held, free) in [(user, vec![device, tokens]), (device, vec![tokens])] {
        let a = Account::new().await;
        let mut tx = a.owner.begin().await.unwrap();
        let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        sqlx::query(held)
            .bind(a.device)
            .execute(&mut *tx)
            .await
            .unwrap();
        let check = async {
            wait_for_queue(&a.owner, pid, 1).await;
            for later in free {
                let free = sqlx::query(later).bind(a.device).execute(&mut *tx).await;
                free.expect("not locked yet");
            }
            tx.commit().await.unwrap();
        };
        tokio::join!(a.sign_out(&a.tokens["refresh_token"]), check);
    }
}

/// Whether a route that must not outlast the sign-in accepts this access token.
async fn sign_in_is_live(a: &Account, access: &str) -> bool {
    let auth = a.st.jwt.verify_access(access).unwrap();
    let auth = AuthTenant {
        user_id: auth.sub,
        tenant_id: auth.tenant,
        client_id: auth.client_id,
        sign_in: auth.sid,
        expires_at: auth.exp,
    };
    let mut tx = db::begin_tenant_tx(&a.st.pool, auth.tenant_id)
        .await
        .unwrap();
    match require_live_sign_in(&mut tx, &auth).await {
        Ok(()) => true,
        Err(AppError::Unauthorized) => false,
        Err(e) => panic!("{e:?}"),
    }
}

fn access(tokens: &Value) -> &str {
    tokens["access_token"].as_str().unwrap()
}

/// An access token names its sign-in, so ending the sign-in ends what such a route lets the
/// token do. Ordinary sync keeps working until the token expires, as before.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn an_access_token_names_its_sign_in() {
    let a = Account::new().await;
    // The same device signs in again at once: the two tokens still tell the sign-ins apart.
    let newer = a.sign_in(a.device).await;
    let sid = |t: &Value| a.st.jwt.verify_access(access(t)).unwrap().sid;
    assert_ne!(sid(&a.tokens), sid(&newer));
    let (_, renewed) = a.renew(&newer).await;
    assert_eq!(sid(&renewed), sid(&newer), "a renewal is the same sign-in");
    for t in [&a.tokens, &newer, &renewed] {
        assert!(sign_in_is_live(&a, access(t)).await);
    }

    a.sign_out(&a.tokens["refresh_token"]).await;
    assert!(!sign_in_is_live(&a, access(&a.tokens)).await);
    assert!(sign_in_is_live(&a, access(&renewed)).await);
    let (status, _) = send(
        &a.app,
        "/sync/pull?since=0",
        Some(access(&a.tokens)),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "reads last until the token expires");

    // A password change ends every sign-in of the account but the one that made it, also the
    // same device's others.
    let other = a.sign_in(Uuid::new_v4()).await;
    let same_device = a.sign_in(a.device).await;
    let body = json!({
        "current_auth_key": a.auth_key, "auth_key": B64.encode([8u8; 32]),
        "wrapped_vault_key_password": B64.encode([2u8; 105])
    });
    let request = Request::builder()
        .method("PUT")
        .uri("/auth/password")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", access(&renewed)))
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = a.app.clone().oneshot(request).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    for t in [&other, &same_device] {
        assert!(!sign_in_is_live(&a, access(t)).await);
        assert_eq!(a.renew(t).await.0, StatusCode::UNAUTHORIZED);
    }
    assert!(sign_in_is_live(&a, access(&renewed)).await);
    assert_eq!(a.renew(&renewed).await.0, StatusCode::OK);

    // A token from an older relay names no sign-in. It syncs until it expires, and is refused
    // where the sign-in counts, so the app renews it first.
    let claims = a.st.jwt.verify_access(access(&renewed)).unwrap();
    let old = jsonwebtoken::encode(
        &jsonwebtoken::Header::default(),
        &json!({
            "sub": claims.sub, "tenant": claims.tenant, "client_id": claims.client_id,
            "typ": "access", "iat": claims.iat, "exp": claims.exp
        }),
        &jsonwebtoken::EncodingKey::from_secret(b"test-secret"),
    )
    .unwrap();
    let (status, _) = send(&a.app, "/sync/pull?since=0", Some(&old), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!sign_in_is_live(&a, &old).await);
}

/// A password change sent with the access token of a sign-in that has ended changes nothing.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_sign_in_that_has_ended_cannot_change_the_password() {
    let a = Account::new().await;
    a.sign_out(&a.tokens["refresh_token"]).await;
    let newer = a.sign_in(a.device).await;
    let other = a.sign_in(Uuid::new_v4()).await;
    let body = json!({
        "current_auth_key": a.auth_key, "auth_key": B64.encode([8u8; 32]),
        "wrapped_vault_key_password": B64.encode([2u8; 105])
    });
    let request = Request::builder()
        .method("PUT")
        .uri("/auth/password")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", access(&a.tokens)))
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = a.app.clone().oneshot(request).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    for t in [&newer, &other] {
        assert_eq!(a.renew(t).await.0, StatusCode::OK);
    }
    // The password is the same as before.
    a.sign_in(a.device).await;
}
