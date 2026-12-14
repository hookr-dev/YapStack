// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-up, sign-in, recovery and pairing sign-in limits count an IPv6 client as its /64:
//! changing address within it doesn't give a fresh budget. Needs no database: each limit comes
//! before any database work.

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
