// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-up, sign-in, recovery and pairing sign-in limits, and the limit on starting a
//! sign-in, count an IPv6 client as its /64: changing address within it doesn't give a fresh
//! budget. Needs no database: each limit comes before any database work.

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;
use yapstack_common::auth::PAIR_SESSION_HEADER;
use yapstack_server::{build_router, AppState, Config};

async fn post_from(
    app: &axum::Router,
    path: &str,
    body: &serde_json::Value,
    ip: &str,
) -> StatusCode {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let peer: SocketAddr = SocketAddr::new(ip.parse().unwrap(), 40000);
    request.extensions_mut().insert(ConnectInfo(peer));
    app.clone().oneshot(request).await.unwrap().status()
}

/// A POST from `ip` with the pairing session header and, if given, an access token.
async fn pair_post_from(
    app: &axum::Router,
    path: &str,
    body: &serde_json::Value,
    ip: &str,
    token: Option<&str>,
) -> StatusCode {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .header(PAIR_SESSION_HEADER, "00".repeat(16));
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let mut request = request.body(Body::from(body.to_string())).unwrap();
    let peer: SocketAddr = SocketAddr::new(ip.parse().unwrap(), 40000);
    request.extensions_mut().insert(ConnectInfo(peer));
    app.clone().oneshot(request).await.unwrap().status()
}

async fn signup_from(app: &axum::Router, ip: &str) -> StatusCode {
    let body = json!({
        "email": "someone@example.com", "auth_key": "", "recovery_auth_key": "",
        "salt_enc": "", "wrapped_vault_key_password": "", "wrapped_vault_key_recovery": "",
        "device_list": {
            "device_list": {}, "signature": "", "counter": 0, "vault_key_epoch": 0,
            "client_id": Uuid::nil(), "ed25519_pub": ""
        }
    });
    post_from(app, "/auth/signup", &body, ip).await
}

/// A relay whose limits are all 2 a minute, with a database that is never reached: a request
/// the limit lets through fails there instead.
fn relay() -> AppState {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_secs(1))
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    let config = Config::from_toml_str(
        "database_url = \"postgres://nobody@127.0.0.1:1/none\"\n\
         jwt_secret = \"a-test-secret-of-a-realistic-length\"\n\
         server_pepper = \"a-test-pepper-of-a-realistic-length\"\n\
         [ratelimit]\nsignup_per_minute = 2\nlogin_per_minute = 2\npush_per_minute = 2\n",
    )
    .unwrap();
    AppState::new(pool, config)
}

#[tokio::test]
async fn changing_address_within_a_64_does_not_get_around_the_sign_up_limit() {
    let mut st = relay();
    st.signup_invite = Some("an invite".into());
    let app = build_router(st);

    let refused = StatusCode::TOO_MANY_REQUESTS;
    assert_ne!(signup_from(&app, "2001:db8:1:2::1").await, refused);
    assert_ne!(signup_from(&app, "2001:db8:1:2::2").await, refused);
    assert_eq!(signup_from(&app, "2001:db8:1:2::3").await, refused);
    assert_eq!(signup_from(&app, "2001:db8:1:2:abcd::9").await, refused);
    // Another /64 and an IPv4 client have their own budgets.
    assert_ne!(signup_from(&app, "2001:db8:1:3::1").await, refused);
    assert_ne!(signup_from(&app, "198.51.100.7").await, refused);
}

/// Each guess at a password needs a sign-in, so rotating addresses must not give more of them.
#[tokio::test]
async fn changing_address_within_a_64_does_not_get_more_password_guesses() {
    let app = build_router(relay());
    let body = json!({ "email": "someone@example.com", "auth_key": "" });
    let refused = StatusCode::TOO_MANY_REQUESTS;
    let finish = |ip: &'static str| post_from(&app, "/auth/login/finish", &body, ip);
    assert_ne!(finish("2001:db8:1:2::1").await, refused);
    assert_ne!(finish("2001:db8:1:2::2").await, refused);
    assert_eq!(finish("2001:db8:1:2::3").await, refused);
    assert_ne!(finish("2001:db8:1:3::1").await, refused);
}

#[tokio::test]
async fn changing_address_within_a_64_does_not_get_more_recovery_attempts() {
    let app = build_router(relay());
    let body = json!({ "email": "someone@example.com", "recovery_auth_key": "" });
    let refused = StatusCode::TOO_MANY_REQUESTS;
    let recover = |ip: &'static str| post_from(&app, "/auth/recover", &body, ip);
    assert_ne!(recover("2001:db8:1:2::1").await, refused);
    assert_ne!(recover("2001:db8:1:2::2").await, refused);
    assert_eq!(recover("2001:db8:1:2::3").await, refused);
    assert_ne!(recover("2001:db8:1:3::1").await, refused);
}

/// The paired device's one sign-in shares the sign-in limit, by network.
#[tokio::test]
async fn changing_address_within_a_64_does_not_get_more_paired_sign_ins() {
    let app = build_router(relay());
    let body = json!({
        "email": "someone@example.com", "session_id": "00".repeat(16),
        "client_id": Uuid::nil(), "proof": ""
    });
    let refused = StatusCode::TOO_MANY_REQUESTS;
    let finish = |ip: &'static str| pair_post_from(&app, "/auth/pair/finish", &body, ip, None);
    assert_ne!(finish("2001:db8:1:2::1").await, refused);
    assert_ne!(finish("2001:db8:1:2::2").await, refused);
    assert_eq!(finish("2001:db8:1:2::3").await, refused);
    assert_ne!(finish("2001:db8:1:3::1").await, refused);
}

