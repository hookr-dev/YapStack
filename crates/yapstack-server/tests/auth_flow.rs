// SPDX-License-Identifier: AGPL-3.0-only
//! End-to-end auth flow against a LIVE Postgres. These tests are `#[ignore]` because
//! no Postgres is present in the build/CI-check environment (T007 was authored without
//! a live DB; sqlx uses runtime queries, no compile-time `DATABASE_URL` needed).
//!
//! To run locally:
//! ```text
//! createdb yapstack_test
//! DATABASE_URL=postgres://localhost/yapstack_test cargo test -p yapstack-server -- --ignored
//! ```
//! The application should normally connect as the non-owner `yapstack_app` role; these
//! tests connect as the migration owner (which FORCE ROW LEVEL SECURITY still covers).
//!
//! T009 review targets exercised here: signup second-hash storage, login verifier
//! path, refresh ROTATION, and refresh REUSE DETECTION revoking the whole family.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use yapstack_server::{build_router, AppState, Config};

fn client_auth_key(password: &str, salt_enc: &[u8]) -> String {
    let stretch = yapstack_crypto::kdf::client_stretch(password.as_bytes(), salt_enc).unwrap();
    let (auth, _master) = yapstack_crypto::kdf::split_keys(&stretch);
    B64.encode(auth)
}

/// A stand-in for the client-side recovery auth key derived from the 160-bit recovery
/// code (§6). The server only ever second-hashes it; the exact derivation is the
/// client's (T010e). Here we just use the recovery bytes as the second-hash input.
fn client_recovery_auth_key(recovery_bytes: &[u8; 20]) -> String {
    B64.encode(recovery_bytes)
}

async fn body_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

async fn setup() -> AppState {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL for --ignored tests");
    let pool = yapstack_server::db::connect(&url).await.unwrap();
    yapstack_server::db::migrate(&pool).await.unwrap();
    // The auth suites exercise many logins per account inside one minute; the per-IP
    // login throttle is not what they test (client_ip_spoof.rs covers the limiter), so
    // raise it here.
    let cfg = Config::from_toml_str(&format!(
        "database_url = \"{url}\"\njwt_secret = \"test-secret\"\nserver_pepper = \"test-pepper\"\n\n[ratelimit]\nlogin_per_minute = 200\n"
    ))
    .unwrap();
    AppState::new(pool, cfg)
}

const RECOVERY_BYTES: [u8; 20] = [0x5au8; 20];

/// Deterministic per-device Ed25519 seed for tests (derived from the client_id), so a
/// test can present a device identity AND prove possession (A10) without carrying keys.
fn dev_seed(client_id: uuid::Uuid) -> [u8; 32] {
    yapstack_crypto::hkdf::expand(client_id.as_bytes(), b"test-device-seed", 32)
        .try_into()
        .unwrap()
}

fn dev_pub(client_id: uuid::Uuid) -> [u8; 32] {
    ed25519_dalek::SigningKey::from_bytes(&dev_seed(client_id))
        .verifying_key()
        .to_bytes()
}

fn dev_pub_b64(client_id: uuid::Uuid) -> String {
    B64.encode(dev_pub(client_id))
}

/// Fetch a login nonce and sign the A10 proof with `seed` for (`client_id`, its
/// PRESENTED public key `pub_bytes`). Returns `(nonce_b64, proof_b64)`.
async fn pop_with(
    app: &axum::Router,
    email: &str,
    client_id: uuid::Uuid,
    pub_bytes: &[u8; 32],
    seed: &[u8; 32],
) -> (String, String) {
    let resp = post(app, "/auth/login/begin", json!({ "email": email })).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let nonce_b64 = body_json(resp).await["nonce"]
        .as_str()
        .expect("A10 relay issues a nonce")
        .to_string();
    let nonce = B64.decode(&nonce_b64).unwrap();
    let msg = yapstack_crypto::sign::login_pop_message(
        &nonce,
        client_id.as_bytes(),
        pub_bytes,
        &email.to_lowercase(),
    );
    let sig = yapstack_crypto::sign::sign_login_pop(seed, &msg);
    (nonce_b64, B64.encode(sig))
}

/// The honest device's proof: its own deterministic key.
async fn pop(app: &axum::Router, email: &str, client_id: uuid::Uuid) -> (String, String) {
    pop_with(
        app,
        email,
        client_id,
        &dev_pub(client_id),
        &dev_seed(client_id),
    )
    .await
}

fn signup_body(email: &str, salt_enc: &[u8], auth_key_b64: &str) -> Value {
    signup_body_with_client(email, salt_enc, auth_key_b64, uuid::Uuid::new_v4())
}

fn signup_body_with_client(
    email: &str,
    salt_enc: &[u8],
    auth_key_b64: &str,
    client_id: uuid::Uuid,
) -> Value {
    // Placeholder committing-envelope blobs (the server stores them opaquely).
    let wrapped = B64.encode([0x01u8; 73]);
    let vault_key = [0x33u8; 32];
    let roster = json!({ "version": 1, "counter": 0, "vault_key_epoch": 0 });
    let sig = yapstack_crypto::sign::sign_roster(&vault_key, roster.to_string().as_bytes());
    json!({
        "email": email,
        "auth_key": auth_key_b64,
        "recovery_auth_key": client_recovery_auth_key(&RECOVERY_BYTES),
        "salt_enc": B64.encode(salt_enc),
        "wrapped_vault_key_password": wrapped,
        "wrapped_vault_key_recovery": wrapped,
        "device_list": {
            "device_list": roster,
            "signature": B64.encode(sig),
            "counter": 0,
            "vault_key_epoch": 0,
            "client_id": client_id,
            "ed25519_pub": dev_pub_b64(client_id),
            "label": "test-device"
        }
    })
}

fn signed_roster(vault_key: &[u8; 32], counter: i64, epoch: i64) -> (Value, String) {
    let roster = json!({ "version": 1, "counter": counter, "vault_key_epoch": epoch });
    let sig = yapstack_crypto::sign::sign_roster(vault_key, roster.to_string().as_bytes());
    (roster, B64.encode(sig))
}

