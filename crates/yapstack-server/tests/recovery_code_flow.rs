// SPDX-License-Identifier: AGPL-3.0-only
//! Replacing the recovery code (CRYPTO_SPEC §16.7) against a LIVE Postgres, as the non-owner
//! serving role, with the real client cryptography. `#[ignore]`-gated like the other relay
//! integration suites. Run with
//!
//! ```text
//! DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/yapstack_test \
//!   cargo test -p yapstack-server --test recovery_code_flow -- --ignored
//! ```

use std::sync::{Mutex, Once};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ed25519_dalek::SigningKey;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;
use yapstack_crypto::recovery::ReplaceClaim;
use yapstack_crypto::roster::{self, RosterDeviceEntry, SignedRoster};
use yapstack_crypto::{aead, kdf, sign, VERSION};
use yapstack_server::{build_router, AppState, Config};

const VAULT_KEY: [u8; 32] = [0x33; 32];
const SALT: [u8; 16] = [0x22; 16];
const PASSWORD: &str = "correct horse battery staple";
const OLD_CODE: [u8; 20] = [0x5a; 20];
const NEW_CODE: [u8; 20] = [0x6b; 20];
const PW: &[u8] = b"yapstack.wrap.vault.pw.v1";
const REC: &[u8] = b"yapstack.wrap.vault.rec.v1";

// ----------------------------------------------------------------- the relay

struct Relay {
    app: Router,
    pool: PgPool,
}

async fn relay() -> Relay {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL for --ignored tests");
    let owner = yapstack_server::db::connect(&url).await.unwrap();
    yapstack_server::db::migrate(&owner).await.unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(12)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE yapstack_app").execute(conn).await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    let cfg = Config::from_toml_str(&format!(
        "database_url = \"{url}\"\njwt_secret = \"test-secret\"\nserver_pepper = \"test-pepper\"\n\
         [ratelimit]\nlogin_per_minute = 200\n"
    ))
    .unwrap();
    Relay {
        app: build_router(AppState::new(pool.clone(), cfg)),
        pool,
    }
}

impl Relay {
    async fn send(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut b = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json");
        if let Some(t) = token {
            b = b.header("authorization", format!("Bearer {t}"));
        }
        let body = if method == "GET" {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };
        let resp = self
            .app
            .clone()
            .oneshot(b.body(body).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn info(&self, d: &Device) -> Value {
        let (status, v) = self
            .send("GET", "/auth/recovery-code", Some(&d.token), Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK, "{v}");
        v
    }

    async fn replace(&self, d: &Device, body: &Value) -> (StatusCode, Value) {
        self.send("PUT", "/auth/recovery-code", Some(&d.token), body.clone())
            .await
    }
}

fn code(v: &Value) -> &str {
    v["code"].as_str().unwrap_or_default()
}

// ---------------------------------------------------------------- the client

fn wrap(root: &[u8; 32], key: &[u8; 32], domain: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; 24];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut nonce);
    aead::seal_committing(root, &nonce, key, &aead::lp(&[&[VERSION], domain])).unwrap()
}

fn open(root: &[u8; 32], blob: &Value, domain: &[u8]) -> Vec<u8> {
    let blob = B64.decode(blob.as_str().unwrap()).unwrap();
    aead::open_committing(root, &blob, &aead::lp(&[&[VERSION], domain])).unwrap()
}

fn password_keys(password: &str) -> (String, [u8; 32]) {
    let stretch = kdf::client_stretch(password.as_bytes(), &SALT).unwrap();
    let (auth, master) = kdf::split_keys(&stretch);
    (B64.encode(auth), master.try_into().unwrap())
}

struct Device {
    id: Uuid,
    seed: [u8; 32],
    token: String,
    refresh: String,
}

struct Account {
    email: String,
    tenant: Uuid,
    first: Device,
}

fn new_device() -> (Uuid, [u8; 32], [u8; 32]) {
    let id = Uuid::new_v4();
    let seed: [u8; 32] = yapstack_crypto::hkdf::expand(id.as_bytes(), b"test-seed", 32)
        .try_into()
        .unwrap();
    (
        id,
        seed,
        SigningKey::from_bytes(&seed).verifying_key().to_bytes(),
    )
}

