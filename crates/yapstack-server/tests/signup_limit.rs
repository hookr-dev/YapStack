// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-up limit counts an IPv6 client as its /64: changing address within it doesn't give
//! a fresh budget. Needs no database: the limit comes before any database work, and the invite
//! check refuses every request that passes it.

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;
use yapstack_server::{build_router, AppState, Config};

async fn signup_from(app: &axum::Router, ip: &str) -> StatusCode {
    let body = json!({
        "email": "someone@example.com", "auth_key": "", "recovery_auth_key": "",
        "salt_enc": "", "wrapped_vault_key_password": "", "wrapped_vault_key_recovery": "",
        "device_list": {
            "device_list": {}, "signature": "", "counter": 0, "vault_key_epoch": 0,
            "client_id": Uuid::nil(), "ed25519_pub": ""
        }
    });
    let mut request = Request::builder()
        .method("POST")
        .uri("/auth/signup")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let peer: SocketAddr = SocketAddr::new(ip.parse().unwrap(), 40000);
    request.extensions_mut().insert(ConnectInfo(peer));
    app.clone().oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn changing_address_within_a_64_does_not_get_around_the_sign_up_limit() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    let config = Config::from_toml_str(
        "database_url = \"postgres://nobody@127.0.0.1:1/none\"\n\
         jwt_secret = \"a-test-secret-of-a-realistic-length\"\n\
         server_pepper = \"a-test-pepper-of-a-realistic-length\"\n\
         [ratelimit]\nsignup_per_minute = 2\n",
    )
    .unwrap();
    let mut st = AppState::new(pool, config);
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
