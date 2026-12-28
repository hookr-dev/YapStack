// SPDX-License-Identifier: AGPL-3.0-only
//! A relay whose database was emptied still holds its signing key, so a device that was signed
//! in before keeps a token that verifies but names an account the relay no longer has. Every
//! authenticated route must refuse that sign-in with a 401, which the app answers by renewing
//! and, when renewal fails too, by asking the person to sign in again. Never a 500. Against a
//! LIVE Postgres, as the restricted role the default deployment serves with:
//!
//! ```text
//! DATABASE_URL=postgres://localhost/yapstack_test cargo test -p yapstack-server \
//!     --test unknown_account_flow -- --ignored
//! ```

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;
use yapstack_server::{build_router, db, AppState, Config};

const SEED: [u8; 32] = [0x45; 32];

async fn relay() -> AppState {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL for --ignored tests");
    let owner = db::connect(&url).await.unwrap();
    db::migrate(&owner).await.unwrap();
    let pool = db::connect(&format!("{url}?options=-c%20role%3Dyapstack_app"))
        .await
        .unwrap();
    let config =
        format!("database_url = \"{url}\"\njwt_secret = \"test-secret\"\nserver_pepper = \"p\"\n");
    AppState::new(pool, Config::from_toml_str(&config).unwrap())
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, String) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

fn public_key() -> String {
    let key = ed25519_dalek::SigningKey::from_bytes(&SEED);
    B64.encode(key.verifying_key().to_bytes())
}

/// Every route that takes an access token, with a body it accepts up to the account check.
fn routes() -> Vec<(&'static str, String, Option<Value>)> {
    let part = Uuid::new_v4();
    let sha = "ab".repeat(32);
    vec![
        ("GET", "/sync/pull?since=0".into(), None),
        (
            "POST",
            "/sync/push".into(),
            Some(json!({ "changes": [{
                "client_id": Uuid::new_v4(), "client_seq": 1, "ciphertext": B64.encode([1u8; 8]),
                "schema_version": 1, "engine_version": 1
            }] })),
        ),
        (
            "PUT",
            "/sync/capability".into(),
            Some(json!({ "required_sync_capability": 1 })),
        ),
        ("GET", "/sync/completeness".into(), None),
        ("GET", "/sync/stream".into(), None),
        (
            "POST",
            format!(
                "/audio/presign?sha256={sha}&size=10&part_id={part}&session_id={}",
                Uuid::new_v4()
            ),
            None,
        ),
        ("GET", format!("/audio/part/{part}"), None),
        (
            "POST",
            "/snapshot/presign".into(),
            Some(json!({ "sha256": sha, "size": 10, "generation": 1, "baseline_seq": 0 })),
        ),
        ("GET", "/snapshot".into(), None),
        ("GET", "/devices".into(), None),
        ("GET", "/devices/roster".into(), None),
        (
            "PUT",
            "/devices/roster".into(),
            Some(json!({
                "device_list": { "devices": [] }, "signature": B64.encode([4u8; 64]),
                "counter": 1, "vault_key_epoch": 0
            })),
        ),
        (
            "POST",
            "/devices/decline".into(),
            Some(json!({ "client_id": Uuid::new_v4(), "request_id": Uuid::new_v4() })),
        ),
        (
            "PUT",
            "/auth/password".into(),
            Some(json!({
                "auth_key": B64.encode([7u8; 32]),
                "wrapped_vault_key_password": B64.encode([1u8; 105])
            })),
        ),
        ("POST", "/pair/session".into(), None),
    ]
}

/// The relay forgot the account: its key still signs the old device's token, and every route
/// refuses that sign-in the way it refuses any dead one.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_token_for_an_account_the_relay_no_longer_has_is_refused_as_a_sign_in() {
    let st = relay().await;
    let app = build_router(st.clone());
    let (user, tenant, device, sign_in) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let access = st
        .jwt
        .issue_access(user, tenant, Some(device), sign_in)
        .unwrap();

    let mut wrong = Vec::new();
    for (method, path, body) in routes() {
        let (status, text) = send(&app, method, &path, &access, body).await;
        if status != StatusCode::UNAUTHORIZED {
            wrong.push(format!("{method} {path}: {status} {text}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "not refused as a sign-in:\n{}",
        wrong.join("\n")
    );

    // And renewing doesn't bring it back.
    let refresh = st
        .jwt
        .issue_refresh(user, tenant, Some(device), sign_in, Uuid::new_v4())
        .unwrap();
    let req = Request::builder()
        .method("POST")
        .uri("/auth/refresh")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "refresh_token": refresh }).to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

/// The account is still here but the device isn't one of its own: refused as before, a 403
/// that sends the app to its device list, not a sign-in refusal.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn an_unknown_device_of_a_live_account_is_still_forbidden() {
    let st = relay().await;
    let app = build_router(st.clone());
    let (email, device) = (format!("{}@example.com", Uuid::new_v4()), Uuid::new_v4());
    let wrap = B64.encode([1u8; 73]);
    let signup = json!({
        "email": email, "auth_key": B64.encode([7u8; 32]), "salt_enc": B64.encode([2u8; 16]),
        "recovery_auth_key": B64.encode([3u8; 20]),
        "wrapped_vault_key_password": wrap, "wrapped_vault_key_recovery": wrap,
        "device_list": {
            "device_list": { "devices": [device] }, "signature": B64.encode([4u8; 64]),
            "counter": 0, "vault_key_epoch": 0, "client_id": device,
            "ed25519_pub": public_key(), "label": "first"
        }
    });
    let req = Request::builder()
        .method("POST")
        .uri("/auth/signup")
        .header("content-type", "application/json")
        .body(Body::from(signup.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let tokens: Value = serde_json::from_slice(&bytes).unwrap();
    let claims = st
        .jwt
        .verify_access(tokens["access_token"].as_str().unwrap())
        .unwrap();

    let stranger = st
        .jwt
        .issue_access(
            claims.sub,
            claims.tenant,
            Some(Uuid::new_v4()),
            claims.sid.unwrap(),
        )
        .unwrap();
    for path in ["/sync/pull?since=0", "/sync/completeness", "/snapshot"] {
        let (status, text) = send(&app, "GET", path, &stranger, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {text}");
    }
    let (status, _) = send(&app, "GET", "/devices", &stranger, None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a waiting device still sees the list"
    );
}