fn signed_list(counter: u64, devices: &[(Uuid, [u8; 32])]) -> (Value, String) {
    let list = SignedRoster {
        version: 1,
        tenant_id: Uuid::nil(),
        vault_key_epoch: 0,
        counter,
        devices: devices
            .iter()
            .map(|(id, key)| RosterDeviceEntry {
                client_id: *id,
                ed25519_pub: B64.encode(key),
                label: "device".into(),
                added_at: "2026-01-01T00:00:00Z".into(),
            })
            .collect(),
    };
    let sig = sign::sign_roster(&VAULT_KEY, &roster::canonical_bytes(&list).unwrap());
    (serde_json::to_value(list).unwrap(), B64.encode(sig))
}

fn public(d: &Device) -> [u8; 32] {
    SigningKey::from_bytes(&d.seed).verifying_key().to_bytes()
}

fn tokens(id: Uuid, seed: [u8; 32], v: &Value) -> Device {
    Device {
        id,
        seed,
        token: v["access_token"].as_str().unwrap().into(),
        refresh: v["refresh_token"].as_str().unwrap().into(),
    }
}

/// Sign up as the app does (also alpha.14 and alpha.15, whose requests are the same).
async fn sign_up(r: &Relay) -> Account {
    let email = format!("code-{}@example.com", Uuid::new_v4());
    let (auth_key, master) = password_keys(PASSWORD);
    let (recovery_key, recovery_auth) = kdf::recovery_split(&OLD_CODE);
    let (id, seed, key) = new_device();
    let (list, signature) = signed_list(0, &[(id, key)]);
    let (status, v) = r
        .send(
            "POST",
            "/auth/signup",
            None,
            json!({
                "email": email, "auth_key": auth_key, "salt_enc": B64.encode(SALT),
                "recovery_auth_key": B64.encode(recovery_auth),
                "wrapped_vault_key_password": B64.encode(wrap(&master, &VAULT_KEY, PW)),
                "wrapped_vault_key_recovery": B64.encode(wrap(&recovery_key, &VAULT_KEY, REC)),
                "device_list": {
                    "device_list": list, "signature": signature, "counter": 0,
                    "vault_key_epoch": 0, "client_id": id, "ed25519_pub": B64.encode(key),
                    "label": "first"
                }
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    Account {
        email,
        tenant: v["tenant_id"].as_str().unwrap().parse().unwrap(),
        first: tokens(id, seed, &v),
    }
}

/// The device fields of a sign-in, with the proof of the device's key (A10).
async fn identity(r: &Relay, email: &str, id: Uuid, seed: &[u8; 32]) -> Value {
    let (_, begun) = r
        .send("POST", "/auth/login/begin", None, json!({ "email": email }))
        .await;
    let key = SigningKey::from_bytes(seed).verifying_key().to_bytes();
    let nonce = B64.decode(begun["nonce"].as_str().unwrap()).unwrap();
    let message = sign::login_pop_message(&nonce, id.as_bytes(), &key, email);
    json!({
        "email": email, "client_id": id, "ed25519_pub": B64.encode(key),
        "nonce": begun["nonce"], "proof": B64.encode(sign::sign_login_pop(seed, &message)),
    })
}

async fn sign_in(
    r: &Relay,
    a: &Account,
    password: &str,
    id: Uuid,
    seed: [u8; 32],
) -> (StatusCode, Value) {
    let mut body = identity(r, &a.email, id, &seed).await;
    body["auth_key"] = json!(password_keys(password).0);
    r.send("POST", "/auth/login/finish", None, body).await
}

/// Recover with a code, as the app does.
async fn recover(
    r: &Relay,
    a: &Account,
    code: &[u8; 20],
    id: Uuid,
    seed: [u8; 32],
) -> (StatusCode, Value) {
    let mut body = identity(r, &a.email, id, &seed).await;
    body["recovery_auth_key"] = json!(B64.encode(kdf::recovery_split(code).1));
    r.send("POST", "/auth/recover", None, body).await
}

async fn code_works(r: &Relay, a: &Account, code: &[u8; 20]) -> bool {
    let (status, v) = recover(r, a, code, a.first.id, a.first.seed).await;
    if status == StatusCode::OK {
        let opened = open(
            &kdf::recovery_split(code).0,
            &v["wrapped_vault_key_recovery"],
            REC,
        );
        assert_eq!(opened, VAULT_KEY, "the code opens the vault key");
    } else {
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{v}");
    }
    status == StatusCode::OK
}

/// A second device that signed in with the password and was approved.
async fn approved_device(r: &Relay, a: &Account) -> Device {
    let (id, seed, key) = new_device();
    let (status, v) = sign_in(r, a, PASSWORD, id, seed).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let (list, signature) = signed_list(1, &[(a.first.id, public(&a.first)), (id, key)]);
    let (status, said) = r
        .send(
            "PUT",
            "/devices/roster",
            Some(&a.first.token),
            json!({
                "device_list": list, "signature": signature, "counter": 1,
                "vault_key_epoch": 0, "active_devices": [a.first.id, id]
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{said}");
    tokens(id, seed, &v)
}

/// The request that makes `code` the account's recovery code, signed by `signer`.
fn request(a: &Account, signer: &Device, code: &[u8; 20], version: u64) -> Value {
    request_at(a, signer, code, version, 0)
}

fn request_at(a: &Account, signer: &Device, code: &[u8; 20], version: u64, epoch: u32) -> Value {
    let (recovery_key, recovery_auth) = kdf::recovery_split(code);
    let wrapped = wrap(&recovery_key, &VAULT_KEY, REC);
    let proof = ReplaceClaim {
        tenant_id: a.tenant.as_bytes(),
        client_id: signer.id.as_bytes(),
        version,
        vault_key_epoch: epoch,
        wrapped_vault_key_recovery: &wrapped,
        recovery_auth_key: &recovery_auth,
    }
    .sign(&signer.seed);
    json!({
        "version": version, "vault_key_epoch": epoch,
        "wrapped_vault_key_recovery": B64.encode(&wrapped),
        "recovery_auth_key": B64.encode(recovery_auth), "proof": B64.encode(proof),
    })
}

// ------------------------------------------------------------------ the tests

/// KC13, and KC14: the old code works until the new one is accepted, and not after. The new
/// one then does everything the first one did, on a device that lost everything, up to setting
/// a new password without the old one and signing in with it.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_new_code_replaces_the_old_one_and_recovers_the_account() {
    let r = relay().await;
    let a = sign_up(&r).await;
    let (_, offered) = r.send("GET", "/sync/info", None, Value::Null).await;
    assert_eq!(offered["recovery_code"], 1);
    let first = r.info(&a.first).await;
    let hash = first["wrap_hash"].clone();
    assert_eq!(
        first,
        json!({
            "version": 0, "wrap_hash": hash, "saved": true, "changed_at": null, "changed_by": null
        })
    );

    let body = request(&a, &a.first, &NEW_CODE, 1);
    assert!(code_works(&r, &a, &OLD_CODE).await, "until the commit");
    assert!(!code_works(&r, &a, &NEW_CODE).await, "not before it");
    let (status, v) = r.replace(&a.first, &body).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["version"], 1);
    let sent = B64
        .decode(body["wrapped_vault_key_recovery"].as_str().unwrap())
        .unwrap();
    assert_eq!(v["wrap_hash"], B64.encode(Sha256::digest(sent)));
    assert_ne!(v["wrap_hash"], hash, "it names the code");
    assert_eq!(v["changed_by"], json!(a.first.id));
    assert!(v["changed_at"].is_string());
    assert_eq!(r.info(&a.first).await, v);
    assert!(!code_works(&r, &a, &OLD_CODE).await, "the old code stopped");

    // A new computer with nothing but the email and the new code.
    let (id, seed, key) = new_device();
    let (status, v) = recover(&r, &a, &NEW_CODE, id, seed).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let vault_key: [u8; 32] = open(
        &kdf::recovery_split(&NEW_CODE).0,
        &v["wrapped_vault_key_recovery"],
        REC,
    )
    .try_into()
    .unwrap();
    assert_eq!(vault_key, VAULT_KEY);
    let list: SignedRoster = serde_json::from_value(v["device_list"].clone()).unwrap();
    let signature: [u8; 64] = B64
        .decode(v["signature"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let list_key = sign::roster_signing_key(&vault_key).verifying_key();
    sign::verify_roster(
        &list_key.to_bytes(),
        &roster::canonical_bytes(&list).unwrap(),
        &signature,
    )
    .unwrap();
    let recovered = tokens(id, seed, &v);
    let (next, signature) = signed_list(1, &[(a.first.id, public(&a.first)), (id, key)]);
    let (status, said) = r
        .send(
            "PUT",
            "/devices/roster",
            Some(&recovered.token),
            json!({
                "device_list": next, "signature": signature, "counter": 1,
                "vault_key_epoch": 0, "active_devices": [a.first.id, id]
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "it admits itself (A7): {said}");
    let (auth_key, master) = password_keys("a new password");
    let (status, said) = r
        .send(
            "PUT",
            "/auth/password",
            Some(&recovered.token),
            json!({
                "auth_key": auth_key,
                "wrapped_vault_key_password": B64.encode(wrap(&master, &vault_key, PW))
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "without the old password: {said}");
    let (status, v) = sign_in(&r, &a, "a new password", id, seed).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(
        open(&master, &v["wrapped_vault_key_password"], PW),
        VAULT_KEY
    );
}

/// KC14: a paired device that never saw a code, with the password lost too, repairs both alone.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_device_that_never_saw_the_code_replaces_it_and_then_the_password() {
    let r = relay().await;
    let a = sign_up(&r).await;
    let d = approved_device(&r, &a).await;
    let (status, v) = r.replace(&d, &request(&a, &d, &NEW_CODE, 1)).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(r.info(&a.first).await["changed_by"], json!(d.id));

    let (auth_key, master) = password_keys("a new password");
    let change = json!({
        "auth_key": auth_key,
        "wrapped_vault_key_password": B64.encode(wrap(&master, &VAULT_KEY, PW))
    });
    let (status, _) = r
        .send("PUT", "/auth/password", Some(&d.token), change.clone())
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "not without the code");
    let (status, v) = recover(&r, &a, &NEW_CODE, d.id, d.seed).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let again = tokens(d.id, d.seed, &v);
    let (status, v) = r
        .send("PUT", "/auth/password", Some(&again.token), change)
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
}

/// The reply was lost and the app sends the same bytes again: the same answer, and nothing
/// changes. Anything else under a version that is taken is refused.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_same_request_again_succeeds_and_changes_nothing() {
    let r = relay().await;
    let a = sign_up(&r).await;
    let body = request(&a, &a.first, &NEW_CODE, 1);
    let (status, first) = r.replace(&a.first, &body).await;
    assert_eq!(status, StatusCode::OK);
    let stored = || async {
        let row: (i64, Vec<u8>, Vec<u8>, Vec<u8>) = sqlx::query_as(
            "SELECT recovery_version, recovery_salt, recovery_verifier, \
                    wrapped_vault_key_recovery FROM users WHERE email = $1",
        )
        .bind(&a.email)
        .fetch_one(&r.pool)
        .await
        .unwrap();
        row
    };
    let before = stored().await;
    let (status, second) = r.replace(&a.first, &body).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second, first);
    assert_eq!(stored().await, before);

    // The same wrap with another code's key, correctly signed.
    let wrapped = B64
        .decode(body["wrapped_vault_key_recovery"].as_str().unwrap())
        .unwrap();
    let other = kdf::recovery_split(&[0x7c; 20]).1;
    let proof = ReplaceClaim {
        tenant_id: a.tenant.as_bytes(),
        client_id: a.first.id.as_bytes(),
        version: 1,
        vault_key_epoch: 0,
        wrapped_vault_key_recovery: &wrapped,
        recovery_auth_key: &other,
    }
    .sign(&a.first.seed);
    let mut mixed = body.clone();
    mixed["recovery_auth_key"] = json!(B64.encode(other));
    mixed["proof"] = json!(B64.encode(proof));
    for (what, body) in [
        ("another key", mixed),
        ("another code", request(&a, &a.first, &[0x7c; 20], 1)),
        ("a skipped version", request(&a, &a.first, &[0x7c; 20], 3)),
    ] {
        let (status, v) = r.replace(&a.first, &body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{what}: {v}");
        assert_eq!(code(&v), "recovery_code_changed", "{what}");
    }
    assert_eq!(stored().await, before);
    assert!(code_works(&r, &a, &NEW_CODE).await);
}

/// Two devices at once: one code counts afterwards, and the other device is told.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn of_two_devices_at_once_one_wins_and_the_other_is_told() {
    let r = relay().await;
    let a = sign_up(&r).await;
    let d = approved_device(&r, &a).await;
    let codes = [[0x01; 20], [0x02; 20]];
    let bodies = [
        request(&a, &a.first, &codes[0], 1),
        request(&a, &d, &codes[1], 1),
    ];
    // Both are waiting for the user row when it is let go, so neither is simply first.
    let mut held = r.pool.begin().await.unwrap();
    let pid = hold_user(&mut held, &a).await;
    let (one, two, ()) = tokio::join!(
        r.replace(&a.first, &bodies[0]),
        r.replace(&d, &bodies[1]),
        async {
            wait_for_queue(&r.pool, pid, 2).await;
            held.commit().await.unwrap();
        }
    );
    let won = usize::from(two.0 == StatusCode::OK);
    let (winner, loser) = if won == 0 { (&one, &two) } else { (&two, &one) };
    assert_eq!(winner.0, StatusCode::OK, "{one:?} {two:?}");
    assert_eq!(loser.0, StatusCode::CONFLICT, "{one:?} {two:?}");
    assert_eq!(code(&loser.1), "recovery_code_changed");
    assert!(!code_works(&r, &a, &OLD_CODE).await);
    assert!(code_works(&r, &a, &codes[won]).await);
    assert!(!code_works(&r, &a, &codes[1 - won]).await);
    let by = [a.first.id, d.id][won];
    assert_eq!(r.info(&a.first).await["changed_by"], json!(by));
}

/// KC13: only an approved device with a live sign-in and its own key can do it. Each refusal
/// leaves the old code working.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_waiting_removed_or_signed_out_device_and_a_stolen_token_are_refused() {
    let r = relay().await;
    let a = sign_up(&r).await;
    let d = approved_device(&r, &a).await;
    // `d`'s token, and a proof for `d` made with the key `seed`.
    let refused = |who: &'static str, d: &Device, seed: [u8; 32], want: StatusCode| {
        let signer = Device {
            id: d.id,
            seed,
            token: String::new(),
            refresh: String::new(),
        };
        let (r, token) = (&r, d.token.clone());
        let body = request(&a, &signer, &NEW_CODE, 1);
        async move {
            let (status, v) = r
                .send("PUT", "/auth/recovery-code", Some(&token), body)
                .await;
            assert_eq!(status, want, "{who}: {v}");
        }
    };

    let (id, seed, _) = new_device();
    let (_, v) = sign_in(&r, &a, PASSWORD, id, seed).await;
    let waiting = tokens(id, seed, &v);
    refused("waiting", &waiting, waiting.seed, StatusCode::FORBIDDEN).await;
    refused("stolen token", &d, a.first.seed, StatusCode::FORBIDDEN).await;

    // Signed out: the access token hasn't run out yet.
    let (status, _) = r
        .send(
            "POST",
            "/auth/sign-out",
            None,
            json!({ "refresh_token": d.refresh }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    refused("signed out", &d, d.seed, StatusCode::UNAUTHORIZED).await;
    for (method, path, body) in [
        ("GET", "/auth/recovery-code", Value::Null),
        (
            "POST",
            "/auth/password/check",
            json!({ "auth_key": password_keys(PASSWORD).0 }),
        ),
    ] {
        let (status, _) = r.send(method, path, Some(&d.token), body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "signed out: {path}");
    }

    // Removed by the first device.
    let (_, v) = sign_in(&r, &a, PASSWORD, d.id, d.seed).await;
    let d = tokens(d.id, d.seed, &v);
    let (list, signature) = signed_list(2, &[(a.first.id, public(&a.first))]);
    let (status, v) = r
        .send(
            "PUT",
            "/devices/roster",
            Some(&a.first.token),
            json!({
                "device_list": list, "signature": signature, "counter": 2,
                "vault_key_epoch": 0, "active_devices": [a.first.id],
                "revoked_devices": [d.id], "current_auth_key": password_keys(PASSWORD).0
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    refused("removed", &d, d.seed, StatusCode::FORBIDDEN).await;

    assert_eq!(r.info(&a.first).await["version"], 0);
    assert!(code_works(&r, &a, &OLD_CODE).await);
}

/// What the old code gave ends with it: a waiting device can't admit itself any more, and an
/// approved one can't set a password without the current one.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_new_code_ends_what_the_old_one_gave() {
    let r = relay().await;
    let a = sign_up(&r).await;
    let d = approved_device(&r, &a).await;
    let (id, seed, key) = new_device();
    let (_, v) = recover(&r, &a, &OLD_CODE, id, seed).await;
    let waiting = tokens(id, seed, &v);
    let (_, v) = recover(&r, &a, &OLD_CODE, d.id, d.seed).await;
    let waived = tokens(d.id, d.seed, &v);

    let (status, v) = r
        .replace(&a.first, &request(&a, &a.first, &NEW_CODE, 1))
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");

    let (list, signature) = signed_list(
        2,
        &[
            (a.first.id, public(&a.first)),
            (d.id, public(&d)),
            (id, key),
        ],
    );
    let (status, _) = r
        .send(
            "PUT",
            "/devices/roster",
            Some(&waiting.token),
            json!({
                "device_list": list, "signature": signature, "counter": 2,
                "vault_key_epoch": 0, "active_devices": [a.first.id, d.id, id]
            }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the recovery grant");
    let (status, _) = r
        .send(
            "PUT",
            "/auth/password",
            Some(&waived.token),
            json!({
                "auth_key": password_keys("another").0,
                "wrapped_vault_key_password": B64.encode([1u8; 105])
            }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "the password waiver");
}

/// A recovery that checked the old code just before the replacement, and gets its turn just
/// after it, is refused.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_recovery_overtaken_by_a_new_code_is_refused() {
    let r = relay().await;
    let a = sign_up(&r).await;
    let mut held = r.pool.begin().await.unwrap();
    let pid = hold_user(&mut held, &a).await;
    let overtaken = recover(&r, &a, &OLD_CODE, a.first.id, a.first.seed);
    let replacement = async {
        wait_for_queue(&r.pool, pid, 1).await;
        // What the replacement writes, in the transaction the recovery waits for.
        let (key, auth) = kdf::recovery_split(&NEW_CODE);
        sqlx::query(
            "UPDATE users SET recovery_verifier = $2, recovery_salt = $3, \
                    wrapped_vault_key_recovery = $4, recovery_version = 1 WHERE email = $1",
        )
        .bind(&a.email)
        .bind(kdf::server_verifier(&auth, &[9; 16]).unwrap().as_slice())
        .bind([9u8; 16].as_slice())
        .bind(wrap(&key, &VAULT_KEY, REC))
        .execute(&mut *held)
        .await
        .unwrap();
        held.commit().await.unwrap();
    };
    let ((status, v), ()) = tokio::join!(overtaken, replacement);
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{v}");
    assert!(code_works(&r, &a, &NEW_CODE).await);
}

/// A request for another vault key, or one that is cut short, changes nothing.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn another_epoch_and_malformed_requests_change_nothing() {
    let r = relay().await;
    let a = sign_up(&r).await;
    let (status, v) = r
        .replace(&a.first, &request_at(&a, &a.first, &NEW_CODE, 1, 1))
        .await;
    assert_eq!(
        (status, code(&v)),
        (StatusCode::CONFLICT, "key_epoch_stale")
    );
    for (field, value) in [
        ("wrapped_vault_key_recovery", json!(B64.encode([1u8; 104]))),
        ("recovery_auth_key", json!(B64.encode([1u8; 20]))),
        ("proof", json!(B64.encode([1u8; 63]))),
        ("proof", json!("not base64!")),
        ("version", json!(u64::MAX)),
    ] {
        let mut body = request(&a, &a.first, &NEW_CODE, 1);
        body[field] = value;
        let (status, v) = r.replace(&a.first, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {v}");
    }
    assert_eq!(r.info(&a.first).await["version"], 0);
    assert!(code_works(&r, &a, &OLD_CODE).await);
}

/// §16.6: the password check returns the wrap for the right password only, and a wrong one is
/// told apart from a token that isn't valid.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_password_check_answers_only_the_right_password() {
    let r = relay().await;
    let a = sign_up(&r).await;
    let check = |password: &str, token: &str| {
        let body = json!({ "auth_key": password_keys(password).0 });
        let (r, token) = (&r, token.to_string());
        async move {
            r.send("POST", "/auth/password/check", Some(&token), body)
                .await
        }
    };
    let (status, v) = check(PASSWORD, &a.first.token).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let master = password_keys(PASSWORD).1;
    assert_eq!(
        open(&master, &v["wrapped_vault_key_password"], PW),
        VAULT_KEY
    );
    let (status, v) = check("wrong", &a.first.token).await;
    assert_eq!(
        (status, code(&v)),
        (StatusCode::FORBIDDEN, "wrong_password")
    );
    assert_eq!(v.get("wrapped_vault_key_password"), None);
    let (status, _) = check(PASSWORD, "not a token").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// The relay keeps no readable form of the code, or of what the app derives from it, in the
/// account row, its answers or its log.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_code_is_nowhere_in_the_row_the_answers_or_the_log() {
    read_log();
    let r = relay().await;
    let a = sign_up(&r).await;
    let new_code: [u8; 20] = *b"0123456789abcdefghij";
    let body = request(&a, &a.first, &new_code, 1);
    let mut said = String::new();
    // Accepted, repeated, too late, and refused for its proof.
    let mut forged = body.clone();
    forged["version"] = json!(2);
    for b in [&body, &body, &request(&a, &a.first, &OLD_CODE, 1), &forged] {
        said += &r.replace(&a.first, b).await.1.to_string();
    }
    let (row,): (String,) =
        sqlx::query_as("SELECT row_to_json(u)::text FROM users u WHERE email = $1")
            .bind(&a.email)
            .fetch_one(&r.pool)
            .await
            .unwrap();
    let log = LOG.lock().unwrap().clone();
    let log = String::from_utf8_lossy(&log);
    assert!(log.contains("recovery code replaced"), "the log is read");
    let (key, auth) = kdf::recovery_split(&new_code);
    for secret in [&new_code[..], &key, &auth, &VAULT_KEY] {
        for form in [
            hex(secret),
            B64.encode(secret),
            String::from_utf8_lossy(secret).into_owned(),
        ] {
            assert!(!said.contains(&form), "in an answer");
            assert!(!row.contains(&form), "in the row");
            assert!(!log.contains(&form), "in the log");
        }
    }
    let wrapped = body["wrapped_vault_key_recovery"].as_str().unwrap();
    assert!(
        !said.contains(wrapped) && !log.contains(wrapped),
        "the wrap"
    );
}

// -------------------------------------------------------------------- helpers

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());

struct LogWriter;

impl std::io::Write for LogWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        LOG.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Collects every log line of this test binary, at the most detailed level.
fn read_log() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(|| LogWriter)
            .init();
    });
}

/// Lock the account's user row, as a replacement does. Returns the backend that holds it.
async fn hold_user(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, a: &Account) -> i32 {
    sqlx::query("SELECT 1 FROM users WHERE email = $1 FOR UPDATE")
        .bind(&a.email)
        .execute(&mut **tx)
        .await
        .unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut **tx)
        .await
        .unwrap();
    pid
}

/// Wait until `n` sessions are queued, directly or behind one another, on `holder`.
async fn wait_for_queue(pool: &PgPool, holder: i32, n: i64) {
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
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never saw {n} sessions queued");
}