/// Each password typed at pairing is checked under the sign-in limit, by account and network.
#[tokio::test]
async fn changing_address_within_a_64_does_not_get_more_pairing_password_checks() {
    let st = relay();
    let (user, tenant) = (Uuid::new_v4(), Uuid::new_v4());
    let token = st
        .jwt
        .issue_access(user, tenant, Some(Uuid::new_v4()), Uuid::new_v4())
        .unwrap();
    let app = build_router(st);
    let body = json!({ "auth_key": "" });
    let refused = StatusCode::TOO_MANY_REQUESTS;
    let check = |ip: &'static str| pair_post_from(&app, "/pair/password", &body, ip, Some(&token));
    assert_ne!(check("2001:db8:1:2::1").await, refused);
    assert_ne!(check("2001:db8:1:2::2").await, refused);
    assert_eq!(check("2001:db8:1:2::3").await, refused);
    assert_ne!(check("2001:db8:1:3::1").await, refused);
}

/// The paired sign-in and the password sign-in spend one budget per network, in either order:
/// neither gives a client more guesses at the other.
#[tokio::test]
async fn the_paired_sign_in_and_the_password_sign_in_share_one_budget() {
    let login = json!({ "email": "someone@example.com", "auth_key": "" });
    let paired = json!({
        "email": "someone@example.com", "session_id": "00".repeat(16),
        "client_id": Uuid::nil(), "proof": ""
    });
    let refused = StatusCode::TOO_MANY_REQUESTS;

    let app = build_router(relay());
    assert_ne!(
        post_from(&app, "/auth/login/finish", &login, "2001:db8:1:2::1").await,
        refused
    );
    assert_ne!(
        post_from(&app, "/auth/login/finish", &login, "2001:db8:1:2::2").await,
        refused
    );
    let finish = pair_post_from(&app, "/auth/pair/finish", &paired, "2001:db8:1:2::3", None);
    assert_eq!(finish.await, refused);

    let app = build_router(relay());
    for ip in ["2001:db8:1:2::1", "2001:db8:1:2::2"] {
        let finish = pair_post_from(&app, "/auth/pair/finish", &paired, ip, None);
        assert_ne!(finish.await, refused);
    }
    assert_eq!(
        post_from(&app, "/auth/login/finish", &login, "2001:db8:1:2::3").await,
        refused
    );
}

/// The pairing password check counts a request before it reads the key, so before any hashing:
/// a key that isn't even base64 is refused for the limit once the budget is spent.
#[tokio::test]
async fn the_pairing_password_limit_comes_before_the_key_is_read() {
    let st = relay();
    let token = st
        .jwt
        .issue_access(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Some(Uuid::new_v4()),
            Uuid::new_v4(),
        )
        .unwrap();
    let app = build_router(st);
    let body = json!({ "auth_key": "not base64 at all!" });
    let check = || pair_post_from(&app, "/pair/password", &body, "198.51.100.7", Some(&token));
    assert_eq!(check().await, StatusCode::BAD_REQUEST);
    assert_eq!(check().await, StatusCode::BAD_REQUEST);
    assert_eq!(check().await, StatusCode::TOO_MANY_REQUESTS);
}

/// Starting a sign-in writes a row, so it is limited too, and an IPv6 client counts as its /64.
#[tokio::test]
async fn changing_address_within_a_64_does_not_start_more_sign_ins() {
    let app = build_router(relay());
    let body = json!({ "email": "someone@example.com" });
    let refused = StatusCode::TOO_MANY_REQUESTS;
    let begin = |ip: &'static str| post_from(&app, "/auth/login/begin", &body, ip);
    assert_ne!(begin("2001:db8:1:2::1").await, refused);
    assert_ne!(begin("2001:db8:1:2::2").await, refused);
    assert_eq!(begin("2001:db8:1:2::3").await, refused);
    assert_eq!(begin("2001:db8:1:2:abcd::9").await, refused);
    assert_ne!(begin("2001:db8:1:3::1").await, refused);
    assert_ne!(begin("198.51.100.7").await, refused);
}

/// Starting a sign-in and recovery have their own limiter. While its list of clients is full,
/// new callers of those routes wait, but a signed-in device of a new account still pushes.
#[tokio::test]
async fn a_full_list_of_sign_in_starts_does_not_hold_up_signed_in_devices() {
    let st = relay();
    for n in 0..yapstack_server::ratelimit::MAX_KEYS {
        let ip = format!("10.{}.{}.{}", n >> 16, (n >> 8) & 255, n & 255);
        let _ = st.anonymous_ratelimit.check(Uuid::nil(), &ip);
    }
    let token = st
        .jwt
        .issue_access(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Some(Uuid::new_v4()),
            Uuid::new_v4(),
        )
        .unwrap();
    let app = build_router(st);
    let refused = StatusCode::TOO_MANY_REQUESTS;
    let begin = json!({ "email": "someone@example.com" });
    assert_eq!(
        post_from(&app, "/auth/login/begin", &begin, "198.51.100.7").await,
        refused
    );
    let recover = json!({ "email": "someone@example.com", "recovery_auth_key": "" });
    assert_eq!(
        post_from(&app, "/auth/recover", &recover, "198.51.100.9").await,
        refused
    );

    let mut request = Request::builder()
        .method("POST")
        .uri("/sync/push")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(json!({ "changes": [] }).to_string()))
        .unwrap();
    let peer: SocketAddr = SocketAddr::new("198.51.100.8".parse().unwrap(), 40000);
    request.extensions_mut().insert(ConnectInfo(peer));
    let pushed = app.clone().oneshot(request).await.unwrap().status();
    assert_ne!(pushed, refused);
}