async fn put_auth(
    app: &axum::Router,
    path: &str,
    access: &str,
    body: Value,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(path)
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {access}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn get_auth(app: &axum::Router, path: &str, access: &str) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(path)
                .header("authorization", format!("Bearer {access}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn post(app: &axum::Router, path: &str, body: Value) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn signup_login_refresh_and_reuse_detection() {
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x22u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);

    // signup
    let resp = post(
        &app,
        "/auth/signup",
        signup_body(&email, &salt_enc, &auth_key),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // login begin -> returns salt_enc
    let resp = post(&app, "/auth/login/begin", json!({ "email": email })).await;
    assert_eq!(resp.status(), StatusCode::OK);

    // login finish -> tokens
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({ "email": email, "auth_key": auth_key }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let tokens = body_json(resp).await;
    let refresh1 = tokens["refresh_token"].as_str().unwrap().to_string();

    // refresh rotates
    let resp = post(&app, "/auth/refresh", json!({ "refresh_token": refresh1 })).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let refresh2 = body_json(resp).await["refresh_token"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = post(&app, "/auth/refresh", json!({ "refresh_token": refresh2 })).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let refresh3 = body_json(resp).await["refresh_token"]
        .as_str()
        .unwrap()
        .to_string();

    // A token from two renewals ago -> reuse detection revokes the family
    let resp = post(&app, "/auth/refresh", json!({ "refresh_token": refresh1 })).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    // and now even the (previously valid) newest token is dead
    let resp = post(&app, "/auth/refresh", json!({ "refresh_token": refresh3 })).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn login_with_wrong_password_is_unauthorized() {
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x22u8; 16];
    let good = client_auth_key("correct horse battery staple", &salt_enc);
    let bad = client_auth_key("wrong password", &salt_enc);

    let resp = post(&app, "/auth/signup", signup_body(&email, &salt_enc, &good)).await;
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = post(
        &app,
        "/auth/login/finish",
        json!({ "email": email, "auth_key": bad }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

// --------------------------------------------------------------- T010d: recover

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn recover_round_trip_serves_recovery_wrap() {
    // The recovery-wrapped vault key is stored at signup but NEVER served on the login
    // path; only /auth/recover, after a valid recovery-code second-hash check, serves it.
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x22u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);

    let resp = post(
        &app,
        "/auth/signup",
        signup_body(&email, &salt_enc, &auth_key),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // login/finish never carries the recovery wrap.
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({ "email": email, "auth_key": auth_key }),
    )
    .await;
    let login = body_json(resp).await;
    assert!(login.get("wrapped_vault_key_recovery").is_none());

    // Correct recovery code -> serves the recovery wrap.
    let good_rec = client_recovery_auth_key(&RECOVERY_BYTES);
    let resp = post(
        &app,
        "/auth/recover",
        json!({ "email": email, "recovery_auth_key": good_rec }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let recovered = body_json(resp).await;
    assert!(
        recovered["wrapped_vault_key_recovery"].as_str().is_some(),
        "recover must serve the recovery-wrapped vault key"
    );

    // Wrong recovery code -> uniform unauthorized (no oracle).
    let bad_rec = client_recovery_auth_key(&[0x00u8; 20]);
    let resp = post(
        &app,
        "/auth/recover",
        json!({ "email": email, "recovery_auth_key": bad_rec }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Unknown email -> same uniform unauthorized.
    let resp = post(
        &app,
        "/auth/recover",
        json!({ "email": "nobody@example.com", "recovery_auth_key": good_rec }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

// ------------------------------------------------- T010d: pending enroll + roster

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn unknown_device_enrolls_pending_then_roster_promotes() {
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x22u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let first_client = uuid::Uuid::new_v4();

    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, first_client),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    // The signup device is ACTIVE and its access token carries first_client — this is
    // the token that may write the roster (only active callers may, §7.5 / T012b).
    let first_access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();

    // A NEW device logs in presenting its own client_id + Ed25519 pubkey -> enrolled
    // PENDING (not auto-promoted). It also receives the roster signature (§7.5 step 2).
    let new_client = uuid::Uuid::new_v4();
    let new_pub = dev_pub_b64(new_client);
    let (nonce, proof) = pop(&app, &email, new_client).await;
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({
            "email": email,
            "auth_key": auth_key,
            "client_id": new_client,
            "ed25519_pub": new_pub,
            "label": "new-laptop",
            "nonce": nonce,
            "proof": proof
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let login = body_json(resp).await;
    let access = login["access_token"].as_str().unwrap().to_string();
    assert!(
        login["signature"].as_str().is_some(),
        "login must return the roster signature for §7.5 verification"
    );

    // GET /devices shows the new device as PENDING, the first as ACTIVE.
    let resp = get_auth(&app, "/devices", &access).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let devices = body_json(resp).await;
    let list = devices["devices"].as_array().unwrap();
    let new_dev = list
        .iter()
        .find(|d| d["client_id"] == json!(new_client.to_string()))
        .expect("new device present");
    assert_eq!(new_dev["status"], json!("pending"));
    let first_dev = list
        .iter()
        .find(|d| d["client_id"] == json!(first_client.to_string()))
        .expect("first device present");
    assert_eq!(first_dev["status"], json!("active"));

    // The approving device (the ACTIVE first device) uploads a re-signed roster
    // (counter 0 -> 1) naming the new device active -> promotion pending->active. The
    // write uses first_access: only an active caller may write the roster (T012b).
    let vault_key = [0x33u8; 32];
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &first_access,
        json!({
            "device_list": roster,
            "signature": sig,
            "counter": 1,
            "vault_key_epoch": 0,
            "active_devices": [first_client, new_client]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = get_auth(&app, "/devices", &access).await;
    let devices = body_json(resp).await;
    let new_dev = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["client_id"] == json!(new_client.to_string()))
        .unwrap()
        .clone();
    assert_eq!(
        new_dev["status"],
        json!("active"),
        "roster promoted the device"
    );
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn roster_counter_anti_rollback_rejects_stale_or_equal() {
    // §7.4 / C2: the relay accepts a roster ONLY if its counter STRICTLY exceeds the
    // stored one — a replayed old/equal counter (re-admitting an evicted device) is
    // rejected, WITHOUT the relay reading roster content.
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x22u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);

    let resp = post(
        &app,
        "/auth/signup",
        signup_body(&email, &salt_enc, &auth_key),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();

    let vault_key = [0x33u8; 32];

    // Advance to counter 1 (stored is 0 from signup).
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({ "device_list": roster, "signature": sig, "counter": 1, "vault_key_epoch": 0, "active_devices": [] }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // Equal counter -> rejected.
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({ "device_list": roster, "signature": sig, "counter": 1, "vault_key_epoch": 0, "active_devices": [] }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    // Stale (lower) counter -> rejected.
    let (roster, sig) = signed_roster(&vault_key, 0, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({ "device_list": roster, "signature": sig, "counter": 0, "vault_key_epoch": 0, "active_devices": [] }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    // Lower vault_key_epoch -> rejected even with a higher counter.
    let (roster, sig) = signed_roster(&vault_key, 5, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({ "device_list": roster, "signature": sig, "counter": 5, "vault_key_epoch": -1, "active_devices": [] }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(resp).await["code"], "key_epoch_stale");

    // A higher one too: a list never changes the vault key (CRYPTO_SPEC §16.6). An older
    // counter doesn't hide that.
    for counter in [5, 1] {
        let (roster, sig) = signed_roster(&vault_key, counter, 1);
        let resp = put_auth(
            &app,
            "/devices/roster",
            &access,
            json!({ "device_list": roster, "signature": sig, "counter": counter, "vault_key_epoch": 1, "active_devices": [] }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert_eq!(body_json(resp).await["code"], "key_epoch_stale");
    }
    let stored = body_json(get_auth(&app, "/devices/roster", &access).await).await;
    assert_eq!(
        (&stored["counter"], &stored["vault_key_epoch"]),
        (&json!(1), &json!(0))
    );

    // A malformed (short) signature is rejected as a bad request (presence check).
    let (roster, _sig) = signed_roster(&vault_key, 2, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({ "device_list": roster, "signature": B64.encode([0u8; 10]), "counter": 2, "vault_key_epoch": 0, "active_devices": [] }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn concurrent_roster_uploads_are_compare_and_set_safe() {
    // Two concurrent uploads with the same next counter: exactly one wins (FOR UPDATE
    // serializes; the loser re-reads the advanced counter and is rejected).
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x22u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);

    let resp = post(
        &app,
        "/auth/signup",
        signup_body(&email, &salt_enc, &auth_key),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();

    let vault_key = [0x33u8; 32];
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let body = json!({ "device_list": roster, "signature": sig, "counter": 1, "vault_key_epoch": 0, "active_devices": [] });

    let (r_a, r_b) = tokio::join!(
        put_auth(&app, "/devices/roster", &access, body.clone()),
        put_auth(&app, "/devices/roster", &access, body.clone()),
    );
    let (sa, sb) = (r_a.status(), r_b.status());
    let oks = [sa, sb].iter().filter(|s| **s == StatusCode::OK).count();
    let conflicts = [sa, sb]
        .iter()
        .filter(|s| **s == StatusCode::CONFLICT)
        .count();
    assert_eq!(oks, 1, "exactly one concurrent roster upload may win");
    assert_eq!(conflicts, 1, "the second must be rejected by anti-rollback");
}

// --------------------------------------------- T012b: active-caller roster gate

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn pending_caller_put_roster_forbidden_active_accepted() {
    // T012b hardening: PUT /devices/roster is gated to an ALREADY-ACTIVE caller device.
    // The caller is identified by the client_id bound into its access token at login
    // (server-validated, never request-supplied). A PENDING device's write is FORBIDDEN
    // — it cannot overwrite the roster (DoS) nor self-promote via a crafted roster. The
    // ACTIVE signup device's write succeeds.
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x22u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let first_client = uuid::Uuid::new_v4();

    // signup: the first device is ACTIVE; its access token carries first_client.
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, first_client),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let active_access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();

    // A NEW device logs in -> enrolled PENDING; its access token carries new_client.
    let new_client = uuid::Uuid::new_v4();
    let new_pub = dev_pub_b64(new_client);
    let (nonce, proof) = pop(&app, &email, new_client).await;
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({
            "email": email,
            "auth_key": auth_key,
            "client_id": new_client,
            "ed25519_pub": new_pub,
            "label": "new-laptop",
            "nonce": nonce,
            "proof": proof
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let pending_access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();

    let vault_key = [0x33u8; 32];

    // PENDING caller -> FORBIDDEN. It even tries to name ITSELF active (self-promotion);
    // the relay refuses to let a non-active device author the roster at all.
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &pending_access,
        json!({
            "device_list": roster,
            "signature": sig,
            "counter": 1,
            "vault_key_epoch": 0,
            "active_devices": [first_client, new_client]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // ACTIVE caller (the signup device) with the SAME next counter -> accepted (proving
    // the pending rejection was authz, not anti-rollback: the stored counter is still 0).
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &active_access,
        json!({
            "device_list": roster,
            "signature": sig,
            "counter": 1,
            "vault_key_epoch": 0,
            "active_devices": [first_client, new_client]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
}

/// SYNC_SPEC §15.B: the write gate covers every device-authored write, not only the
/// roster. A PENDING device's token is refused on `POST /sync/push` and
/// `POST /audio/presign` (403), while the ACTIVE signup device pushes normally. Reads are
/// covered in `read_access_flow.rs`. The presign check runs BEFORE the
/// object-store lookup, so this holds on a relay with no storage configured (as here).
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn pending_caller_cannot_push_or_presign_active_can() {
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x24u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let first_client = uuid::Uuid::new_v4();

    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, first_client),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let active_access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();

    let (pending_client, pending_access) = enroll_pending(&app, &email, &auth_key).await;

    let push_body = |client: uuid::Uuid| {
        json!({ "changes": [{
            "client_id": client,
            "client_seq": 1,
            "ciphertext": B64.encode(b"opaque"),
            "schema_version": 1,
            "engine_version": 16003
        }]})
    };

    // PENDING: push refused, presign refused (before any storage lookup).
    let resp = post_auth(
        &app,
        "/sync/push",
        &pending_access,
        push_body(pending_client),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "pending device must not push"
    );
    let presign_path = format!(
        "/audio/presign?sha256={}&size=10&part_id={}&session_id={}",
        "00".repeat(32),
        uuid::Uuid::new_v4(),
        uuid::Uuid::new_v4()
    );
    let resp = post_auth(&app, &presign_path, &pending_access, json!({})).await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "pending device must not presign"
    );

    // ACTIVE: push accepted.
    let resp = post_auth(&app, "/sync/push", &active_access, push_body(first_client)).await;
    assert_eq!(resp.status(), StatusCode::OK, "active device pushes");
}

/// Bearer POST helper for the write-gate test.
async fn post_auth(
    app: &axum::Router,
    path: &str,
    access: &str,
    body: Value,
) -> axum::response::Response {
    use tower::ServiceExt;
    let req = axum::http::Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {access}"))
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    app.clone().oneshot(req).await.unwrap()
}

/// CRYPTO_SPEC §7.5 amendment A7 (SYNC_SPEC §15.A): a device that authenticates with the
/// recovery code and presents its identity is enrolled PENDING with a one-shot recovery
/// grant, its tokens carry its client_id, and it may upload the next roster ITSELF — the
/// lost-only-device path. The grant is strict (exactly counter+1, same epoch, names itself
/// active) and single-use; a plain pending device (password login) still cannot.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn recovery_enrols_device_and_lets_it_rebootstrap_roster_once() {
    let st = setup().await;
    let pool = st.pool.clone();
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x25u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let lost_client = uuid::Uuid::new_v4();
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, lost_client),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // The only device is lost. A NEW device recovers with the code and its identity.
    let new_client = uuid::Uuid::new_v4();
    let (nonce, proof) = pop(&app, &email, new_client).await;
    let resp = post(
        &app,
        "/auth/recover",
        json!({
            "email": email,
            "recovery_auth_key": client_recovery_auth_key(&RECOVERY_BYTES),
            "client_id": new_client,
            "ed25519_pub": dev_pub_b64(new_client),
            "label": "replacement",
            "platform": "macos",
            "nonce": nonce,
            "proof": proof
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();

    // Enrolled pending: visible in the index, not yet a writer (push refused).
    let resp = get_auth(&app, "/devices", &access).await;
    let devices = body_json(resp).await;
    let me = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["client_id"] == json!(new_client))
        .expect("recovering device enrolled");
    assert_eq!(me["status"], "pending");
    let vault_key = [0x33u8; 32];

    // Wrong shape for a grant: skipping ahead (counter 2 when stored is 0) → 409; a roster
    // that does not name the caller active → 403; a changed epoch → 409; promoting a
    // THIRD pending device alongside itself → 403. None consumes the grant.
    let (third, _third_access) = enroll_pending(&app, &email, &auth_key).await;
    let (roster, sig) = signed_roster(&vault_key, 1, 1);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({
            "device_list": roster, "signature": sig, "counter": 1, "vault_key_epoch": 1,
            "active_devices": [lost_client, new_client]
        }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::CONFLICT,
        "recovery cannot change the epoch"
    );
    assert_eq!(body_json(resp).await["code"], "key_epoch_stale");
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({
            "device_list": roster, "signature": sig, "counter": 1, "vault_key_epoch": 0,
            "active_devices": [lost_client, new_client, third]
        }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "recovery cannot promote a third party"
    );
    let (roster, sig) = signed_roster(&vault_key, 2, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({
            "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
            "active_devices": [lost_client, new_client]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({
            "device_list": roster, "signature": sig, "counter": 1, "vault_key_epoch": 0,
            "active_devices": [lost_client]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // The re-bootstrap itself: exactly counter+1, same epoch, names itself → accepted.
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({
            "device_list": roster, "signature": sig, "counter": 1, "vault_key_epoch": 0,
            "active_devices": [lost_client, new_client]
        }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "recovery re-bootstrap accepted"
    );
    // One-shot, proven at the column: the grant is consumed and the row is active. The
    // third party was NOT promoted.
    let (ws,): (uuid::Uuid,) = sqlx::query_as("SELECT workspace_id FROM yapstack_lookup_login($1)")
        .bind(&email)
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut tx = yapstack_server::db::begin_tenant_tx(&pool, ws)
        .await
        .unwrap();
    let rows: Vec<(uuid::Uuid, String, Option<chrono::DateTime<chrono::Utc>>)> = sqlx::query_as(
        "SELECT client_id, status, recovery_grant_at FROM devices WHERE workspace_id = $1",
    )
    .bind(ws)
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let row = |id: uuid::Uuid| rows.iter().find(|r| r.0 == id).unwrap();
    assert_eq!(row(new_client).1, "active");
    assert!(row(new_client).2.is_none(), "grant consumed");
    assert_eq!(row(third).1, "pending", "third party untouched");

    // Now ACTIVE: pushes are accepted and the ordinary write path applies (counter 2 ok).
    let resp = post_auth(
        &app,
        "/sync/push",
        &access,
        json!({ "changes": [{
        "client_id": new_client, "client_seq": 1, "ciphertext": B64.encode(b"x"),
        "schema_version": 1, "engine_version": 16003 }]}),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "recovered device is a writer"
    );
    let (roster, sig) = signed_roster(&vault_key, 2, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({
            "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
            "active_devices": [lost_client, new_client]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // A PASSWORD login of yet another new device gets no grant: still forbidden.
    let (_other, other_access) = enroll_pending(&app, &email, &auth_key).await;
    let (roster, sig) = signed_roster(&vault_key, 3, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &other_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 3, "vault_key_epoch": 0,
            "active_devices": [lost_client, new_client, _other]
        }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "no grant without the recovery code"
    );

    // An OLDER client recovering without an identity: tokens carry no device, nothing is
    // enrolled, and a roster write is refused (unchanged behaviour).
    let resp = post(
        &app,
        "/auth/recover",
        json!({ "email": email, "recovery_auth_key": client_recovery_auth_key(&RECOVERY_BYTES) }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let bare_access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let (roster, sig) = signed_roster(&vault_key, 3, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &bare_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 3, "vault_key_epoch": 0,
            "active_devices": [lost_client, new_client]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

/// A7 cross-account hardening: `client_id` is a GLOBAL primary key, so a recovery for
/// account T that presents a `client_id` already enrolled under account V must NOT arm a
/// grant on V's row (a stolen pending token for V plus a throwaway account T would
/// otherwise promote itself into V). The relay refuses and V's row is untouched — by the
/// tenant-scoped conflict arm itself, independent of RLS (an RLS violation also counts).
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn recovery_cannot_arm_a_grant_on_another_accounts_device() {
    let st = setup().await;
    let pool = st.pool.clone();
    let app = build_router(st);
    let salt_enc = [0x26u8; 16];
    // Victim V with a pending device.
    let v_email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let v_auth = client_auth_key("victim horse battery staple", &salt_enc);
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&v_email, &salt_enc, &v_auth, uuid::Uuid::new_v4()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (victim_pending, _) = enroll_pending(&app, &v_email, &v_auth).await;
    // Attacker T recovers its OWN account presenting V's pending client_id.
    let t_email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let t_auth = client_auth_key("attacker horse battery staple", &salt_enc);
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&t_email, &salt_enc, &t_auth, uuid::Uuid::new_v4()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    // The attacker does not hold the victim device's key: it presents its own key and
    // signs with it. Under the owner role the victim row is visible, so the proof is
    // checked against the STORED key → 401 (A10); under a non-owner role the row is
    // invisible and the tenant-scoped conflict arm refuses → 409. Either way: not armed.
    let attacker_seed = [0x5Cu8; 32];
    let attacker_pub = ed25519_dalek::SigningKey::from_bytes(&attacker_seed)
        .verifying_key()
        .to_bytes();
    let (nonce, proof) = pop_with(
        &app,
        &t_email,
        victim_pending,
        &attacker_pub,
        &attacker_seed,
    )
    .await;
    let resp = post(
        &app,
        "/auth/recover",
        json!({
            "email": t_email,
            "recovery_auth_key": client_recovery_auth_key(&RECOVERY_BYTES),
            "client_id": victim_pending,
            "ed25519_pub": B64.encode(attacker_pub),
            "label": "collide",
            "nonce": nonce,
            "proof": proof
        }),
    )
    .await;
    assert!(
        resp.status() == StatusCode::UNAUTHORIZED
            || resp.status() == StatusCode::CONFLICT
            || resp.status().is_server_error(),
        "colliding client_id must not be armed (got {})",
        resp.status()
    );
    // V's row: still pending, no grant.
    let (ws,): (uuid::Uuid,) = sqlx::query_as("SELECT workspace_id FROM yapstack_lookup_login($1)")
        .bind(&v_email)
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut tx = yapstack_server::db::begin_tenant_tx(&pool, ws)
        .await
        .unwrap();
    let (status, grant): (String, Option<chrono::DateTime<chrono::Utc>>) = sqlx::query_as(
        "SELECT status, recovery_grant_at FROM devices WHERE workspace_id = $1 AND client_id = $2",
    )
    .bind(ws)
    .bind(victim_pending)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(status, "pending");
    assert!(grant.is_none(), "victim row must not be armed");
}

/// An install that already has an account and creates a second one on the same relay sends
/// the same `client_id`, a global primary key. The relay refuses with the 409 a second
/// sign-in gets (SYNC_SPEC §6.1 step 3), not a 500, and creates nothing: the email stays
/// free and the first account keeps its device.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn second_signup_from_the_same_install_is_refused_not_a_server_error() {
    let st = setup().await;
    let app = build_router(st);
    let salt_enc = [0x27u8; 16];
    let client = uuid::Uuid::new_v4();
    let first_email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let first_auth = client_auth_key("first horse battery staple", &salt_enc);
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&first_email, &salt_enc, &first_auth, client),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    let second_email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let second_auth = client_auth_key("second horse battery staple", &salt_enc);
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&second_email, &salt_enc, &second_auth, client),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body = body_json(resp).await;
    assert_eq!(body["code"], "conflict");
    assert_eq!(
        body["message"],
        "client_id is already enrolled under a different account"
    );

    // Nothing of the refused account was kept: its email can sign up from a new install.
    let resp = post(
        &app,
        "/auth/signup",
        signup_body(&second_email, &salt_enc, &second_auth),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // The first account still signs in on that install.
    let (nonce, proof) = pop(&app, &first_email, client).await;
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({
            "email": first_email,
            "auth_key": first_auth,
            "client_id": client,
            "ed25519_pub": dev_pub_b64(client),
            "nonce": nonce,
            "proof": proof
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
}

/// Two sign-ups from one install at the same moment, for two emails (a double submit or a
/// retry): one account is created and the other gets the same 409, never a 500.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn concurrent_signups_from_the_same_install_create_one_account() {
    let st = setup().await;
    let app = build_router(st);
    let salt_enc = [0x28u8; 16];
    let client = uuid::Uuid::new_v4();
    let auth = client_auth_key("racing horse battery staple", &salt_enc);
    // Two rounds: the relay allows 5 sign-ups a minute from one network.
    for round in 0..2 {
        let a = format!("kat-{}@example.com", uuid::Uuid::new_v4());
        let b = format!("kat-{}@example.com", uuid::Uuid::new_v4());
        let (ra, rb) = tokio::join!(
            post(
                &app,
                "/auth/signup",
                signup_body_with_client(&a, &salt_enc, &auth, client)
            ),
            post(
                &app,
                "/auth/signup",
                signup_body_with_client(&b, &salt_enc, &auth, client)
            ),
        );
        let mut statuses = [ra.status(), rb.status()];
        statuses.sort();
        // Only the first round creates the account; later rounds are both refused.
        let first = if round == 0 {
            StatusCode::OK
        } else {
            StatusCode::CONFLICT
        };
        assert_eq!(statuses, [first, StatusCode::CONFLICT], "round {round}");
    }
}

/// CRYPTO_SPEC §4.3 / A9: `PUT /auth/password` replaces the verifier (fresh server salt)
/// and the password wrap while RETAINING `salt_enc`; it requires the current auth key
/// unless the caller recovered with the code in the last 15 minutes; a pending device
/// is refused.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn change_password_requires_reauth_or_fresh_recovery_and_keeps_salt() {
    let st = setup().await;
    let pool = st.pool.clone();
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x27u8; 16];
    let old_auth = client_auth_key("old horse battery staple", &salt_enc);
    let new_auth = client_auth_key("new horse battery staple", &salt_enc);
    let first_client = uuid::Uuid::new_v4();
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &old_auth, first_client),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let signup = body_json(resp).await;
    let active_access = signup["access_token"].as_str().unwrap().to_string();
    let first_refresh = signup["refresh_token"].as_str().unwrap().to_string();
    let new_wrap = B64.encode([0x02u8; 105]);
    let body = |current: Option<&str>| {
        json!({
            "current_auth_key": current,
            "auth_key": new_auth,
            "wrapped_vault_key_password": new_wrap
        })
    };

    // No current key, no recent recovery → 401. Wrong current key → 401.
    let resp = put_auth(&app, "/auth/password", &active_access, body(None)).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let wrong = client_auth_key("wrong", &salt_enc);
    let resp = put_auth(&app, "/auth/password", &active_access, body(Some(&wrong))).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Malformed material → 400 (never brick password login with a truncated wrap).
    let resp = put_auth(
        &app,
        "/auth/password",
        &active_access,
        json!({
            "current_auth_key": old_auth,
            "auth_key": new_auth,
            "wrapped_vault_key_password": B64.encode([0u8; 20])
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // A PENDING device (password login, unapproved) → 403 even with the right key.
    let (_p, pending_access) = enroll_pending(&app, &email, &old_auth).await;
    let resp = put_auth(
        &app,
        "/auth/password",
        &pending_access,
        body(Some(&old_auth)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // A second ACTIVE session holds a refresh family that the change will revoke.
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({ "email": email, "auth_key": old_auth }),
    )
    .await;
    let other_refresh = body_json(resp).await["refresh_token"]
        .as_str()
        .unwrap()
        .to_string();
    let (old_server_salt,): (Vec<u8>,) = sqlx::query_as(
        "SELECT u.server_salt FROM yapstack_lookup_login($1) l JOIN users u ON u.id = l.user_id",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .unwrap();

    // Correct current key → OK. Old login fails, new login works and serves the NEW wrap
    // under the SAME salt_enc.
    let resp = put_auth(
        &app,
        "/auth/password",
        &active_access,
        body(Some(&old_auth)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({ "email": email, "auth_key": old_auth }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "old password dead");
    let resp = post(&app, "/auth/login/begin", json!({ "email": email })).await;
    assert_eq!(
        body_json(resp).await["salt_enc"],
        json!(B64.encode(salt_enc)),
        "salt_enc retained (A9)"
    );
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({ "email": email, "auth_key": new_auth }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK, "new password works");
    assert_eq!(
        body_json(resp).await["wrapped_vault_key_password"],
        json!(new_wrap)
    );
    // server_salt rotated; the OTHER session's refresh family is revoked; the caller's
    // own family survives.
    let (new_server_salt,): (Vec<u8>,) = sqlx::query_as(
        "SELECT u.server_salt FROM yapstack_lookup_login($1) l JOIN users u ON u.id = l.user_id",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_ne!(old_server_salt, new_server_salt, "server_salt rotated");
    let resp = post(
        &app,
        "/auth/refresh",
        json!({ "refresh_token": other_refresh }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "other device's family revoked"
    );
    let resp = post(
        &app,
        "/auth/refresh",
        json!({ "refresh_token": first_refresh }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK, "caller's own family kept");

    // Recovery on a fresh device, then a change WITHOUT the current key.
    let rec_client = uuid::Uuid::new_v4();
    let (nonce, proof) = pop(&app, &email, rec_client).await;
    let resp = post(
        &app,
        "/auth/recover",
        json!({
            "email": email,
            "recovery_auth_key": client_recovery_auth_key(&RECOVERY_BYTES),
            "client_id": rec_client,
            "ed25519_pub": dev_pub_b64(rec_client),
            "label": "replacement",
            "nonce": nonce,
            "proof": proof
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let recovered = body_json(resp).await;
    let rec_access = recovered["access_token"].as_str().unwrap().to_string();
    let newer_auth = client_auth_key("newer horse battery staple", &salt_enc);
    let body2 = json!({ "auth_key": newer_auth, "wrapped_vault_key_password": new_wrap });
    // Still PENDING (before the A7 roster re-bootstrap) → 403 even with the fresh waiver.
    let resp = put_auth(&app, "/auth/password", &rec_access, body2.clone()).await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "pending recovering device"
    );
    // The recovering device re-bootstraps the roster (A7) and becomes active.
    let (roster, sig) = signed_roster(&[0x33u8; 32], 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &rec_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 1, "vault_key_epoch": 0,
            "active_devices": [first_client, rec_client]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    // Fresh waiver + a WRONG current key → 401 (a presented key is always checked).
    let resp = put_auth(
        &app,
        "/auth/password",
        &rec_access,
        json!({
            "current_auth_key": wrong,
            "auth_key": newer_auth,
            "wrapped_vault_key_password": new_wrap
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    // The waiver is PER DEVICE: the first device's active token cannot use it. (Its
    // access token is still valid — only refresh families were revoked.)
    let resp = put_auth(&app, "/auth/password", &active_access, body2.clone()).await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "waiver is per device"
    );
    // An EXPIRED waiver (backdated) → 401; a fresh one → OK once; then single-use → 401.
    let (ws,): (uuid::Uuid,) = sqlx::query_as("SELECT workspace_id FROM yapstack_lookup_login($1)")
        .bind(&email)
        .fetch_one(&pool)
        .await
        .unwrap();
    async fn backdate(pool: &sqlx::PgPool, ws: uuid::Uuid, client: uuid::Uuid, when: &str) {
        let mut tx = yapstack_server::db::begin_tenant_tx(pool, ws)
            .await
            .unwrap();
        sqlx::query(&format!(
            "UPDATE devices SET recovered_at = now() - interval '{when}' \
             WHERE workspace_id = $1 AND client_id = $2"
        ))
        .bind(ws)
        .bind(client)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    backdate(&pool, ws, rec_client, "16 minutes").await;
    let resp = put_auth(&app, "/auth/password", &rec_access, body2.clone()).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "expired waiver");
    backdate(&pool, ws, rec_client, "1 minute").await;
    // The app renews its sign-in first. The waiver belongs to the device, so it is still there.
    let resp = post(
        &app,
        "/auth/refresh",
        json!({ "refresh_token": recovered["refresh_token"] }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let rec_access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let resp = put_auth(&app, "/auth/password", &rec_access, body2.clone()).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "recent recovery waives the current key"
    );
    let resp = put_auth(&app, "/auth/password", &rec_access, body2).await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "waiver is single-use"
    );
}

/// SYNC_SPEC §15.D device removal: an ACTIVE caller re-signs the roster without a member and
/// names it in `revoked_devices`. The relay marks it revoked, revokes its refresh family,
/// refuses its writes, and re-enrols it PENDING if it signs in again. A caller cannot
/// remove itself, a recovery-bootstrap caller cannot remove anyone, and an id cannot be
/// both revoked and active.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn device_removal_revokes_access_and_requires_reapproval() {
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x28u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let first_client = uuid::Uuid::new_v4();
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, first_client),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let active_access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let vault_key = [0x33u8; 32];

    // Approve a second device the normal way.
    let (second, second_access) = enroll_pending(&app, &email, &auth_key).await;
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &active_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 1, "vault_key_epoch": 0,
            "active_devices": [first_client, second]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    // Its refresh family (from a fresh login as that device).
    let (second_login_access, _) = login_finish_as(&app, &email, &auth_key, second).await;
    let _ = second_login_access;

    // Invalid removals: self → 403; revoked-and-active → 400.
    let (roster, sig) = signed_roster(&vault_key, 2, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &active_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
            "active_devices": [second], "revoked_devices": [first_client]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "cannot remove self");
    let (roster, sig) = signed_roster(&vault_key, 2, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &active_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
            "active_devices": [first_client, second], "revoked_devices": [second]
        }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "revoked and active at once"
    );

    // The removal (re-authenticated with the current auth key).
    let (roster, sig) = signed_roster(&vault_key, 2, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &active_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
            "active_devices": [first_client], "revoked_devices": [second],
            "current_auth_key": auth_key
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // Index shows it revoked; its writes and reads are refused on the live token.
    let resp = get_auth(&app, "/devices", &active_access).await;
    let devices = body_json(resp).await;
    let row = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["client_id"] == json!(second))
        .unwrap();
    assert_eq!(row["status"], "revoked");
    let resp = post_auth(
        &app,
        "/sync/push",
        &second_access,
        json!({ "changes": [{
        "client_id": second, "client_seq": 1, "ciphertext": B64.encode(b"x"),
        "schema_version": 1, "engine_version": 16003 }]}),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "removed device cannot write"
    );
    let resp = get_auth(&app, "/sync/pull?since=0", &second_access).await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "removed device cannot read"
    );
    // Its refresh family is dead: a fresh login as that device re-enrols it PENDING.
    let (_, _) = login_finish_as(&app, &email, &auth_key, second).await;
    let resp = get_auth(&app, "/devices", &active_access).await;
    let devices = body_json(resp).await;
    let row = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["client_id"] == json!(second))
        .unwrap();
    assert_eq!(
        row["status"], "pending",
        "re-login re-enrols a removed device as pending"
    );

    // A recovery-bootstrap caller may not remove anyone.
    let rec_client = uuid::Uuid::new_v4();
    let (nonce, proof) = pop(&app, &email, rec_client).await;
    let resp = post(
        &app,
        "/auth/recover",
        json!({
            "email": email, "recovery_auth_key": client_recovery_auth_key(&RECOVERY_BYTES),
            "client_id": rec_client, "ed25519_pub": dev_pub_b64(rec_client), "label": "rec",
            "nonce": nonce, "proof": proof
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let rec_access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let (roster, sig) = signed_roster(&vault_key, 3, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &rec_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 3, "vault_key_epoch": 0,
            "active_devices": [rec_client], "revoked_devices": [first_client]
        }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "recovery bootstrap cannot remove"
    );
}

/// Device-removal edges the review asked for: a removed device's refresh family really
/// is dead; removal needs the caller's current auth key (401 without / wrong); a removed
/// device that recovers with the code is re-enrolled pending WITHOUT a grant (its
/// self-admit is refused); a pending caller naming `revoked_devices` is refused; and the
/// snapshot write route is gated like every other device-authored write.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn device_removal_reauth_and_revoked_row_edges() {
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x29u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let first_client = uuid::Uuid::new_v4();
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, first_client),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let active_access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let vault_key = [0x33u8; 32];

    // Approve a second device and capture ITS refresh token.
    let (second, _) = enroll_pending(&app, &email, &auth_key).await;
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &active_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 1, "vault_key_epoch": 0,
            "active_devices": [first_client, second]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (nonce, proof) = pop(&app, &email, second).await;
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({
            "email": email, "auth_key": auth_key, "client_id": second,
            "ed25519_pub": dev_pub_b64(second), "label": "device",
            "nonce": nonce, "proof": proof
        }),
    )
    .await;
    let second_tokens = body_json(resp).await;
    let second_refresh = second_tokens["refresh_token"].as_str().unwrap().to_string();
    let second_access = second_tokens["access_token"].as_str().unwrap().to_string();

    // A pending caller naming revoked_devices → 403 (before any re-auth question).
    let (_third, third_access) = enroll_pending(&app, &email, &auth_key).await;
    let (roster, sig) = signed_roster(&vault_key, 2, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &third_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
            "active_devices": [first_client], "revoked_devices": [second],
            "current_auth_key": auth_key
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Removal without the current key → 401; with a wrong key → 401; with it → OK.
    let (roster, sig) = signed_roster(&vault_key, 2, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &active_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
            "active_devices": [first_client], "revoked_devices": [second]
        }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "removal needs re-auth"
    );
    let (roster, sig) = signed_roster(&vault_key, 2, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &active_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
            "active_devices": [first_client], "revoked_devices": [second],
            "current_auth_key": client_auth_key("wrong", &salt_enc)
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "wrong key");
    let (roster, sig) = signed_roster(&vault_key, 2, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &active_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
            "active_devices": [first_client], "revoked_devices": [second],
            "current_auth_key": auth_key
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // The removed device's refresh family is dead, and its snapshot write is refused.
    let resp = post(
        &app,
        "/auth/refresh",
        json!({ "refresh_token": second_refresh }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "family revoked");
    let resp = post_auth(
        &app,
        "/snapshot/presign",
        &second_access,
        json!({ "sha256": "00".repeat(32), "size": 10, "generation": 1, "baseline_seq": 0 }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "snapshot write gated");

    // The removed device recovers with the code: re-enrolled PENDING, but NO grant — its
    // self-admission is refused; it needs approval like any new device.
    let (nonce, proof) = pop(&app, &email, second).await;
    let resp = post(
        &app,
        "/auth/recover",
        json!({
            "email": email,
            "recovery_auth_key": client_recovery_auth_key(&RECOVERY_BYTES),
            "client_id": second,
            "ed25519_pub": dev_pub_b64(second),
            "label": "device",
            "nonce": nonce,
            "proof": proof
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let rec_access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let resp = get_auth(&app, "/devices", &active_access).await;
    let devices = body_json(resp).await;
    let row = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["client_id"] == json!(second))
        .unwrap();
    assert_eq!(row["status"], "pending", "re-enrolled pending");
    let (roster, sig) = signed_roster(&vault_key, 3, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &rec_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 3, "vault_key_epoch": 0,
            "active_devices": [first_client, second]
        }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "a removed device gets no recovery grant"
    );
}

/// CRYPTO_SPEC A10: knowing the password is no longer enough to act as another device.
/// A login that names an existing `client_id` must prove possession of THAT device's key;
/// a request with no proof binds no device (read-only); a nonce is single-use and bound to
/// its email.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn password_holder_cannot_impersonate_another_device() {
    let st = setup().await;
    let pool = st.pool.clone();
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x2Au8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let first_client = uuid::Uuid::new_v4();
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, first_client),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    // An honest device enrols (pending) with its proof, establishing its stored key.
    let (honest, _) = enroll_pending(&app, &email, &auth_key).await;

    // Impersonation: the password holder presents `honest`'s client_id with a key it
    // controls and a valid signature by THAT key → the relay checks against the STORED key
    // → 401. Same with the signup device's id.
    let evil_seed = [0x5Du8; 32];
    let evil_pub = ed25519_dalek::SigningKey::from_bytes(&evil_seed)
        .verifying_key()
        .to_bytes();
    for target in [honest, first_client] {
        let (nonce, proof) = pop_with(&app, &email, target, &evil_pub, &evil_seed).await;
        let resp = post(
            &app,
            "/auth/login/finish",
            json!({
                "email": email, "auth_key": auth_key, "client_id": target,
                "ed25519_pub": B64.encode(evil_pub), "label": "evil",
                "nonce": nonce, "proof": proof
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "stored key wins");
    }

    // No proof at all (older client): 200, but the token binds no device — writes refused.
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({
            "email": email, "auth_key": auth_key, "client_id": first_client,
            "ed25519_pub": dev_pub_b64(first_client), "label": "old-client"
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let bare = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let resp = post_auth(
        &app,
        "/sync/push",
        &bare,
        json!({ "changes": [{
        "client_id": first_client, "client_seq": 1, "ciphertext": B64.encode(b"x"),
        "schema_version": 1, "engine_version": 16003 }]}),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "device-less token cannot write"
    );

    // A nonce is single-use, and bound to its email.
    let (nonce, proof) = pop(&app, &email, honest).await;
    let body = json!({
        "email": email, "auth_key": auth_key, "client_id": honest,
        "ed25519_pub": dev_pub_b64(honest), "label": "device",
        "nonce": nonce, "proof": proof
    });
    let resp = post(&app, "/auth/login/finish", body.clone()).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = post(&app, "/auth/login/finish", body).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "nonce replay");
    let other_email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let resp = post(&app, "/auth/login/begin", json!({ "email": other_email })).await;
    let foreign_nonce = body_json(resp).await["nonce"].as_str().unwrap().to_string();
    let msg = yapstack_crypto::sign::login_pop_message(
        &B64.decode(&foreign_nonce).unwrap(),
        honest.as_bytes(),
        &dev_pub(honest),
        &email.to_lowercase(),
    );
    let sig = yapstack_crypto::sign::sign_login_pop(&dev_seed(honest), &msg);
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({
            "email": email, "auth_key": auth_key, "client_id": honest,
            "ed25519_pub": dev_pub_b64(honest), "label": "device",
            "nonce": foreign_nonce, "proof": B64.encode(sig)
        }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "nonce bound to its email"
    );

    // Same on the RECOVERY path: presenting an existing device's id with a controlled key
    // and the recovery code fails against the stored key (the grant is not armed).
    let (nonce, proof) = pop_with(&app, &email, honest, &evil_pub, &evil_seed).await;
    let resp = post(
        &app,
        "/auth/recover",
        json!({
            "email": email, "recovery_auth_key": client_recovery_auth_key(&RECOVERY_BYTES),
            "client_id": honest, "ed25519_pub": B64.encode(evil_pub), "label": "evil",
            "nonce": nonce, "proof": proof
        }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "recover: stored key wins"
    );

    // A failed proof BURNS the nonce: the honest device cannot reuse it afterwards.
    let (nonce, _bad) = pop(&app, &email, honest).await;
    let junk = B64.encode([0u8; 64]);
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({
            "email": email, "auth_key": auth_key, "client_id": honest,
            "ed25519_pub": dev_pub_b64(honest), "label": "device",
            "nonce": nonce, "proof": junk
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let nonce_bytes = B64.decode(&nonce).unwrap();
    let msg = yapstack_crypto::sign::login_pop_message(
        &nonce_bytes,
        honest.as_bytes(),
        &dev_pub(honest),
        &email.to_lowercase(),
    );
    let good = B64.encode(yapstack_crypto::sign::sign_login_pop(
        &dev_seed(honest),
        &msg,
    ));
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({
            "email": email, "auth_key": auth_key, "client_id": honest,
            "ed25519_pub": dev_pub_b64(honest), "label": "device",
            "nonce": nonce, "proof": good
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "burned nonce");

    // An EXPIRED nonce (backdated) is refused.
    let (nonce, proof) = pop(&app, &email, honest).await;
    sqlx::query(
        "UPDATE login_nonces SET issued_at = now() - interval '6 minutes' WHERE nonce = $1",
    )
    .bind(B64.decode(&nonce).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let resp = post(
        &app,
        "/auth/login/finish",
        json!({
            "email": email, "auth_key": auth_key, "client_id": honest,
            "ed25519_pub": dev_pub_b64(honest), "label": "device",
            "nonce": nonce, "proof": proof
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "expired nonce");
}

// =====================================================================================
// PROVING TESTS for cluster `roster-approval` (SYNC_REVIEW_FINDINGS.md):
//   #1  "Approval uses the cached roster counter, permanently 409-locking devices out"
//   #2  "Signed roster membership is authored from the relay's unverified device index"
// These are INVESTIGATOR proving tests — do NOT ship as the fix. They pin the current
// buggy mechanism against a live relay so the remediation has a red/green harness.
// =====================================================================================

/// Enroll a NEW device as PENDING via login/finish; return (client_id, access_token).
/// Faithful to the client bootstrap: a fresh device presents its own client_id +
/// Ed25519 pub and is enrolled pending (not auto-promoted).
async fn enroll_pending(app: &axum::Router, email: &str, auth_key: &str) -> (uuid::Uuid, String) {
    let client_id = uuid::Uuid::new_v4();
    let access = login_finish_as(app, email, auth_key, client_id).await.0;
    (client_id, access)
}

/// login/finish for an EXPLICIT client_id. Enrolls it pending on first call; on a later
/// call for an already-active device it is a no-op promotion (ON CONFLICT DO NOTHING)
/// that still returns fresh tokens + the served roster — the ONLY way a client
/// re-anchors its counter cache (`verify_and_inspect_roster` reads the served counter).
/// Returns (access_token, served_roster_counter).
async fn login_finish_as(
    app: &axum::Router,
    email: &str,
    auth_key: &str,
    client_id: uuid::Uuid,
) -> (String, i64) {
    let body = login_finish_body(app, email, auth_key, client_id).await;
    let access = body["access_token"].as_str().unwrap().to_string();
    // The served roster's counter is the value the client would re-anchor its cache to.
    let counter = body["device_list"]["counter"].as_i64().unwrap_or(0);
    (access, counter)
}

async fn login_finish_body(
    app: &axum::Router,
    email: &str,
    auth_key: &str,
    client_id: uuid::Uuid,
) -> Value {
    let pub_b64 = dev_pub_b64(client_id);
    let (nonce, proof) = pop(app, email, client_id).await;
    let resp = post(
        app,
        "/auth/login/finish",
        json!({
            "email": email,
            "auth_key": auth_key,
            "client_id": client_id,
            "ed25519_pub": pub_b64,
            "label": "device",
            "nonce": nonce,
            "proof": proof
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await
}

/// FINDING #1 (historical) — the cached-counter approval deadlock, end to end against a
/// live relay.
///
/// This test models the ORIGINAL client counter algorithm (`new_counter = cached + 1`,
/// write-back only on success, no re-anchor and no 409 handling). A device whose cache
/// lagged by one — ordinary the moment ANOTHER active device performed an approval —
/// computed `stale + 1`, which equalled the stored counter, and `put_roster` returned
/// 409 forever. The relay side is CORRECT (anti-rollback by design, pinned by
/// `roster_counter_anti_rollback_rejects_stale_or_equal`); the fix was client-side and
/// has landed: `sync_approve_device` / `sync_remove_device` re-anchor from
/// `GET /devices/roster` and retry once on 409 (SYNC_SPEC §5.4). This test stays as the
/// demonstration of the lockout mechanism the relay's guard produces.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn finding1_cached_counter_permanently_409_locks_lagging_approver() {
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x22u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let vault_key = [0x33u8; 32];

    // D1 signs up: server counter = 0, D1's cached counter = 0.
    let d1 = uuid::Uuid::new_v4();
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, d1),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let d1_access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let mut d1_cache: i64 = 0;

    // D1 approves D2 -> server counter 1. D1 write-back advances its cache to 1.
    // D2 enrolled pending at counter 0 (its login cached 0, before this approval).
    let (d2, _d2_enroll_access) = enroll_pending(&app, &email, &auth_key).await;
    let (roster, sig) = signed_roster(&vault_key, d1_cache + 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &d1_access,
        json!({ "device_list": roster, "signature": sig, "counter": d1_cache + 1,
                "vault_key_epoch": 0, "active_devices": [d1, d2] }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    d1_cache = body_json(resp).await["counter"].as_i64().unwrap(); // -> 1

    // D2 is now ACTIVE. To become a working approver it re-anchors its counter cache the
    // only way a client can — a full login (verify_and_inspect_roster reads the served
    // roster's counter). Same client_id d2, now active; the login returns counter = 1.
    // This IS the sign-out/sign-in escape hatch the finding names (and the one that wipes
    // the TOFU baselines in the sibling crypto finding).
    let (d2_access, d2_served_counter) = login_finish_as(&app, &email, &auth_key, d2).await;
    let mut d2_cache: i64 = d2_served_counter;
    assert_eq!(
        d2_cache, 1,
        "D2 re-anchored to the current counter via login"
    );

    // D2 approves D3 -> server counter 2. D1's cache is STILL 1 (nothing told it).
    let (d3, _d3_access) = enroll_pending(&app, &email, &auth_key).await;
    let (roster, sig) = signed_roster(&vault_key, d2_cache + 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &d2_access,
        json!({ "device_list": roster, "signature": sig, "counter": d2_cache + 1,
                "vault_key_epoch": 0, "active_devices": [d2, d3] }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    d2_cache = body_json(resp).await["counter"].as_i64().unwrap(); // -> 2
    assert_eq!(d2_cache, 2);

    // Now D1 tries to approve D4 with its stale cache (1): it sends counter = 1 + 1 = 2,
    // which is NOT strictly greater than the stored 2 -> 409.
    let (d4, _d4_access) = enroll_pending(&app, &email, &auth_key).await;
    let (roster, sig) = signed_roster(&vault_key, d1_cache + 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &d1_access,
        json!({ "device_list": roster, "signature": sig, "counter": d1_cache + 1,
                "vault_key_epoch": 0, "active_devices": [d1, d4] }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::CONFLICT,
        "lagging approver sending stale+1 is rejected by anti-rollback"
    );
    // The original client's write-back only ran on a 2xx; the cache stays 1.
    // d1_cache is UNCHANGED here, modelling that the stale value is never advanced.
    assert_eq!(d1_cache, 1, "stale cache is never advanced after a 409");

    // Retry: the original client recomputed the SAME stale+1 -> 409 again. Permanent
    // lock (the shipped client re-anchors instead; see the doc comment above).
    let (roster, sig) = signed_roster(&vault_key, d1_cache + 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &d1_access,
        json!({ "device_list": roster, "signature": sig, "counter": d1_cache + 1,
                "vault_key_epoch": 0, "active_devices": [d1, d4] }),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::CONFLICT,
        "the retry re-sends the same stale counter and is locked out permanently"
    );
}

/// FINDING #1 (regression guard) — `GET /devices/roster` exists and returns the current
/// signed roster with its counter (SYNC_SPEC §9.1), which is what lets the client
/// re-anchor before signing and ends the lockout demonstrated above.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn finding1_no_get_roster_route_to_reanchor_counter() {
    let st = setup().await;
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x22u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let d1 = uuid::Uuid::new_v4();

    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, d1),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let access = body_json(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();

    // Advance the stored counter to 1 so a re-anchor GET would have something to report.
    let vault_key = [0x33u8; 32];
    let (roster, sig) = signed_roster(&vault_key, 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &access,
        json!({ "device_list": roster, "signature": sig, "counter": 1,
                "vault_key_epoch": 0, "active_devices": [] }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // The FIX must let a client learn the authoritative counter without a full re-login.
    let resp = get_auth(&app, "/devices/roster", &access).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "a GET /devices/roster re-anchor route must exist (finding #1 fix); \
         on the reviewed tree there is none, so this is the RED gate"
    );
    let body = body_json(resp).await;
    assert_eq!(
        body["counter"].as_i64(),
        Some(1),
        "the re-anchor route must report the current authoritative counter"
    );
}

/// Signing in must never hold one database connection while asking the pool for another:
/// enough devices doing that at once leave every one of them waiting.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn signing_in_and_recovering_need_only_one_connection() {
    let mut st = setup().await;
    st.pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(2))
        .connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x2cu8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let device = uuid::Uuid::new_v4();
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, device),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    for (path, secret) in [
        ("/auth/login/finish", json!({ "auth_key": auth_key })),
        (
            "/auth/recover",
            json!({ "recovery_auth_key": client_recovery_auth_key(&RECOVERY_BYTES) }),
        ),
    ] {
        let (nonce, proof) = pop(&app, &email, device).await;
        let mut body = json!({
            "email": email, "client_id": device, "ed25519_pub": dev_pub_b64(device),
            "nonce": nonce, "proof": proof
        });
        body.as_object_mut()
            .unwrap()
            .extend(secret.as_object().unwrap().clone());
        let resp = post(&app, path, body).await;
        assert_eq!(resp.status(), StatusCode::OK, "{path}");
    }
}

/// FINDING #2 — the ONLY membership source `sync_approve_device` consults is
/// `GET /devices` (sync.rs:5517), and it folds EVERY row whose relay-supplied
/// `status == "active"` into the vault-signed roster (sync.rs:5536-5548, :5574),
/// never consulting the previously-verified roster (`verify_and_inspect_roster`,
/// sync.rs:4069-4102, extracts self-membership ONLY). This test proves the crux:
/// that `status` field is a RELAY-CONTROLLED, cryptographically-UNBOUND value — a
/// compromised relay can flip a pending attacker device to "active" with a plain
/// UPDATE, and `GET /devices` reports it verbatim. An honest approver folding on that
/// value would therefore sign a membership attestation the vault-key holder never
/// intended. (§0 threat model: the relay is honest-but-curious, potentially compromised.)
///
/// The client-side FOLDING itself is inline in the async command and not unit-reachable,
/// so this is a STRUCTURAL demonstration of the untrusted input + a code citation; it
/// stays green (it pins current relay behavior). The fix's red gate belongs on the
/// client: build the roster from the last VERIFIED roster, using `GET /devices` only to
/// discover pending candidates.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn finding2_get_devices_status_is_relay_mutable_unsigned_membership_source() {
    let st = setup().await;
    let pool = st.pool.clone();
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x22u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);

    // Owner's active device.
    let d1 = uuid::Uuid::new_v4();
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, d1),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let signup = body_json(resp).await;
    let d1_access = signup["access_token"].as_str().unwrap().to_string();
    let tenant: uuid::Uuid = signup["tenant_id"].as_str().unwrap().parse().unwrap();

    // An attacker who holds the password (the §7.5 adversary) enrolls a device -> PENDING.
    let (attacker, _attacker_access) = enroll_pending(&app, &email, &auth_key).await;

    // Sanity: the relay reports the attacker as pending.
    let resp = get_auth(&app, "/devices", &d1_access).await;
    let list = body_json(resp).await;
    let att = list["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["client_id"] == json!(attacker.to_string()))
        .expect("attacker device present")
        .clone();
    assert_eq!(att["status"], json!("pending"));

    // COMPROMISED RELAY: flip the attacker's advisory status to "active" with a plain
    // UPDATE. `devices.status` carries NO signature and NO vault-key binding — it is pure
    // relay-owned metadata, exactly the value the client trusts as its membership source.
    let mut tx = yapstack_server::db::begin_tenant_tx(&pool, tenant)
        .await
        .unwrap();
    let rows = sqlx::query(
        "UPDATE devices SET status = 'active' WHERE workspace_id = $1 AND client_id = $2",
    )
    .bind(tenant)
    .bind(attacker)
    .execute(&mut *tx)
    .await
    .unwrap()
    .rows_affected();
    assert_eq!(
        rows, 1,
        "relay flipped one row pending->active with no crypto"
    );
    tx.commit().await.unwrap();

    // The honest approver's SOLE membership source now reports the attacker as active.
    // sync_approve_device (sync.rs:5536-5538) includes precisely these rows in the
    // vault-signed roster + `active_devices`, with no cross-check against the last
    // verified roster and no human review (the out-of-band fingerprint check covers only
    // the single `find`-matched pending TARGET, sync.rs:5520-5531).
    let resp = get_auth(&app, "/devices", &d1_access).await;
    let list = body_json(resp).await;
    let att = list["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["client_id"] == json!(attacker.to_string()))
        .expect("attacker device present")
        .clone();
    assert_eq!(
        att["status"],
        json!("active"),
        "GET /devices — the client's only membership source — reports relay-chosen, \
         cryptographically-unbound membership; an honest approver folds it into a \
         vault-signed roster (finding #2)"
    );
}

/// A renewal takes the user row before its token row, so that a password change, which holds
/// the user row and then revokes tokens, can't deadlock with it.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_renewal_waits_for_the_user_row_before_it_holds_its_token() {
    let st = setup().await;
    let pool = st.pool.clone();
    let app = build_router(st);
    let email = format!("renew-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x22u8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let resp = post(
        &app,
        "/auth/signup",
        signup_body(&email, &salt_enc, &auth_key),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let refresh = body_json(resp).await["refresh_token"].clone();

    // As a password change does: the user row, held.
    let mut held = pool.begin().await.unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *held)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM users WHERE email = $1 FOR UPDATE")
        .bind(&email)
        .execute(&mut *held)
        .await
        .unwrap();
    let renew = post(&app, "/auth/refresh", json!({ "refresh_token": refresh }));
    let check = async {
        let mut queued = false;
        for _ in 0..500 {
            let (n,): (i64,) = sqlx::query_as(
                "SELECT count(*) FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
            )
            .bind(pid)
            .fetch_one(&pool)
            .await
            .unwrap();
            if n > 0 {
                queued = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(queued, "the renewal didn't wait for the user row");
        // Then a password change could take the token row next.
        let mut tx = pool.begin().await.unwrap();
        let free = sqlx::query(
            "SELECT 1 FROM refresh_tokens t JOIN users u ON u.id = t.user_id \
             WHERE u.email = $1 FOR UPDATE OF t NOWAIT",
        )
        .bind(&email)
        .execute(&mut *tx)
        .await
        .is_ok();
        tx.rollback().await.unwrap();
        held.commit().await.unwrap();
        free
    };
    let (resp, free) = tokio::join!(renew, check);
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        free,
        "the renewal held its token row while it waited for the user row"
    );
}

// ------------------------------------------- revocation racing sign-in and renewal

/// Wait until `n` sessions are queued, directly or behind one another, on the transaction
/// `holder` has open.
async fn wait_until_queued_behind(pool: &sqlx::PgPool, holder: i32, n: i64) {
    for _ in 0..500 {
        let (queued,): (i64,) = sqlx::query_as(
            "WITH RECURSIVE q(pid) AS ( \
                 SELECT $1::int UNION \
                 SELECT a.pid FROM pg_stat_activity a JOIN q ON q.pid = ANY(pg_blocking_pids(a.pid)) \
             ) SELECT count(*) - 1 FROM q",
        )
        .bind(holder)
        .fetch_one(pool)
        .await
        .unwrap();
        if queued >= n {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("never saw {n} sessions queued");
}

struct Pair {
    app: axum::Router,
    pool: sqlx::PgPool,
    ws: uuid::Uuid,
    email: String,
    auth_key: String,
    salt_enc: [u8; 16],
    first: uuid::Uuid,
    first_access: String,
    first_refresh: String,
    second: uuid::Uuid,
    second_refresh: String,
}

/// An account with two approved devices, each holding a live refresh token.
async fn two_active_devices() -> Pair {
    let st = setup().await;
    let pool = st.pool.clone();
    let app = build_router(st);
    let email = format!("kat-{}@example.com", uuid::Uuid::new_v4());
    let salt_enc = [0x2bu8; 16];
    let auth_key = client_auth_key("correct horse battery staple", &salt_enc);
    let first = uuid::Uuid::new_v4();
    let resp = post(
        &app,
        "/auth/signup",
        signup_body_with_client(&email, &salt_enc, &auth_key, first),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let signup = body_json(resp).await;
    let (second, _) = enroll_pending(&app, &email, &auth_key).await;
    let first_access = signup["access_token"].as_str().unwrap().to_string();
    let (roster, sig) = signed_roster(&[0x33u8; 32], 1, 0);
    let resp = put_auth(
        &app,
        "/devices/roster",
        &first_access,
        json!({
            "device_list": roster, "signature": sig, "counter": 1, "vault_key_epoch": 0,
            "active_devices": [first, second]
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let sign_in = login_finish_body(&app, &email, &auth_key, second).await;
    Pair {
        ws: signup["tenant_id"].as_str().unwrap().parse().unwrap(),
        first_refresh: signup["refresh_token"].as_str().unwrap().to_string(),
        app,
        pool,
        email,
        auth_key,
        salt_enc,
        first,
        first_access,
        second,
        second_refresh: sign_in["refresh_token"].as_str().unwrap().to_string(),
    }
}

/// Hold `client`'s refresh rows so a renewal stops part-way, and return the holding backend.
async fn hold_refresh_rows(
    p: &Pair,
    client: uuid::Uuid,
) -> (sqlx::Transaction<'_, sqlx::Postgres>, i32) {
    let mut held = yapstack_server::db::begin_tenant_tx(&p.pool, p.ws)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM refresh_tokens WHERE client_id = $1 FOR UPDATE")
        .bind(client)
        .execute(&mut *held)
        .await
        .unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *held)
        .await
        .unwrap();
    (held, pid)
}

async fn refresh(app: &axum::Router, token: &str) -> axum::response::Response {
    post(app, "/auth/refresh", json!({ "refresh_token": token })).await
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_renewal_racing_a_removal_leaves_no_usable_session() {
    let p = two_active_devices().await;
    let (held, pid) = hold_refresh_rows(&p, p.second).await;

    let renewal = tokio::spawn({
        let (app, token) = (p.app.clone(), p.second_refresh.clone());
        async move { refresh(&app, &token).await }
    });
    wait_until_queued_behind(&p.pool, pid, 1).await;
    let (roster, sig) = signed_roster(&[0x33u8; 32], 2, 0);
    let removal = tokio::spawn({
        let (app, access) = (p.app.clone(), p.first_access.clone());
        let body = json!({
            "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
            "active_devices": [p.first], "revoked_devices": [p.second],
            "current_auth_key": p.auth_key
        });
        async move { put_auth(&app, "/devices/roster", &access, body).await }
    });
    wait_until_queued_behind(&p.pool, pid, 2).await;
    held.commit().await.unwrap();

    // The renewal was first, so it succeeds; the removal then has to catch its new token.
    let renewed = renewal.await.unwrap();
    assert_eq!(renewed.status(), StatusCode::OK);
    let renewed = body_json(renewed).await["refresh_token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(removal.await.unwrap().status(), StatusCode::OK);
    assert_eq!(
        refresh(&p.app, &renewed).await.status(),
        StatusCode::UNAUTHORIZED,
        "the token renewed during the removal must be dead"
    );
    // A token that outlived a removal on an earlier relay version is refused as well.
    let mut tx = yapstack_server::db::begin_tenant_tx(&p.pool, p.ws)
        .await
        .unwrap();
    sqlx::query("UPDATE refresh_tokens SET revoked = false WHERE client_id = $1")
        .bind(p.second)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        refresh(&p.app, &renewed).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        refresh(&p.app, &p.first_refresh).await.status(),
        StatusCode::OK,
        "the remaining device stays signed in"
    );
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_renewal_racing_a_password_change_leaves_no_usable_session() {
    let p = two_active_devices().await;
    let (held, pid) = hold_refresh_rows(&p, p.second).await;

    let renewal = tokio::spawn({
        let (app, token) = (p.app.clone(), p.second_refresh.clone());
        async move { refresh(&app, &token).await }
    });
    wait_until_queued_behind(&p.pool, pid, 1).await;
    let change = tokio::spawn({
        let (app, access) = (p.app.clone(), p.first_access.clone());
        let body = json!({
            "current_auth_key": p.auth_key,
            "auth_key": client_auth_key("new horse battery staple", &p.salt_enc),
            "wrapped_vault_key_password": B64.encode([0x02u8; 105])
        });
        async move { put_auth(&app, "/auth/password", &access, body).await }
    });
    wait_until_queued_behind(&p.pool, pid, 2).await;
    held.commit().await.unwrap();

    let renewed = renewal.await.unwrap();
    assert_eq!(renewed.status(), StatusCode::OK);
    let renewed = body_json(renewed).await["refresh_token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(change.await.unwrap().status(), StatusCode::OK);
    assert_eq!(
        refresh(&p.app, &renewed).await.status(),
        StatusCode::UNAUTHORIZED,
        "the token renewed during the change must be dead"
    );
    assert_eq!(
        refresh(&p.app, &p.first_refresh).await.status(),
        StatusCode::OK,
        "the device that changed the password stays signed in"
    );
}

// ------------------------------------------------- a renewal whose reply was lost

/// Renew with `token`: the whole answer, or `None` for a 401.
async fn renew(p: &Pair, token: &str) -> Option<Value> {
    let resp = refresh(&p.app, token).await;
    match resp.status() {
        StatusCode::OK => Some(body_json(resp).await),
        StatusCode::UNAUTHORIZED => None,
        other => panic!("{other}"),
    }
}

fn refresh_of(tokens: &Value) -> &str {
    tokens["refresh_token"].as_str().unwrap()
}

/// The second device's tokens: how many there are, and how many still work.
async fn second_tokens(p: &Pair) -> (i64, i64) {
    let mut tx = yapstack_server::db::begin_tenant_tx(&p.pool, p.ws)
        .await
        .unwrap();
    sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE rotated_at IS NULL AND NOT revoked) \
         FROM refresh_tokens WHERE client_id = $1 \
           AND family_id = (SELECT family_id FROM refresh_tokens WHERE id = $2)",
    )
    .bind(p.second)
    .bind(jti(&p.second_refresh))
    .fetch_one(&mut *tx)
    .await
    .unwrap()
}

fn jti(token: &str) -> uuid::Uuid {
    yapstack_server::jwt::JwtKeys::new(b"test-secret")
        .verify_refresh(token)
        .unwrap()
        .jti
}

/// Make the renewal that spent `token` look as if it was `hours` ago.
async fn renewed_hours_ago(p: &Pair, token: &str, hours: i32) {
    let mut tx = yapstack_server::db::begin_tenant_tx(&p.pool, p.ws)
        .await
        .unwrap();
    for sql in [
        "UPDATE refresh_tokens SET issued_at = issued_at - make_interval(hours => $2), \
             expires_at = expires_at - make_interval(hours => $2) \
         WHERE id = (SELECT replaced_by FROM refresh_tokens WHERE id = $1)",
        "UPDATE refresh_tokens SET rotated_at = rotated_at - make_interval(hours => $2) \
         WHERE id = $1 AND rotated_at IS NOT NULL",
    ] {
        let done = sqlx::query(sql)
            .bind(jti(token))
            .bind(hours)
            .execute(&mut *tx)
            .await
            .unwrap();
        assert_eq!(done.rows_affected(), 1);
    }
    tx.commit().await.unwrap();
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_renewal_whose_reply_was_lost_can_be_asked_for_again() {
    let p = two_active_devices().await;
    let lost = renew(&p, &p.second_refresh).await.unwrap();
    // Late enough that a token dated now would differ.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    for _ in 0..3 {
        let again = renew(&p, &p.second_refresh).await.expect("a retry");
        assert_eq!(again, lost, "the same tokens, which last no longer");
    }
    assert_eq!(second_tokens(&p).await, (2, 1), "no second chain");
    let access = lost["access_token"].as_str().unwrap();
    let resp = get_auth(&p.app, "/sync/pull?since=0", access).await;
    assert_eq!(resp.status(), StatusCode::OK);

    // The sign-in carries on, and after an ordinary renewal a lost reply is forgiven again.
    let next = renew(&p, refresh_of(&lost)).await.unwrap();
    let lost = renew(&p, refresh_of(&next)).await.unwrap();
    assert_eq!(renew(&p, refresh_of(&next)).await.unwrap(), lost);
}

/// The device slept through the reply. It gets the token it was given then, which has run out,
/// and never a fresh one: renewing once more is what gets it going.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_retry_hours_later_gets_the_old_access_token_and_renews_once_more() {
    let p = two_active_devices().await;
    renew(&p, &p.second_refresh).await.unwrap();
    renewed_hours_ago(&p, &p.second_refresh, 9).await;
    let again = renew(&p, &p.second_refresh).await.expect("a retry");
    assert_eq!(renew(&p, &p.second_refresh).await.unwrap(), again);
    let access = again["access_token"].as_str().unwrap();
    let resp = get_auth(&p.app, "/sync/pull?since=0", access).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "it has run out");

    let next = renew(&p, refresh_of(&again)).await.unwrap();
    let access = next["access_token"].as_str().unwrap();
    let resp = get_auth(&p.app, "/sync/pull?since=0", access).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(second_tokens(&p).await, (3, 1));
}

/// Two spent tokens shown at once: both are refused, and neither waits for the other.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn two_spent_tokens_shown_at_once_are_both_refused() {
    for _ in 0..5 {
        let p = two_active_devices().await;
        let second = renew(&p, &p.second_refresh).await.unwrap();
        let third = renew(&p, refresh_of(&second)).await.unwrap();
        renew(&p, refresh_of(&third)).await.unwrap();
        let (held, pid) = hold_refresh_rows(&p, p.second).await;
        let release = async {
            wait_until_queued_behind(&p.pool, pid, 2).await;
            held.commit().await.unwrap();
        };
        // `renew` panics on the 500 that a deadlock would be.
        let (a, b, ()) = tokio::join!(
            renew(&p, &p.second_refresh),
            renew(&p, refresh_of(&second)),
            release
        );
        assert!(a.is_none() && b.is_none());
        assert_eq!(second_tokens(&p).await, (4, 0));
    }
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_retry_after_its_successor_was_renewed_ends_the_sign_in() {
    let p = two_active_devices().await;
    let second = renew(&p, &p.second_refresh).await.unwrap();
    let third = renew(&p, refresh_of(&second)).await.unwrap();
    assert!(renew(&p, &p.second_refresh).await.is_none());
    assert!(renew(&p, refresh_of(&third)).await.is_none());
    assert_eq!(second_tokens(&p).await, (3, 0));
}

/// Two holders of one token can both be answered once. However close together they then renew,
/// the second one ends the sign-in, so nobody can follow another's renewals unnoticed.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn two_holders_of_a_sign_in_are_noticed_at_the_next_renewal() {
    let p = two_active_devices().await;
    let one = renew(&p, &p.second_refresh).await.unwrap();
    let other = renew(&p, &p.second_refresh).await.unwrap();
    let ahead = renew(&p, refresh_of(&one)).await.unwrap();
    assert!(renew(&p, refresh_of(&other)).await.is_none());
    assert!(renew(&p, refresh_of(&ahead)).await.is_none());
    assert_eq!(second_tokens(&p).await, (3, 0));
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn concurrent_renewals_with_one_token_make_one_chain() {
    // Both are waiting for the token's row at the same moment. Without `FOR UPDATE` each would
    // find it fresh and start a chain of its own.
    let p = two_active_devices().await;
    let (held, pid) = hold_refresh_rows(&p, p.second).await;
    let release = async {
        wait_until_queued_behind(&p.pool, pid, 2).await;
        held.commit().await.unwrap();
    };
    let (a, b, ()) = tokio::join!(
        renew(&p, &p.second_refresh),
        renew(&p, &p.second_refresh),
        release
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a, b);
    assert_eq!(second_tokens(&p).await, (2, 1));
    assert!(renew(&p, refresh_of(&a)).await.is_some());
    assert!(renew(&p, refresh_of(&b)).await.is_none());
    assert_eq!(second_tokens(&p).await, (3, 0));
}

/// The retry and the renewal of the token it asks for run at the same moment.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_retry_racing_its_successors_renewal_never_leaves_two_chains() {
    for _ in 0..5 {
        let p = two_active_devices().await;
        let second = renew(&p, &p.second_refresh).await.unwrap();
        let (held, pid) = hold_refresh_rows(&p, p.second).await;
        let release = async {
            wait_until_queued_behind(&p.pool, pid, 2).await;
            held.commit().await.unwrap();
        };
        let (retried, third, ()) = tokio::join!(
            renew(&p, &p.second_refresh),
            renew(&p, refresh_of(&second)),
            release
        );
        let third = third.expect("the token was still good");
        match retried {
            // Answered first: then the token it got is spent by now, with no retry of its own.
            Some(retried) => {
                assert_eq!(retried, second);
                assert_eq!(second_tokens(&p).await, (3, 1));
                assert!(renew(&p, refresh_of(&retried)).await.is_none());
            }
            None => assert_eq!(second_tokens(&p).await, (3, 0)),
        }
        assert!(renew(&p, refresh_of(&third)).await.is_none());
    }
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_retry_after_a_removal_or_a_password_change_is_refused() {
    for remove in [true, false] {
        let p = two_active_devices().await;
        let lost = renew(&p, &p.second_refresh).await.unwrap();
        let (path, body) = if remove {
            let (roster, sig) = signed_roster(&[0x33u8; 32], 2, 0);
            let body = json!({
                "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
                "active_devices": [p.first], "revoked_devices": [p.second],
                "current_auth_key": p.auth_key
            });
            ("/devices/roster", body)
        } else {
            let body = json!({
                "current_auth_key": p.auth_key,
                "auth_key": client_auth_key("new horse battery staple", &p.salt_enc),
                "wrapped_vault_key_password": B64.encode([0x02u8; 105])
            });
            ("/auth/password", body)
        };
        let resp = put_auth(&p.app, path, &p.first_access, body).await;
        assert_eq!(resp.status(), StatusCode::OK, "{path}");
        assert!(renew(&p, &p.second_refresh).await.is_none(), "{path}");
        assert!(renew(&p, refresh_of(&lost)).await.is_none(), "{path}");
        assert_eq!(second_tokens(&p).await, (2, 0), "{path}");
        assert!(renew(&p, &p.first_refresh).await.is_some(), "{path}");
    }
}

/// The old password is checked, then the password changes before the session is issued.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn an_old_password_sign_in_racing_a_change_is_refused() {
    let p = two_active_devices().await;

    // Stand in for the change handler, holding the user row as it does until it commits.
    let mut change = yapstack_server::db::begin_tenant_tx(&p.pool, p.ws)
        .await
        .unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *change)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM users WHERE lower(email) = lower($1) FOR UPDATE")
        .bind(&p.email)
        .execute(&mut *change)
        .await
        .unwrap();

    let sign_in = tokio::spawn({
        let (app, email, auth_key) = (p.app.clone(), p.email.clone(), p.auth_key.clone());
        async move {
            post(
                &app,
                "/auth/login/finish",
                json!({ "email": email, "auth_key": auth_key }),
            )
            .await
        }
    });
    wait_until_queued_behind(&p.pool, pid, 1).await;
    sqlx::query("UPDATE users SET verifier = $2 WHERE lower(email) = lower($1)")
        .bind(&p.email)
        .bind([9u8; 32].as_slice())
        .execute(&mut *change)
        .await
        .unwrap();
    change.commit().await.unwrap();

    assert_eq!(
        sign_in.await.unwrap().status(),
        StatusCode::UNAUTHORIZED,
        "a sign-in with the old password must not outlive the change"
    );
}

// --------------------------------------- password change and recovery, one after another

impl Pair {
    /// Hold the rows `lock` selects for `$1`, as a request part-way through would.
    async fn hold(
        &self,
        lock: &str,
        client: uuid::Uuid,
    ) -> (sqlx::Transaction<'_, sqlx::Postgres>, i32) {
        let mut held = yapstack_server::db::begin_tenant_tx(&self.pool, self.ws)
            .await
            .unwrap();
        sqlx::query(lock)
            .bind(client)
            .execute(&mut *held)
            .await
            .unwrap();
        let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
            .fetch_one(&mut *held)
            .await
            .unwrap();
        (held, pid)
    }

    /// Change the password with `access`. The new one is the same, which the relay can't see.
    async fn change_password(&self, access: &str) -> StatusCode {
        let body = json!({
            "current_auth_key": self.auth_key, "auth_key": self.auth_key,
            "wrapped_vault_key_password": B64.encode([0x02u8; 105])
        });
        put_auth(&self.app, "/auth/password", access, body)
            .await
            .status()
    }

    async fn recover(&self, client: uuid::Uuid) -> StatusCode {
        recover_as(&self.app, &self.email, client).await
    }
}

async fn recover_as(app: &axum::Router, email: &str, client: uuid::Uuid) -> StatusCode {
    let (nonce, proof) = pop(app, email, client).await;
    let body = json!({
        "email": email, "recovery_auth_key": client_recovery_auth_key(&RECOVERY_BYTES),
        "client_id": client, "ed25519_pub": dev_pub_b64(client), "nonce": nonce, "proof": proof
    });
    post(app, "/auth/recover", body).await.status()
}

const USER_OF: &str = "SELECT 1 FROM users WHERE id = \
                       (SELECT user_id FROM devices WHERE client_id = $1) FOR UPDATE";
const DEVICE: &str = "SELECT 1 FROM devices WHERE client_id = $1 FOR UPDATE";

/// The removal and the removed device's password change arrive together, the removal first.
/// The change waits for it and is refused.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_device_being_removed_cannot_still_change_the_password() {
    let p = two_active_devices().await;
    let second_access = login_finish_as(&p.app, &p.email, &p.auth_key, p.second)
        .await
        .0;
    // A roster upload takes the user row first too (CRYPTO_SPEC §15.8), so the removal and
    // the change meet there: the removal in front, the change behind it.
    let (held, pid) = p.hold(USER_OF, p.first).await;
    let removal = async {
        let (roster, sig) = signed_roster(&[0x33u8; 32], 2, 0);
        let body = json!({
            "device_list": roster, "signature": sig, "counter": 2, "vault_key_epoch": 0,
            "active_devices": [p.first], "revoked_devices": [p.second],
            "current_auth_key": p.auth_key
        });
        put_auth(&p.app, "/devices/roster", &p.first_access, body)
            .await
            .status()
    };
    let change = async {
        wait_until_queued_behind(&p.pool, pid, 1).await;
        p.change_password(&second_access).await
    };
    let release = async {
        wait_until_queued_behind(&p.pool, pid, 2).await;
        held.commit().await.unwrap();
    };
    // Fail rather than wait for ever if the two ever wait for each other.
    let (removed, changed, ()) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        tokio::join!(removal, change, release)
    })
    .await
    .expect("the removal and the password change wait for each other");
    assert_eq!(removed, StatusCode::OK);
    assert_eq!(changed, StatusCode::FORBIDDEN);
    assert_eq!(
        refresh(&p.app, &p.first_refresh).await.status(),
        StatusCode::OK,
        "the removed device signed nobody out"
    );
}

/// User, device, tokens: the order the other sign-in routes use.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_password_change_locks_its_device_before_any_tokens() {
    let p = two_active_devices().await;
    let (mut held, pid) = p.hold(DEVICE, p.first).await;
    let check = async {
        wait_until_queued_behind(&p.pool, pid, 1).await;
        sqlx::query("SELECT 1 FROM refresh_tokens WHERE client_id = $1 FOR UPDATE NOWAIT")
            .bind(p.second)
            .execute(&mut *held)
            .await
            .expect("no tokens are locked yet");
        held.commit().await.unwrap();
    };
    let (changed, ()) = tokio::join!(p.change_password(&p.first_access), check);
    assert_eq!(changed, StatusCode::OK);
}

/// A device that recovered sets a new password, while its recovery request is sent again.
/// Each used to hold what the other needed, and one of them failed.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn recovering_again_during_a_password_change_fails_neither() {
    let p = two_active_devices().await;
    assert_eq!(p.recover(p.first).await, StatusCode::OK);
    let (held, pid) = p.hold(DEVICE, p.first).await;
    let change = async {
        wait_until_queued_behind(&p.pool, pid, 1).await;
        p.change_password(&p.first_access).await
    };
    let release = async {
        wait_until_queued_behind(&p.pool, pid, 2).await;
        held.commit().await.unwrap();
    };
    let (recovered, changed, ()) = tokio::join!(p.recover(p.first), change, release);
    assert_eq!((recovered, changed), (StatusCode::OK, StatusCode::OK));
}

/// A device id belongs to one account. Signing in to another one with it is a 409 that the
/// app can act on, also where row-level security hides the other account's row.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn another_accounts_device_id_is_a_conflict_as_the_restricted_role() {
    let p = two_active_devices().await;
    let url = std::env::var("DATABASE_URL").unwrap();
    let restricted =
        yapstack_server::db::connect(&format!("{url}?options=-c%20role%3Dyapstack_app"))
            .await
            .unwrap();
    let app = build_router(AppState::new(restricted, (*setup().await.config).clone()));
    let other = two_active_devices().await;
    assert_eq!(
        recover_as(&app, &p.email, other.first).await,
        StatusCode::CONFLICT
    );
    let (nonce, proof) = pop(&app, &p.email, other.first).await;
    let body = json!({
        "email": p.email, "auth_key": p.auth_key, "client_id": other.first,
        "ed25519_pub": dev_pub_b64(other.first), "nonce": nonce, "proof": proof
    });
    let resp = post(&app, "/auth/login/finish", body).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    // Its own device still signs in and recovers there.
    assert_eq!(recover_as(&app, &p.email, p.second).await, StatusCode::OK);
    login_finish_as(&app, &p.email, &p.auth_key, p.second).await;
}
