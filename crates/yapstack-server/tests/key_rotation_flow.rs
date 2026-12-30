// SPDX-License-Identifier: AGPL-3.0-only
//! Changing the vault key (CRYPTO_SPEC §16.6) against a LIVE Postgres, as the non-owner serving
//! role, with the real client cryptography. `#[ignore]`-gated like the other relay integration
//! suites. Run with
//!
//! ```text
//! DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/yapstack_test \
//!   cargo test -p yapstack-server --test key_rotation_flow -- --ignored
//! ```

use std::sync::{Mutex, Once, OnceLock};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;
use yapstack_common::sync::{KEY_EPOCH_HEADER, SYNC_CAPABILITY_HEADER};
use yapstack_crypto::aead::lp;
use yapstack_crypto::roster::{self, RosterDeviceEntry, SignedRoster};
use yapstack_crypto::rotation::{
    open_vault_key_for_list, seal_envelope, seal_vault_key, AccountKeys, Adopted, DeviceEnvelope,
    Keyring, ReceivedEnvelope, Receiver, Recipient, RotateClaim, VaultWrap, ENVELOPE_BYTES,
    MAX_WRAPPED_KEYRING_BYTES, WRAP_BYTES,
};
use yapstack_crypto::{kdf, sign};
use yapstack_server::sse::StreamEvent;
use yapstack_server::sync::capability::{self, FloorLock};
use yapstack_server::sync::pull;
use yapstack_server::{build_router, db, AppState, Config};

const SALT: [u8; 16] = [0x22; 16];
const PASSWORD: &str = "correct horse battery staple";
const ALPHA_15: Option<&str> = None;
const LEVEL_2: Option<&str> = Some("2");

/// The vault key and the recovery code of each epoch in these tests.
fn key_at(epoch: u32) -> [u8; 32] {
    Sha256::digest(format!("vault key {epoch}")).into()
}

fn code_at(epoch: u32) -> [u8; 20] {
    Sha256::digest(format!("recovery code {epoch}"))[..20]
        .try_into()
        .unwrap()
}

// ----------------------------------------------------------------- the relay

struct Relay {
    app: Router,
    st: AppState,
    /// Bypasses row-level security, for the test's own questions and its held locks.
    owner: PgPool,
}

type Answer = (StatusCode, Value);

fn code(a: &Answer) -> (u16, &str) {
    (a.0.as_u16(), a.1["code"].as_str().unwrap_or_default())
}

async fn relay() -> Relay {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL for --ignored tests");
    let owner = db::connect(&url).await.unwrap();
    db::migrate(&owner).await.unwrap();
    let pool = db::connect(&format!("{url}?options=-c%20role%3Dyapstack_app"))
        .await
        .unwrap();
    let cfg = Config::from_toml_str(&format!(
        "database_url = \"{url}\"\njwt_secret = \"test-secret\"\nserver_pepper = \"test-pepper\"\n\
         [ratelimit]\nlogin_per_minute = 1000\npush_per_minute = 1000\n"
    ))
    .unwrap();
    let st = AppState::new(pool, cfg);
    Relay {
        app: build_router(st.clone()),
        st,
        owner,
    }
}

impl Relay {
    async fn call(
        &self,
        method: &str,
        path: &str,
        token: &str,
        headers: &[(&str, Option<&str>)],
        body: &Value,
    ) -> Answer {
        let mut b = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json");
        if !token.is_empty() {
            b = b.header("authorization", format!("Bearer {token}"));
        }
        for (name, value) in headers {
            if let Some(v) = value {
                b = b.header(*name, *v);
            }
        }
        let body = if body.is_null() {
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

    async fn pull(&self, d: &Device, level: Option<&str>) -> Answer {
        let headers = [(SYNC_CAPABILITY_HEADER, level)];
        self.call(
            "GET",
            "/sync/pull?since=0",
            &d.token,
            &headers,
            &Value::Null,
        )
        .await
    }

    async fn push(&self, d: &Device, seq: i64, epoch: Option<&str>) -> Answer {
        let body = json!({ "changes": [{
            "client_id": d.id, "client_seq": seq, "ciphertext": B64.encode(b"opaque"),
            "schema_version": 22, "engine_version": 16003
        }]});
        let headers = [(KEY_EPOCH_HEADER, epoch)];
        self.call("POST", "/sync/push", &d.token, &headers, &body)
            .await
    }

    async fn keys(&self, d: &Device, after: u32) -> Answer {
        let path = format!("/account/keys?after={after}");
        self.call("GET", &path, &d.token, &[], &Value::Null).await
    }

    async fn rotate(&self, d: &Device, body: &Value) -> Answer {
        self.rotate_at(d, LEVEL_2, body).await
    }

    async fn rotate_at(&self, d: &Device, level: Option<&str>, body: &Value) -> Answer {
        let headers = [(SYNC_CAPABILITY_HEADER, level)];
        self.call("POST", "/account/rotate", &d.token, &headers, body)
            .await
    }

    async fn renews(&self, d: &Device) -> bool {
        let body = json!({ "refresh_token": d.refresh });
        self.call("POST", "/auth/refresh", "", &[], &body).await.0 == StatusCode::OK
    }

    /// Every row of the account that a rotation or a device list may change, as text.
    async fn rows(&self, a: &Account) -> Vec<String> {
        let mut all = Vec::new();
        for table in [
            "device_roster",
            "tenant_sync_capability",
            "vault_key_envelopes",
            "refresh_tokens",
            "devices",
            "pair_permissions",
        ] {
            let rows: Vec<String> = sqlx::query_scalar(&format!(
                "SELECT row_to_json(t)::text FROM {table} t WHERE workspace_id = $1 ORDER BY 1"
            ))
            .bind(a.tenant)
            .fetch_all(&self.owner)
            .await
            .unwrap();
            all.extend(rows.into_iter().map(|r| format!("{table} {r}")));
        }
        let user: String =
            sqlx::query_scalar("SELECT row_to_json(u)::text FROM users u WHERE email = $1")
                .bind(&a.email)
                .fetch_one(&self.owner)
                .await
                .unwrap();
        all.push(user);
        all
    }

    async fn floor(&self, a: &Account) -> i32 {
        sqlx::query_scalar(
            "SELECT coalesce(max(required_sync_capability), 0) FROM tenant_sync_capability \
             WHERE workspace_id = $1",
        )
        .bind(a.tenant)
        .fetch_one(&self.owner)
        .await
        .unwrap()
    }

    async fn status(&self, d: &Device) -> Option<String> {
        sqlx::query_scalar("SELECT status FROM devices WHERE client_id = $1")
            .bind(d.id)
            .fetch_optional(&self.owner)
            .await
            .unwrap()
    }
}

// ---------------------------------------------------------------- the client

struct Device {
    id: Uuid,
    seed: [u8; 32],
    platform: &'static str,
    token: String,
    refresh: String,
}

impl Device {
    fn new(platform: &'static str) -> Self {
        let id = Uuid::new_v4();
        Self {
            id,
            seed: Sha256::digest(id.as_bytes()).into(),
            platform,
            token: String::new(),
            refresh: String::new(),
        }
    }

    fn public(&self) -> [u8; 32] {
        SigningKey::from_bytes(&self.seed)
            .verifying_key()
            .to_bytes()
    }

    fn sign(&self, message: &[&[u8]]) -> [u8; 64] {
        SigningKey::from_bytes(&self.seed)
            .sign(&lp(message))
            .to_bytes()
    }

    fn entry(&self) -> RosterDeviceEntry {
        RosterDeviceEntry {
            client_id: self.id,
            ed25519_pub: B64.encode(self.public()),
            label: "device".into(),
            added_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    fn signed_in(&mut self, v: &Value) {
        self.token = v["access_token"].as_str().unwrap().into();
        self.refresh = v["refresh_token"].as_str().unwrap().into();
    }
}

struct Account {
    email: String,
    tenant: Uuid,
}

fn password_keys() -> (String, [u8; 32]) {
    static KEYS: OnceLock<(String, [u8; 32])> = OnceLock::new();
    KEYS.get_or_init(|| {
        let stretched = kdf::client_stretch(PASSWORD.as_bytes(), &SALT).unwrap();
        let (auth, master) = kdf::split_keys(&stretched);
        (B64.encode(auth), master.try_into().unwrap())
    })
    .clone()
}

fn wraps(tenant: Uuid, epoch: u32) -> [[u8; WRAP_BYTES]; 2] {
    let recovery = kdf::recovery_split(&code_at(epoch)).0;
    [
        (VaultWrap::Password, password_keys().1),
        (VaultWrap::Recovery, recovery),
    ]
    .map(|(kind, root)| {
        seal_vault_key(kind, &root, &key_at(epoch), tenant.as_bytes(), epoch).unwrap()
    })
}

fn signed(list: &SignedRoster) -> [u8; 64] {
    sign::sign_roster(
        &key_at(list.vault_key_epoch),
        &roster::canonical_bytes(list).unwrap(),
    )
}

fn list(a: &Account, epoch: u32, counter: u64, devices: &[&Device]) -> SignedRoster {
    SignedRoster {
        version: 1,
        tenant_id: a.tenant,
        vault_key_epoch: epoch,
        counter,
        devices: devices.iter().map(|d| d.entry()).collect(),
    }
}

/// Signs up as alpha.15 does.
async fn sign_up_on(r: &Relay, platform: &'static str) -> (Account, Device) {
    let mut d = Device::new(platform);
    let mut a = Account {
        email: format!("rotate-{}@example.com", Uuid::new_v4()),
        tenant: Uuid::nil(),
    };
    let first = list(&a, 0, 0, &[&d]);
    let [password, recovery] = wraps(a.tenant, 0).map(|w| B64.encode(w));
    let body = json!({
        "email": a.email, "auth_key": password_keys().0, "salt_enc": B64.encode(SALT),
        "recovery_auth_key": B64.encode(kdf::recovery_split(&code_at(0)).1),
        "wrapped_vault_key_password": password, "wrapped_vault_key_recovery": recovery,
        "device_list": {
            "device_list": first, "signature": B64.encode(signed(&first)), "counter": 0,
            "vault_key_epoch": 0, "client_id": d.id, "ed25519_pub": B64.encode(d.public()),
            "label": "device", "platform": platform
        }
    });
    let (status, v) = r.call("POST", "/auth/signup", "", &[], &body).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    d.signed_in(&v);
    a.tenant = v["tenant_id"].as_str().unwrap().parse().unwrap();
    (a, d)
}

async fn sign_up(r: &Relay) -> (Account, Device) {
    sign_up_on(r, "macos").await
}

/// The device fields of a sign-in, with the proof of the device's key (A10).
async fn identity(r: &Relay, a: &Account, d: &Device) -> Value {
    let begin = json!({ "email": a.email });
    let (_, begun) = r.call("POST", "/auth/login/begin", "", &[], &begin).await;
    let nonce = B64.decode(begun["nonce"].as_str().unwrap()).unwrap();
    let message = sign::login_pop_message(&nonce, d.id.as_bytes(), &d.public(), &a.email);
    json!({
        "email": a.email, "client_id": d.id, "ed25519_pub": B64.encode(d.public()),
        "nonce": begun["nonce"], "proof": B64.encode(sign::sign_login_pop(&d.seed, &message)),
        "label": "device", "platform": d.platform,
    })
}

async fn sign_in(r: &Relay, a: &Account, d: &Device, level: Option<&str>) -> Answer {
    let mut body = identity(r, a, d).await;
    body["auth_key"] = json!(password_keys().0);
    let headers = [(SYNC_CAPABILITY_HEADER, level)];
    r.call("POST", "/auth/login/finish", "", &headers, &body)
        .await
}

async fn recover(r: &Relay, a: &Account, d: &Device, epoch: u32, level: Option<&str>) -> Answer {
    let mut body = identity(r, a, d).await;
    body["recovery_auth_key"] = json!(B64.encode(kdf::recovery_split(&code_at(epoch)).1));
    let headers = [(SYNC_CAPABILITY_HEADER, level)];
    r.call("POST", "/auth/recover", "", &headers, &body).await
}

/// A device that signed in and waits.
async fn waiting(r: &Relay, a: &Account, platform: &'static str) -> Device {
    let mut d = Device::new(platform);
    let (status, v) = sign_in(r, a, &d, LEVEL_2).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    d.signed_in(&v);
    d
}

fn upload(l: &SignedRoster) -> Value {
    json!({
        "device_list": l, "signature": B64.encode(signed(l)), "counter": l.counter,
        "vault_key_epoch": l.vault_key_epoch,
        "active_devices": l.devices.iter().map(|d| d.client_id).collect::<Vec<_>>(),
    })
}

/// `by` makes `list` the account's.
async fn put(r: &Relay, by: &Device, level: Option<&str>, body: &Value) -> Answer {
    let headers = [(SYNC_CAPABILITY_HEADER, level)];
    r.call("PUT", "/devices/roster", &by.token, &headers, body)
        .await
}

async fn remove(r: &Relay, a: &Account, by: &Device, counter: u64, gone: &Device) {
    let mut body = upload(&list(a, 0, counter, &[by]));
    body["revoked_devices"] = json!([gone.id]);
    body["current_auth_key"] = json!(password_keys().0);
    let (status, v) = put(r, by, LEVEL_2, &body).await;
    assert_eq!(status, StatusCode::OK, "{v}");
}

/// An account with two approved devices, at counter 1. Neither has pulled yet.
async fn two_devices(r: &Relay) -> (Account, Device, Device) {
    let (a, first) = sign_up(r).await;
    let second = waiting(r, &a, "windows").await;
    let (status, v) = put(
        r,
        &first,
        ALPHA_15,
        &upload(&list(&a, 0, 1, &[&first, &second])),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    (a, first, second)
}

/// A rotation before it is signed, so that a test can change any part of it.
#[derive(Clone)]
struct Rotation {
    tenant: Uuid,
    by: Uuid,
    seed: [u8; 32],
    from_epoch: u32,
    list: SignedRoster,
    wraps: [[u8; WRAP_BYTES]; 2],
    recovery_auth_key: Vec<u8>,
    keyring: Vec<u8>,
    envelopes: Vec<DeviceEnvelope>,
}

/// An honest one: `by` takes `devices` from `from_epoch` to the next.
fn rotation(
    a: &Account,
    by: &Device,
    from_epoch: u32,
    counter: u64,
    devices: &[&Device],
) -> Rotation {
    let to_epoch = from_epoch + 1;
    let mut earlier = Keyring::new();
    for epoch in 0..=from_epoch {
        earlier.add(epoch, &key_at(epoch));
    }
    let mut envelopes: Vec<DeviceEnvelope> = devices
        .iter()
        .map(|d| DeviceEnvelope {
            client_id: d.id.into_bytes(),
            envelope: seal_envelope(
                a.tenant.as_bytes(),
                from_epoch,
                &key_at(from_epoch),
                &key_at(to_epoch),
                &Recipient {
                    client_id: d.id.as_bytes(),
                    public_key: &d.public(),
                },
            )
            .unwrap(),
        })
        .collect();
    envelopes.sort_by_key(|e| e.client_id);
    Rotation {
        tenant: a.tenant,
        by: by.id,
        seed: by.seed,
        from_epoch,
        list: list(a, to_epoch, counter, devices),
        wraps: wraps(a.tenant, to_epoch),
        recovery_auth_key: kdf::recovery_split(&code_at(to_epoch)).1.to_vec(),
        keyring: earlier
            .seal(&key_at(to_epoch), a.tenant.as_bytes(), to_epoch)
            .unwrap(),
        envelopes,
    }
}

impl Rotation {
    fn body(&self) -> Value {
        let signature = signed(&self.list);
        // Out of order there is nothing to sign, and any 64 bytes will do.
        let proof = RotateClaim {
            tenant_id: self.tenant.as_bytes(),
            client_id: self.by.as_bytes(),
            from_epoch: self.from_epoch,
            list_signature: &signature,
            wrapped_vault_key_password: &self.wraps[0],
            wrapped_vault_key_recovery: &self.wraps[1],
            recovery_auth_key: &self.recovery_auth_key,
            wrapped_keyring: &self.keyring,
            envelopes: &self.envelopes,
        }
        .sign(&self.seed)
        .unwrap_or([1; 64]);
        json!({
            "from_epoch": self.from_epoch, "device_list": self.list,
            "signature": B64.encode(signature), "current_auth_key": password_keys().0,
            "wrapped_vault_key_password": B64.encode(self.wraps[0]),
            "wrapped_vault_key_recovery": B64.encode(self.wraps[1]),
            "recovery_auth_key": B64.encode(&self.recovery_auth_key),
            "wrapped_keyring": B64.encode(&self.keyring),
            "envelopes": self.envelopes.iter().map(|e| json!({
                "client_id": Uuid::from_bytes(e.client_id), "envelope": B64.encode(e.envelope)
            })).collect::<Vec<_>>(),
            "proof": B64.encode(proof),
        })
    }

    fn with(&self, change: impl FnOnce(&mut Self)) -> Value {
        let mut other = self.clone();
        change(&mut other);
        other.body()
    }
}

fn bytes(v: &Value) -> Vec<u8> {
    B64.decode(v.as_str().unwrap()).unwrap()
}

fn list_in(v: &Value) -> (SignedRoster, [u8; 64]) {
    (
        serde_json::from_value(v["device_list"].clone()).unwrap(),
        bytes(&v["signature"]).try_into().unwrap(),
    )
}

/// §16.5 on what `GET /account/keys` said, by a device that holds the key of `epoch`.
fn adopt(a: &Account, d: &Device, epoch: u32, list_counter: u64, v: &Value) -> Adopted {
    let (list, signature) = list_in(v);
    let opened: Vec<(u32, u32, Vec<u8>)> = v["envelopes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let number = |field: &str| u32::try_from(e[field].as_u64().unwrap()).unwrap();
            (
                number("from_epoch"),
                number("to_epoch"),
                bytes(&e["envelope"]),
            )
        })
        .collect();
    let envelopes: Vec<ReceivedEnvelope<'_>> = opened
        .iter()
        .map(|(from_epoch, to_epoch, envelope)| ReceivedEnvelope {
            from_epoch: *from_epoch,
            to_epoch: *to_epoch,
            envelope,
        })
        .collect();
    Receiver {
        tenant_id: a.tenant.as_bytes(),
        client_id: d.id.as_bytes(),
        device_seed: &d.seed,
        epoch,
        vault_key: &key_at(epoch),
        keyring: &Keyring::new(),
        list_counter,
        removed_devices: &[],
    }
    .adopt(&AccountKeys {
        vault_key_epoch: u32::try_from(v["vault_key_epoch"].as_u64().unwrap()).unwrap(),
        list: &list,
        list_signature: &signature,
        wrapped_keyring: &bytes(&v["wrapped_keyring"]),
        envelopes: &envelopes,
    })
    .unwrap()
}

/// A sign-in answer that belongs together: the wrap opens for the list it came with, and the
/// keyring under the key inside. Returns the epoch.
fn opens(a: &Account, v: &Value) -> u32 {
    let (list, signature) = list_in(v);
    let wrap = bytes(&v["wrapped_vault_key_password"]);
    let key = open_vault_key_for_list(
        VaultWrap::Password,
        &password_keys().1,
        &wrap,
        a.tenant.as_bytes(),
        &list,
        &signature,
    )
    .expect("the wrap belongs to the list");
    if list.vault_key_epoch == 0 {
        assert_eq!(v.get("wrapped_keyring"), None, "absent at epoch 0");
    } else {
        let sealed = bytes(&v["wrapped_keyring"]);
        Keyring::open(&key, &sealed, a.tenant.as_bytes(), list.vault_key_epoch)
            .expect("and so does the keyring");
    }
    list.vault_key_epoch
}

// ------------------------------------------------------------------ the tests

/// One key change from start to end: what changes, what stays, and that every kind of device
/// gets the new key from what the relay serves.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_rotation_replaces_the_key_for_every_device_that_stays() {
    let r = relay().await;
    let (_, offered) = r.call("GET", "/sync/info", "", &[], &Value::Null).await;
    assert_eq!(offered["key_rotation"], 1);
    let (a, first, second) = two_devices(&r).await;
    let waits = waiting(&r, &a, "macos").await;
    let no_device = {
        let body = json!({ "email": a.email, "auth_key": password_keys().0 });
        let (_, v) = r.call("POST", "/auth/login/finish", "", &[], &body).await;
        let mut d = Device::new("macos");
        d.signed_in(&v);
        d
    };
    assert_eq!(opens(&a, &sign_in(&r, &a, &second, ALPHA_15).await.1), 0);
    let before = r.keys(&second, 0).await.1;
    assert_eq!(before["vault_key_epoch"], 0);
    assert_eq!(before["envelopes"], json!([]));
    assert_eq!(before.get("wrapped_keyring"), None);
    // What the old code gave: `second` may set a password without the current one.
    let mut waived = Device::new("windows");
    (waived.id, waived.seed) = (second.id, second.seed);
    waived.signed_in(&recover(&r, &a, &second, 0, ALPHA_15).await.1);
    let grant = recover(&r, &a, &waits, 0, ALPHA_15).await.1;
    // After the recovery, which ends every pairing itself.
    let session = Uuid::new_v4().simple().to_string();
    let pairs = [("x-yapstack-pair-session", Some(session.as_str()))];
    let opened = r
        .call("POST", "/pair/session", &first.token, &pairs, &Value::Null)
        .await;
    assert_eq!(opened.0, StatusCode::OK, "{}", opened.1);
    assert_eq!(r.push(&first, 1, None).await.0, StatusCode::OK);
    for d in [&first, &second] {
        assert_eq!(r.pull(d, LEVEL_2).await.0, StatusCode::OK);
    }

    let mut wakes = r.st.sse.subscribe(a.tenant);
    let said = r
        .rotate(
            &first,
            &rotation(&a, &first, 0, 2, &[&first, &second]).body(),
        )
        .await;
    assert_eq!(said.0, StatusCode::OK, "{}", said.1);
    assert_eq!(
        said.1,
        json!({ "vault_key_epoch": 1, "recovery_version": 1 })
    );
    assert_eq!(wakes.try_recv().unwrap(), StreamEvent::Changeset(1));
    assert_eq!(r.floor(&a).await, 2);

    // Both devices follow, each with its own envelope only.
    for d in [&first, &second] {
        let (status, v) = r.keys(d, 0).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        assert_eq!(v["envelopes"].as_array().unwrap().len(), 1);
        let adopted = adopt(&a, d, 0, 1, &v);
        assert_eq!((adopted.epoch, *adopted.vault_key), (1, key_at(1)));
        let earlier: Vec<_> = adopted.keyring.newest_first().collect();
        assert_eq!(earlier, [(0, &key_at(0))]);
        assert_eq!(r.keys(d, 1).await.1["envelopes"], json!([]));
        assert!(r.renews(d).await, "a device that stays keeps its sign-in");
    }
    // The other sign-ins ended, and what the old code gave with them.
    assert!(!r.renews(&waits).await, "waiting");
    assert!(!r.renews(&no_device).await, "without a device");
    let mut armed = Device::new("macos");
    (armed.id, armed.seed) = (waits.id, waits.seed);
    armed.signed_in(&grant);
    let itself = upload(&list(&a, 1, 3, &[&first, &second, &armed]));
    assert_eq!(
        code(&put(&r, &armed, LEVEL_2, &itself).await),
        (403, "forbidden"),
        "the recovery grant"
    );
    let change = json!({
        "auth_key": password_keys().0, "vault_key_epoch": 1,
        "wrapped_vault_key_password": B64.encode(wraps(a.tenant, 1)[0])
    });
    let said = r
        .call("PUT", "/auth/password", &waived.token, &[], &change)
        .await;
    assert_eq!(code(&said), (401, "unauthorized"), "the password waiver");
    let (permissions,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM pair_permissions WHERE workspace_id = $1")
            .bind(a.tenant)
            .fetch_one(&r.owner)
            .await
            .unwrap();
    assert_eq!(permissions, 0);

    // A sign-in gets the new key and the keyring, also one that waits for approval.
    for d in [&second, &waits] {
        let (status, v) = sign_in(&r, &a, d, LEVEL_2).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        assert_eq!(opens(&a, &v), 1);
    }
    // KC13: the old code stopped. The new one works, and hasn't been confirmed yet.
    let old = recover(&r, &a, &second, 0, LEVEL_2).await;
    assert_eq!(code(&old), (401, "unauthorized"));
    let (status, v) = recover(&r, &a, &second, 1, LEVEL_2).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let (now, signature) = list_in(&v);
    let key = open_vault_key_for_list(
        VaultWrap::Recovery,
        &kdf::recovery_split(&code_at(1)).0,
        &bytes(&v["wrapped_vault_key_recovery"]),
        a.tenant.as_bytes(),
        &now,
        &signature,
    )
    .unwrap();
    assert_eq!(*key, key_at(1));
    let sealed = bytes(&v["wrapped_keyring"]);
    assert!(Keyring::open(&key, &sealed, a.tenant.as_bytes(), 1).is_ok());

    let info = || async {
        r.call(
            "GET",
            "/auth/recovery-code",
            &second.token,
            &[],
            &Value::Null,
        )
        .await
        .1
    };
    let unsaved = info().await;
    assert_eq!(
        (&unsaved["version"], &unsaved["saved"]),
        (&json!(1), &json!(false))
    );
    assert_eq!(unsaved["changed_by"], json!(first.id));
    assert!(unsaved["changed_at"].is_string());
    let confirm = |version: u64| {
        let (r, token) = (&r, first.token.clone());
        async move {
            let body = json!({ "version": version });
            r.call("POST", "/auth/recovery-code/saved", &token, &[], &body)
                .await
        }
    };
    for version in [0, 2] {
        assert_eq!(
            code(&confirm(version).await),
            (409, "recovery_code_changed")
        );
        assert_eq!(info().await, unsaved);
    }
    for _ in 0..2 {
        let (status, v) = confirm(1).await;
        assert_eq!((status, &v["saved"]), (StatusCode::OK, &json!(true)));
        assert_eq!(info().await, v);
    }
}

/// A device that missed several key changes follows all of them, and one that knows some of
/// them gets the rest. The paired device's sign-in carries the keyring too.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_device_that_missed_several_rotations_follows_them_all() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    for epoch in 0..3 {
        let next = rotation(&a, &first, epoch, u64::from(epoch) + 2, &[&first, &second]);
        let said = r.rotate(&first, &next.body()).await;
        assert_eq!(said.0, StatusCode::OK, "{}", said.1);
    }
    for (holds, missed) in [(0, 3), (1, 2), (2, 1), (3, 0)] {
        let (_, v) = r.keys(&second, holds).await;
        assert_eq!(v["envelopes"].as_array().unwrap().len(), missed);
        if missed > 0 {
            let adopted = adopt(&a, &second, holds, 1, &v);
            assert_eq!((adopted.epoch, *adopted.vault_key), (3, key_at(3)));
        }
    }

    let mut paired = Device::new("macos");
    let (status, v, session, handshake) =
        pair(&r, &a, &first, &paired, LEVEL_2, 3, 5, &[&second]).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let proof = paired.sign(&[
        b"yapstack.pair.signin.v1",
        &session,
        &handshake,
        a.tenant.as_bytes(),
        paired.id.as_bytes(),
    ]);
    let body = json!({
        "email": a.email, "session_id": hex(&session), "client_id": paired.id,
        "proof": B64.encode(proof)
    });
    let (status, v) = r.call("POST", "/auth/pair/finish", "", &[], &body).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let sealed = bytes(&v["wrapped_keyring"]);
    assert!(Keyring::open(&key_at(3), &sealed, a.tenant.as_bytes(), 3).is_ok());
    paired.signed_in(&v);
    assert_eq!(r.keys(&paired, 0).await.1["envelopes"], json!([]));
}

/// KC5 and KC6: a request that breaks any one rule is refused with its own answer and changes
/// nothing. The honest one then succeeds, so nothing else was wrong with the others.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_rotation_that_breaks_a_rule_changes_nothing() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let stranger = Device::new("macos");
    let honest = rotation(&a, &first, 0, 2, &[&first, &second]);
    let other = rotation(&a, &first, 0, 2, &[&first, &second]);
    let raw = |field: &str, value: Value| {
        let mut body = honest.body();
        body[field] = value;
        body
    };
    let with_stranger = rotation(&a, &first, 0, 2, &[&first, &second, &stranger]);
    let without_second = rotation(&a, &first, 0, 2, &[&first]);
    let too_long = (MAX_WRAPPED_KEYRING_BYTES - 73).next_multiple_of(36) + 73;

    let conflict = (409, "rotation_conflict");
    let bad = (400, "bad_request");
    let forbidden = (403, "forbidden");
    let cases: Vec<(&str, Value, (u16, &str))> = vec![
        ("a later epoch", honest.with(|b| b.from_epoch = 1), conflict),
        (
            "the same counter",
            honest.with(|b| b.list.counter = 1),
            conflict,
        ),
        (
            "a skipped counter",
            honest.with(|b| b.list.counter = 3),
            conflict,
        ),
        (
            "another password",
            raw("current_auth_key", json!(B64.encode([9; 32]))),
            (403, "wrong_password"),
        ),
        (
            "a list for a later epoch",
            honest.with(|b| b.list.vault_key_epoch = 2),
            bad,
        ),
        (
            "a list for the old epoch",
            honest.with(|b| b.list.vault_key_epoch = 0),
            bad,
        ),
        ("a device more", with_stranger.body(), bad),
        ("a device less", without_second.body(), bad),
        (
            "another key for a device",
            honest.with(|b| b.list.devices[1].ed25519_pub = B64.encode(stranger.public())),
            bad,
        ),
        (
            "another id for a device",
            honest.with(|b| b.list.devices[1].client_id = stranger.id),
            bad,
        ),
        (
            "a device twice",
            honest.with(|b| b.list.devices[1] = b.list.devices[0].clone()),
            bad,
        ),
        (
            "a device renamed",
            honest.with(|b| b.list.devices[1].label = "mine".into()),
            bad,
        ),
        (
            "an envelope less",
            honest.with(|b| b.envelopes.truncate(1)),
            bad,
        ),
        (
            "an envelope more",
            honest.with(|b| b.envelopes = with_stranger.envelopes.clone()),
            bad,
        ),
        (
            "an envelope for another device",
            honest.with(|b| b.envelopes[1].client_id = stranger.id.into_bytes()),
            bad,
        ),
        (
            "envelopes out of order",
            honest.with(|b| b.envelopes.reverse()),
            bad,
        ),
        (
            "a keyring that is too long",
            honest.with(|b| b.keyring = vec![1; too_long]),
            bad,
        ),
        (
            "a keyring without a key",
            honest.with(|b| b.keyring.truncate(73)),
            bad,
        ),
        (
            "a keyring that is cut short",
            honest.with(|b| b.keyring.truncate(80)),
            bad,
        ),
        (
            "a short recovery key",
            honest.with(|b| b.recovery_auth_key.truncate(31)),
            bad,
        ),
        (
            "a short wrap",
            raw("wrapped_vault_key_password", json!(B64.encode([1; 104]))),
            bad,
        ),
        (
            "a short recovery wrap",
            raw("wrapped_vault_key_recovery", json!(B64.encode([1; 104]))),
            bad,
        ),
        ("no signature", raw("signature", json!("")), bad),
        ("no proof", raw("proof", json!("")), bad),
        ("the last epoch", raw("from_epoch", json!(u32::MAX)), bad),
        // KC13: a stolen token without the device's key.
        (
            "another device's key",
            honest.with(|b| b.seed = second.seed),
            forbidden,
        ),
        // The proof covers every other field: each taken from another valid request.
        (
            "another list signature",
            raw("signature", json!(B64.encode([7; 64]))),
            forbidden,
        ),
        (
            "another password wrap",
            raw(
                "wrapped_vault_key_password",
                other.body()["wrapped_vault_key_password"].clone(),
            ),
            forbidden,
        ),
        (
            "another recovery wrap",
            raw(
                "wrapped_vault_key_recovery",
                other.body()["wrapped_vault_key_recovery"].clone(),
            ),
            forbidden,
        ),
        (
            "another recovery key",
            raw("recovery_auth_key", json!(B64.encode([7; 32]))),
            forbidden,
        ),
        (
            "another keyring",
            raw("wrapped_keyring", other.body()["wrapped_keyring"].clone()),
            forbidden,
        ),
        (
            "other envelopes",
            raw("envelopes", other.body()["envelopes"].clone()),
            forbidden,
        ),
        (
            "a proof for another account",
            honest.with(|b| b.tenant = Uuid::new_v4()),
            forbidden,
        ),
    ];
    let before = r.rows(&a).await;
    for (what, body, expected) in &cases {
        let said = r.rotate(&first, body).await;
        assert_eq!(code(&said), *expected, "{what}: {}", said.1);
        assert_eq!(r.rows(&a).await, before, "{what}");
    }

    // A device that the list names and the relay's index doesn't have as active.
    sqlx::query("UPDATE devices SET status = 'pending' WHERE client_id = $1")
        .bind(second.id)
        .execute(&r.owner)
        .await
        .unwrap();
    assert_eq!(code(&r.rotate(&first, &honest.body()).await), bad);
    sqlx::query("UPDATE devices SET status = 'active' WHERE client_id = $1")
        .bind(second.id)
        .execute(&r.owner)
        .await
        .unwrap();

    let said = r.rotate(&first, &honest.body()).await;
    assert_eq!(said.0, StatusCode::OK, "{}", said.1);
}

/// KC6: the database fails at any one of the writes, and the account is as it was.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_failure_at_any_write_undoes_the_rotation() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    waiting(&r, &a, "macos").await;
    assert_eq!(
        recover(&r, &a, &second, 0, ALPHA_15).await.0,
        StatusCode::OK
    );
    let session = Uuid::new_v4().simple().to_string();
    let pairs = [("x-yapstack-pair-session", Some(session.as_str()))];
    let opened = r
        .call("POST", "/pair/session", &first.token, &pairs, &Value::Null)
        .await;
    assert_eq!(opened.0, StatusCode::OK);
    r.pull(&first, LEVEL_2).await;

    let body = rotation(&a, &first, 0, 2, &[&first, &second]).body();
    let before = r.rows(&a).await;
    let name = format!("fail_{}", a.tenant.simple());
    let run = |sql: String| {
        let owner = r.owner.clone();
        async move { sqlx::query(&sql).execute(&owner).await.unwrap() }
    };
    run(format!(
        "CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'the disk is full'; END $$"
    ))
    .await;
    for (table, event, row) in [
        ("tenant_sync_capability", "UPDATE", "NEW.workspace_id"),
        ("device_roster", "UPDATE", "NEW.workspace_id"),
        ("users", "UPDATE", ""),
        ("vault_key_envelopes", "INSERT", "NEW.workspace_id"),
        ("refresh_tokens", "UPDATE", "NEW.workspace_id"),
        ("devices", "UPDATE", "NEW.workspace_id"),
        ("pair_permissions", "DELETE", "OLD.workspace_id"),
    ] {
        let when = if row.is_empty() {
            format!("NEW.email = '{}'", a.email)
        } else {
            format!("{row} = '{}'", a.tenant)
        };
        run(format!(
            "CREATE TRIGGER {name} BEFORE {event} ON {table} FOR EACH ROW WHEN ({when}) \
             EXECUTE FUNCTION {name}()"
        ))
        .await;
        let said = r.rotate(&first, &body).await;
        run(format!("DROP TRIGGER {name} ON {table}")).await;
        assert_eq!(code(&said), (500, "internal"), "{table}");
        assert_eq!(r.rows(&a).await, before, "{table}");
    }
    run(format!("DROP FUNCTION {name}()")).await;
    // KC7: the older apps go on as before.
    assert_eq!(r.push(&second, 1, None).await.0, StatusCode::OK);
    assert_eq!(r.pull(&second, Some("1")).await.0, StatusCode::OK);
    assert_eq!(r.pull(&second, LEVEL_2).await.0, StatusCode::OK);
    assert_eq!(r.rotate(&first, &body).await.0, StatusCode::OK);
}

/// KC6: two devices rotate at once. Whichever comes first wins whole, and the other is told.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn of_two_rotations_one_wins_in_either_order() {
    let r = relay().await;
    for first_wins in [true, false] {
        let (a, first, second) = two_devices(&r).await;
        let devices = [&first, &second];
        let bodies = devices.map(|d| rotation(&a, d, 0, 2, &devices).body());
        let order = if first_wins { [0, 1] } else { [1, 0] };
        let mut held = r.owner.begin().await.unwrap();
        let pid = hold_user(&mut held, &a).await;
        let (won, lost, ()) = tokio::join!(
            r.rotate(devices[order[0]], &bodies[order[0]]),
            async {
                wait_for_queue(&r.owner, pid, 1).await;
                r.rotate(devices[order[1]], &bodies[order[1]]).await
            },
            async {
                wait_for_queue(&r.owner, pid, 2).await;
                held.commit().await.unwrap();
            }
        );
        assert_eq!(won.0, StatusCode::OK, "{}", won.1);
        assert_eq!(code(&lost), (409, "rotation_conflict"));
        let sent = &bodies[order[0]];
        let (_, v) = r.keys(&second, 0).await;
        assert_eq!(v["wrapped_keyring"], sent["wrapped_keyring"]);
        assert_eq!(v["signature"], sent["signature"]);
        let mine = sent["envelopes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["client_id"] == json!(second.id))
            .unwrap();
        assert_eq!(v["envelopes"][0]["envelope"], mine["envelope"]);
        let (_, v) = sign_in(&r, &a, &second, LEVEL_2).await;
        assert_eq!(
            v["wrapped_vault_key_password"],
            sent["wrapped_vault_key_password"]
        );
    }
}

/// A device list and a rotation for the same counter: the first commit wins (§16.10).
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_rotation_and_a_device_list_exclude_each_other() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let new_key = rotation(&a, &first, 0, 2, &[&first, &second]).body();
    remove(&r, &a, &first, 2, &second).await;
    let said = r.rotate(&first, &new_key).await;
    assert_eq!(code(&said), (409, "rotation_conflict"));
    // With the counter right, but still with an envelope for the removed device (KC5).
    let stale = rotation(&a, &first, 0, 3, &[&first, &second]).body();
    assert_eq!(code(&r.rotate(&first, &stale).await), (400, "bad_request"));

    let (a, first, second) = two_devices(&r).await;
    let said = r
        .rotate(
            &first,
            &rotation(&a, &first, 0, 2, &[&first, &second]).body(),
        )
        .await;
    assert_eq!(said.0, StatusCode::OK, "{}", said.1);
    let late = upload(&list(&a, 0, 3, &[&first, &second]));
    let said = put(&r, &second, LEVEL_2, &late).await;
    assert_eq!(code(&said), (409, "key_epoch_stale"));
    assert_eq!(said.1["vault_key_epoch"], 1);
    // A list under the new key works, and the keyring stays.
    let next = upload(&list(&a, 1, 3, &[&first, &second]));
    assert_eq!(put(&r, &second, LEVEL_2, &next).await.0, StatusCode::OK);
    assert!(r.keys(&second, 0).await.1["wrapped_keyring"].is_string());
}

/// KC7: only an approved device that was seen lately and can't follow holds up the key change,
/// and it is named. Removing it is enough. A refused key change shuts nobody out.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn only_an_active_older_app_holds_up_the_key_change() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let waits = waiting(&r, &a, "macos").await;
    // As if the waiting device had been seen with an old app.
    sqlx::query(
        "UPDATE devices SET sync_capability = 1, capability_seen_at = now() WHERE client_id = $1",
    )
    .bind(waits.id)
    .execute(&r.owner)
    .await
    .unwrap();
    assert_eq!(r.pull(&second, Some("1")).await.0, StatusCode::OK);
    let body = rotation(&a, &first, 0, 2, &[&first, &second]).body();
    let before = r.rows(&a).await;

    let blocked = |said: Answer| {
        assert_eq!(code(&said), (409, "sync_capability_blocked"), "{}", said.1);
        let levels = (
            said.1["required_sync_capability"].as_i64(),
            said.1["requested_sync_capability"].as_i64(),
        );
        assert_eq!(levels, (Some(0), Some(0)));
        said.1["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["client_id"].as_str().unwrap().parse().unwrap())
            .collect::<Vec<Uuid>>()
    };
    assert_eq!(blocked(r.rotate(&first, &body).await), [second.id]);
    // The caller counts by what it says now, and hears about itself first.
    let said = r.rotate_at(&first, Some("1"), &body).await;
    assert_eq!(code(&said), (426, "update_required"));
    assert_eq!(r.rows(&a).await, before);
    assert_eq!(r.pull(&second, Some("1")).await.0, StatusCode::OK);
    assert_eq!(r.push(&second, 1, None).await.0, StatusCode::OK);
    assert_eq!(sign_in(&r, &a, &second, ALPHA_15).await.0, StatusCode::OK);

    // Not seen for over 30 days: it no longer counts. Nor does it once it is removed.
    for days in [29, 31] {
        sqlx::query(
            "UPDATE devices SET capability_seen_at = now() - make_interval(days => $2) \
             WHERE client_id = $1",
        )
        .bind(second.id)
        .bind(days)
        .execute(&r.owner)
        .await
        .unwrap();
        // The wrong password comes after the level check, so this asks without changing the key.
        let mut asks = body.clone();
        asks["current_auth_key"] = json!(B64.encode([9; 32]));
        let expected = if days < 30 {
            "sync_capability_blocked"
        } else {
            "wrong_password"
        };
        assert_eq!(code(&r.rotate(&first, &asks).await).1, expected, "{days}");
    }
    sqlx::query("UPDATE devices SET capability_seen_at = now() WHERE client_id = $1")
        .bind(second.id)
        .execute(&r.owner)
        .await
        .unwrap();
    remove(&r, &a, &first, 2, &second).await;
    let alone = rotation(&a, &first, 0, 3, &[&first]).body();
    let said = r.rotate(&first, &alone).await;
    assert_eq!(said.0, StatusCode::OK, "{}", said.1);
}

/// KC12: a device that is behind can't put its old key back into the wrap, nor send content
/// under it. Every route says which key counts, and never `conflict`.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn after_a_rotation_the_old_key_is_refused_everywhere() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    assert_eq!(r.push(&second, 1, None).await.0, StatusCode::OK);
    assert_eq!(r.push(&second, 2, Some("0")).await.0, StatusCode::OK);
    assert_eq!(r.pull(&second, LEVEL_2).await.1["vault_key_epoch"], 0);
    let said = r
        .rotate(
            &first,
            &rotation(&a, &first, 0, 2, &[&first, &second]).body(),
        )
        .await;
    assert_eq!(said.0, StatusCode::OK, "{}", said.1);
    assert_eq!(r.pull(&second, LEVEL_2).await.1["vault_key_epoch"], 1);

    let audio = format!(
        "/audio/presign?sha256={}&size=10&part_id={}&session_id={}",
        "00".repeat(32),
        Uuid::new_v4(),
        Uuid::new_v4()
    );
    let snapshot =
        json!({ "sha256": "00".repeat(32), "size": 10, "generation": 1, "baseline_seq": 1 });
    let password = |epoch: Value| {
        json!({
            "auth_key": password_keys().0, "current_auth_key": password_keys().0,
            "wrapped_vault_key_password": B64.encode(wraps(a.tenant, 1)[0]),
            "vault_key_epoch": epoch
        })
    };
    let mut no_epoch = password(json!(0));
    no_epoch.as_object_mut().unwrap().remove("vault_key_epoch");
    let send = |method: &'static str, path: &str, epoch: Option<&'static str>, body: Value| {
        let (r, token, path) = (&r, second.token.clone(), path.to_string());
        async move {
            let headers = [(KEY_EPOCH_HEADER, epoch), (SYNC_CAPABILITY_HEADER, LEVEL_2)];
            r.call(method, &path, &token, &headers, &body).await
        }
    };
    let wrap = || async {
        let (_, v) = sign_in(&r, &a, &second, LEVEL_2).await;
        v["wrapped_vault_key_password"].clone()
    };
    let current = wrap().await;
    for epoch in [None, Some("0"), Some("2")] {
        for said in [
            r.push(&second, 3, epoch).await,
            send("POST", &audio, epoch, Value::Null).await,
            send("POST", "/snapshot/presign", epoch, snapshot.clone()).await,
        ] {
            assert_eq!(code(&said), (409, "key_epoch_stale"), "{epoch:?}");
            assert_eq!(said.1["vault_key_epoch"], 1);
        }
    }
    for body in [no_epoch, password(json!(0)), password(json!(2))] {
        let said = send("PUT", "/auth/password", None, body).await;
        assert_eq!(code(&said), (409, "key_epoch_stale"));
        assert_eq!(said.1["vault_key_epoch"], 1);
    }
    assert_eq!(wrap().await, current);

    // Under the current key they get past the check. There is no storage here.
    assert_eq!(r.push(&second, 3, Some("1")).await.0, StatusCode::OK);
    for said in [
        send("POST", &audio, Some("1"), Value::Null).await,
        send("POST", "/snapshot/presign", Some("1"), snapshot).await,
    ] {
        assert_eq!(code(&said), (503, "unavailable"));
    }
    assert_eq!(
        code(&r.push(&second, 4, Some("x")).await),
        (400, "bad_request")
    );
    let said = send("PUT", "/auth/password", None, password(json!(1))).await;
    assert_eq!(said.0, StatusCode::OK, "{}", said.1);
}

/// KC12: a sign-in or recovery that read the account before a rotation and gets its turn after
/// it. The sign-in's wrap, list and keyring all belong to the new key; the old code is refused.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_sign_in_overtaken_by_a_rotation_gets_the_new_key() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let body = rotation(&a, &first, 0, 2, &[&first, &second]).body();
    let mut held = r.owner.begin().await.unwrap();
    let pid = hold_user(&mut held, &a).await;
    let (rotated, signed_in, recovered, ()) = tokio::join!(
        r.rotate(&first, &body),
        async {
            wait_for_queue(&r.owner, pid, 1).await;
            sign_in(&r, &a, &second, LEVEL_2).await
        },
        async {
            wait_for_queue(&r.owner, pid, 2).await;
            recover(&r, &a, &second, 0, LEVEL_2).await
        },
        async {
            wait_for_queue(&r.owner, pid, 3).await;
            held.commit().await.unwrap();
        }
    );
    assert_eq!(rotated.0, StatusCode::OK, "{}", rotated.1);
    assert_eq!(signed_in.0, StatusCode::OK, "{}", signed_in.1);
    assert_eq!(opens(&a, &signed_in.1), 1);
    assert_eq!(code(&recovered), (401, "unauthorized"));
}

/// A password change that commits while a rotation waits: the rotation still has the old
/// password, and its wrap for it must not replace the new one.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_rotation_overtaken_by_a_password_change_is_refused() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let new_password = json!({
        "auth_key": B64.encode([5; 32]), "current_auth_key": password_keys().0,
        "wrapped_vault_key_password": B64.encode([6; WRAP_BYTES]), "vault_key_epoch": 0
    });
    let body = rotation(&a, &first, 0, 2, &[&first, &second]).body();
    let mut held = r.owner.begin().await.unwrap();
    let pid = hold_user(&mut held, &a).await;
    let (changed, rotated, ()) = tokio::join!(
        r.call("PUT", "/auth/password", &first.token, &[], &new_password),
        async {
            wait_for_queue(&r.owner, pid, 1).await;
            r.rotate(&first, &body).await
        },
        async {
            wait_for_queue(&r.owner, pid, 2).await;
            held.commit().await.unwrap();
        }
    );
    assert_eq!(changed.0, StatusCode::OK, "{}", changed.1);
    assert_eq!(code(&rotated), (403, "wrong_password"));
    let mut now = identity(&r, &a, &first).await;
    now["auth_key"] = new_password["auth_key"].clone();
    let (status, v) = r.call("POST", "/auth/login/finish", "", &[], &now).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(
        v["wrapped_vault_key_password"],
        new_password["wrapped_vault_key_password"]
    );
}

/// §16.11: what alpha.14 and alpha.15, which send no level with these requests, get after the
/// key change. A floor of 1 refuses them nothing.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn an_older_app_is_told_to_update_before_anything_changes() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let raise = json!({ "required_sync_capability": 1 });
    let one = [(SYNC_CAPABILITY_HEADER, Some("1"))];
    let said = r
        .call("PUT", "/sync/capability", &first.token, &one, &raise)
        .await;
    assert_eq!((said.0, r.floor(&a).await), (StatusCode::OK, 1));
    let read_list = |level: Option<&'static str>| {
        let (r, token) = (&r, second.token.clone());
        async move {
            let headers = [(SYNC_CAPABILITY_HEADER, level)];
            r.call("GET", "/devices/roster", &token, &headers, &Value::Null)
                .await
        }
    };
    assert_eq!(sign_in(&r, &a, &second, ALPHA_15).await.0, StatusCode::OK);
    assert_eq!(
        recover(&r, &a, &second, 0, ALPHA_15).await.0,
        StatusCode::OK
    );
    assert_eq!(read_list(ALPHA_15).await.0, StatusCode::OK);

    let said = r
        .rotate(
            &first,
            &rotation(&a, &first, 0, 2, &[&first, &second]).body(),
        )
        .await;
    assert_eq!(said.0, StatusCode::OK, "{}", said.1);
    let newcomer = Device::new("macos");
    let before = r.rows(&a).await;
    for level in [ALPHA_15, Some("1")] {
        for said in [
            sign_in(&r, &a, &second, level).await,
            sign_in(&r, &a, &newcomer, level).await,
            recover(&r, &a, &second, 1, level).await,
            recover(&r, &a, &newcomer, 1, level).await,
            read_list(level).await,
        ] {
            assert_eq!(code(&said), (426, "update_required"), "{level:?}");
            assert_eq!(said.1["required_sync_capability"], 2);
        }
    }
    assert_eq!(r.rows(&a).await, before, "no device, sign-in or grant");
    // Only the right credential learns it.
    let mut wrong = identity(&r, &a, &second).await;
    wrong["auth_key"] = json!(B64.encode([9; 32]));
    let said = r.call("POST", "/auth/login/finish", "", &[], &wrong).await;
    assert_eq!(code(&said), (401, "unauthorized"));

    assert_eq!(
        code(&r.pull(&second, Some("1")).await),
        (426, "update_required")
    );
    assert_eq!(
        code(&r.push(&second, 1, None).await),
        (409, "key_epoch_stale")
    );
    let devices = r
        .call("GET", "/devices", &second.token, &[], &Value::Null)
        .await;
    assert_eq!(devices.0, StatusCode::OK);
    assert!(r.renews(&second).await, "its sign-in stays");
}

/// KC15: a phone comes in only when every approved device could follow a key change, whichever
/// way it comes in, and from then on no older app does. A computer is never held up.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn no_phone_joins_beside_an_older_app() {
    let r = relay().await;
    for platform in ["ios", "android"] {
        let (a, _) = sign_up_on(&r, platform).await;
        assert_eq!(r.floor(&a).await, 2, "an account a phone made");
    }
    #[derive(Debug, Clone, Copy)]
    enum Way {
        Approval,
        Pairing,
        Recovery,
    }
    for way in [Way::Approval, Way::Pairing, Way::Recovery] {
        let (a, first, second) = two_devices(&r).await;
        assert_eq!(r.floor(&a).await, 0, "computers only");
        // Each try is a new device or request, so that nothing is left over from the last one.
        let try_with = |platform: &'static str, level: Option<&'static str>, counter: u64| {
            let (r, a, first, second) = (&r, &a, &first, &second);
            async move {
                match way {
                    Way::Approval => {
                        let d = waiting(r, a, platform).await;
                        let body = upload(&list(a, 0, counter, &[first, second, &d]));
                        let (status, v) = put(r, first, level, &body).await;
                        (d, (status, v))
                    }
                    Way::Pairing => {
                        let d = Device::new(platform);
                        let (status, v, ..) =
                            pair(r, a, first, &d, level, 0, counter, &[second]).await;
                        (d, (status, v))
                    }
                    Way::Recovery => {
                        let mut d = Device::new(platform);
                        let (_, v) = recover(r, a, &d, 0, level).await;
                        d.signed_in(&v);
                        let body = upload(&list(a, 0, counter, &[first, second, &d]));
                        let said = put(r, &d, level, &body).await;
                        (d, said)
                    }
                }
            }
        };
        assert_eq!(r.pull(&second, Some("1")).await.0, StatusCode::OK);
        let (phone, said) = try_with("ios", LEVEL_2, 2).await;
        assert_eq!(code(&said), (409, "sync_capability_blocked"), "{way:?}");
        let names: Vec<&Value> = said.1["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| &b["client_id"])
            .collect();
        assert_eq!(names, [&json!(second.id)], "{way:?}");
        assert_ne!(r.status(&phone).await.as_deref(), Some("active"));
        assert_eq!(r.floor(&a).await, 0, "{way:?}");
        assert_eq!(r.pull(&second, Some("1")).await.0, StatusCode::OK);

        // `second` updated. An older app that does the asking is refused itself.
        assert_eq!(r.pull(&second, LEVEL_2).await.0, StatusCode::OK);
        for level in [ALPHA_15, Some("1")] {
            let (_, said) = try_with("android", level, 2).await;
            assert_eq!(code(&said), (426, "update_required"), "{way:?}");
            assert_eq!(said.1["required_sync_capability"], 2);
        }
        assert_eq!(r.floor(&a).await, 0, "{way:?}");

        let (computer, said) = try_with("windows", ALPHA_15, 2).await;
        assert_eq!(said.0, StatusCode::OK, "{way:?}: {}", said.1);
        assert_eq!(r.floor(&a).await, 0, "{way:?}: a computer changes nothing");
        remove_keeping(&r, &a, &first, 3, &computer, &[&second]).await;

        let (phone, said) = try_with("ios", LEVEL_2, 4).await;
        assert_eq!(said.0, StatusCode::OK, "{way:?}: {}", said.1);
        assert_eq!(r.status(&phone).await.as_deref(), Some("active"));
        assert_eq!(r.floor(&a).await, 2, "{way:?}");
        assert_eq!(code(&r.pull(&second, Some("1")).await).0, 426, "{way:?}");
    }
}

/// alpha.15 takes any 409 on a device list for "the list changed" and sends it again. A phone it
/// can't add has to be refused with a status it shows. The body is as that app writes it, and it
/// sends no level here.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn alpha_15_is_told_to_update_when_it_approves_a_phone() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let phone = waiting(&r, &a, "ios").await;
    let mut body = upload(&list(&a, 0, 2, &[&first, &second, &phone]));
    body["revoked_devices"] = json!([]);
    body["current_auth_key"] = Value::Null;
    // Another device that is too low as well doesn't change the answer.
    for other in [LEVEL_2, Some("1")] {
        assert_eq!(r.pull(&second, other).await.0, StatusCode::OK);
        let before = r.rows(&a).await;
        let said = r
            .call("PUT", "/devices/roster", &first.token, &[], &body)
            .await;
        assert_eq!(code(&said), (426, "update_required"), "{other:?}");
        assert!(said.1.get("blockers").is_none());
        assert_eq!(r.rows(&a).await, before);
    }
}

/// A pull takes the floor and then its device row. A rotation that held the devices without
/// having the floor to itself would wait for the pull while the pull waits for it.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_rotation_waits_for_a_pull_before_it_locks_the_devices() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    // Makes the floor row. Two first uses would queue at its insert, whatever they lock.
    assert_eq!(r.pull(&first, LEVEL_2).await.0, StatusCode::OK);
    let mut reader = db::begin_tenant_tx(&r.st.pool, a.tenant).await.unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *reader)
        .await
        .unwrap();
    capability::lock_floor(&mut reader, a.tenant, FloorLock::Share)
        .await
        .unwrap();
    let body = rotation(&a, &first, 0, 2, &[&first, &second]).body();
    let (said, ()) = tokio::join!(r.rotate(&first, &body), async {
        wait_for_queue(&r.owner, pid, 1).await;
        // The rest of the pull, with the first level this device reports.
        capability::gate_read(&mut reader, a.tenant, Some(second.id), 2)
            .await
            .expect("the pull gets its device row");
        pull::read_changes(&mut reader, a.tenant, 0, 10)
            .await
            .unwrap();
        reader.commit().await.unwrap();
    });
    assert_eq!(said.0, StatusCode::OK, "{}", said.1);
}

/// An older app that reads the list while a rotation commits is told to update. It would call
/// the new list forged.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn an_older_app_never_gets_the_list_of_a_rotation_in_progress() {
    let r = relay().await;
    let (a, first, _) = two_devices(&r).await;
    assert_eq!(r.pull(&first, LEVEL_2).await.0, StatusCode::OK);
    // Reads don't wait for rows, so the table stops the request where it reads the list. What a
    // rotation commits for it is written by hand, because a rotation would stop there too.
    let mut held = r.owner.begin().await.unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *held)
        .await
        .unwrap();
    sqlx::query("LOCK TABLE device_roster IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let headers = [(SYNC_CAPABILITY_HEADER, ALPHA_15)];
    let (said, ()) = tokio::join!(
        r.call(
            "GET",
            "/devices/roster",
            &first.token,
            &headers,
            &Value::Null
        ),
        async {
            wait_for_queue(&r.owner, pid, 1).await;
            for change in [
                "UPDATE device_roster SET vault_key_epoch = 1 WHERE workspace_id = $1",
                "UPDATE tenant_sync_capability SET required_sync_capability = 2 \
                 WHERE workspace_id = $1",
            ] {
                sqlx::query(change)
                    .bind(a.tenant)
                    .execute(&mut *held)
                    .await
                    .unwrap();
            }
            held.commit().await.unwrap();
        }
    );
    assert_eq!(code(&said), (426, "update_required"), "{}", said.1);
}

/// KC15: a pull of an older app that passed its check reads before the phone is in, never after.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_phone_waits_for_an_older_apps_pull_and_then_counts_it() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let phone = waiting(&r, &a, "ios").await;
    // Makes the floor row. Two first uses would queue at its insert, whatever they lock.
    assert_eq!(r.pull(&first, LEVEL_2).await.0, StatusCode::OK);
    let mut reader = db::begin_tenant_tx(&r.st.pool, a.tenant).await.unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *reader)
        .await
        .unwrap();
    // The first thing a pull locks. The admission has to wait here, before it takes the devices.
    capability::lock_floor(&mut reader, a.tenant, FloorLock::Share)
        .await
        .unwrap();
    let body = upload(&list(&a, 0, 2, &[&first, &second, &phone]));
    let (said, ()) = tokio::join!(put(&r, &first, LEVEL_2, &body), async {
        wait_for_queue(&r.owner, pid, 1).await;
        let levels = capability::gate_read(&mut reader, a.tenant, Some(second.id), 1)
            .await
            .unwrap();
        assert_eq!(levels.required_sync_capability, 0);
        pull::read_changes(&mut reader, a.tenant, 0, 10)
            .await
            .unwrap();
        reader.commit().await.unwrap();
    });
    assert_eq!(code(&said), (409, "sync_capability_blocked"));
    assert_eq!(said.1["blockers"][0]["client_id"], json!(second.id));
}

/// A phone that asks to join between the two looks at an upload is noticed.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_phone_that_appears_during_an_upload_is_not_let_in_unchecked() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let phone = waiting(&r, &a, "windows").await;
    let mut held = r.owner.begin().await.unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *held)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM device_roster WHERE workspace_id = $1 FOR UPDATE")
        .bind(a.tenant)
        .execute(&mut *held)
        .await
        .unwrap();
    let body = upload(&list(&a, 0, 2, &[&first, &second, &phone]));
    let (said, ()) = tokio::join!(put(&r, &first, LEVEL_2, &body), async {
        wait_for_queue(&r.owner, pid, 1).await;
        sqlx::query("UPDATE devices SET platform = 'ios' WHERE client_id = $1")
            .bind(phone.id)
            .execute(&r.owner)
            .await
            .unwrap();
        held.commit().await.unwrap();
    });
    assert_eq!(code(&said), (409, "conflict"));
    assert_eq!(r.status(&phone).await.as_deref(), Some("pending"));
    assert_eq!(put(&r, &first, LEVEL_2, &body).await.0, StatusCode::OK);
    assert_eq!(r.floor(&a).await, 2);
}

/// The new routes need an approved device whose sign-in hasn't ended. A token alone still works
/// for up to 15 minutes after a sign-out. (`read_access_flow` has the waiting and the removed.)
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_signed_out_device_can_neither_rotate_nor_fetch_keys() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let body = json!({ "refresh_token": second.refresh });
    let said = r.call("POST", "/auth/sign-out", "", &[], &body).await;
    assert_eq!(said.0, StatusCode::OK);
    let before = r.rows(&a).await;
    let saved = json!({ "version": 0 });
    for said in [
        r.rotate(
            &second,
            &rotation(&a, &second, 0, 2, &[&first, &second]).body(),
        )
        .await,
        r.keys(&second, 0).await,
        r.call(
            "POST",
            "/auth/recovery-code/saved",
            &second.token,
            &[],
            &saved,
        )
        .await,
    ] {
        assert_eq!(code(&said), (401, "unauthorized"));
    }
    assert_eq!(r.rows(&a).await, before);
}

/// `GET /account/keys` reads everything from one side of a rotation.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn keys_fetched_during_a_rotation_belong_together() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let body = rotation(&a, &first, 0, 2, &[&first, &second]).body();
    // The fetch stops at its device row, after which the rotation arrives.
    let mut held = r.owner.begin().await.unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *held)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM devices WHERE client_id = $1 FOR UPDATE")
        .bind(second.id)
        .execute(&mut *held)
        .await
        .unwrap();
    let ((_, fetched), rotated, ()) = tokio::join!(
        r.keys(&second, 0),
        async {
            wait_for_queue(&r.owner, pid, 1).await;
            r.rotate(&first, &body).await
        },
        async {
            wait_for_queue(&r.owner, pid, 2).await;
            // At the user row, so it hasn't got as far as the devices.
            let (at_user,): (bool,) = sqlx::query_as(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity \
                 WHERE wait_event_type = 'Lock' AND query LIKE 'SELECT verifier, server_salt%' \
                   AND NOT $1 = ANY(pg_blocking_pids(pid)))",
            )
            .bind(pid)
            .fetch_one(&r.owner)
            .await
            .unwrap();
            assert!(at_user, "the rotation waits for the fetch");
            held.commit().await.unwrap();
        }
    );
    assert_eq!(rotated.0, StatusCode::OK, "{}", rotated.1);
    assert_eq!(fetched["vault_key_epoch"], 0);
    assert_eq!(fetched["envelopes"], json!([]));
}

/// The new table under row-level security, as the role the relay serves with: another account
/// sees and changes nothing, and neither does a connection without an account.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn envelopes_are_isolated_between_accounts() {
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let said = r
        .rotate(
            &first,
            &rotation(&a, &first, 0, 2, &[&first, &second]).body(),
        )
        .await;
    assert_eq!(said.0, StatusCode::OK, "{}", said.1);
    let (other, _) = sign_up(&r).await;
    let role: String = sqlx::query_scalar("SELECT current_user::text")
        .fetch_one(&r.st.pool)
        .await
        .unwrap();
    assert_eq!(role, "yapstack_app");

    let count = "SELECT count(*) FROM vault_key_envelopes WHERE workspace_id = $1";
    let seen = |tenant: Uuid| {
        let r = &r;
        async move {
            let mut tx = db::begin_tenant_tx(&r.st.pool, tenant).await.unwrap();
            let n: i64 = sqlx::query_scalar(count)
                .bind(a.tenant)
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            n
        }
    };
    assert_eq!((seen(a.tenant).await, seen(other.tenant).await), (2, 0));
    let none: i64 = sqlx::query_scalar(count)
        .bind(a.tenant)
        .fetch_one(&r.st.pool)
        .await
        .unwrap();
    assert_eq!(none, 0, "without an account");

    let mut tx = db::begin_tenant_tx(&r.st.pool, other.tenant).await.unwrap();
    let deleted = sqlx::query("DELETE FROM vault_key_envelopes WHERE workspace_id = $1")
        .bind(a.tenant)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(deleted.rows_affected(), 0);
    let planted = sqlx::query(
        "INSERT INTO vault_key_envelopes (workspace_id, to_epoch, client_id, from_epoch, envelope) \
         VALUES ($1, 2, $2, 1, $3)",
    )
    .bind(a.tenant)
    .bind(second.id)
    .bind([1u8; ENVELOPE_BYTES].as_slice())
    .execute(&mut *tx)
    .await;
    assert!(planted.is_err());
}

/// No key, code, password or envelope reaches the log, whether a rotation is accepted, refused
/// or fails. The relay's rows and answers hold no key, code or password either.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn no_key_code_or_envelope_is_logged() {
    read_log();
    let r = relay().await;
    let (a, first, second) = two_devices(&r).await;
    let honest = rotation(&a, &first, 0, 2, &[&first, &second]);
    let body = honest.body();
    let mut said = String::new();
    for b in [&honest.with(|b| b.seed = second.seed), &body, &body] {
        said += &r.rotate(&first, b).await.1.to_string();
    }
    for d in [&first, &second] {
        said += &r.keys(d, 0).await.1.to_string();
    }
    said += &sign_in(&r, &a, &second, LEVEL_2).await.1.to_string();
    let rows = r.rows(&a).await.join("\n");
    let log = String::from_utf8_lossy(&LOG.lock().unwrap().clone()).into_owned();
    assert!(log.contains("vault key changed"), "the log is read");

    let forms = |secret: &[u8]| [hex(secret), B64.encode(secret), format!("{secret:?}")];
    let (recovery_key, recovery_auth) = kdf::recovery_split(&code_at(1));
    let (auth_key, master) = password_keys();
    for secret in [
        &key_at(0)[..],
        &key_at(1),
        &code_at(1),
        &recovery_key,
        &recovery_auth,
        &B64.decode(auth_key).unwrap(),
        &master,
        &first.seed,
    ] {
        for form in forms(secret) {
            assert!(!said.contains(&form), "in an answer");
            assert!(!rows.contains(&form), "in a row");
            assert!(!log.contains(&form), "in the log");
        }
    }
    for sealed in honest.envelopes.iter().map(|e| &e.envelope[..]).chain([
        &honest.wraps[0][..],
        &honest.wraps[1],
        &honest.keyring,
    ]) {
        for form in forms(sealed) {
            assert!(!log.contains(&form), "sealed data in the log");
        }
    }
}

// -------------------------------------------------------------------- helpers

/// `by` pairs `new` (§15.8): opens a session and uploads the list with it. `others` are on the
/// list already.
#[allow(clippy::too_many_arguments)]
async fn pair(
    r: &Relay,
    a: &Account,
    by: &Device,
    new: &Device,
    level: Option<&str>,
    epoch: u32,
    counter: u64,
    others: &[&Device],
) -> (StatusCode, Value, [u8; 16], [u8; 32]) {
    let session = *Uuid::new_v4().as_bytes();
    let handshake: [u8; 32] = Sha256::digest(session).into();
    let id = hex(&session);
    let headers = [("x-yapstack-pair-session", Some(id.as_str()))];
    let opened = r
        .call("POST", "/pair/session", &by.token, &headers, &Value::Null)
        .await;
    assert_eq!(opened.0, StatusCode::OK, "{}", opened.1);
    let devices: Vec<&Device> = [by]
        .into_iter()
        .chain(others.iter().copied())
        .chain([new])
        .collect();
    let next = list(a, epoch, counter, &devices);
    let proof = by.sign(&[
        b"yapstack.pair.enrol.v1",
        &session,
        &handshake,
        a.tenant.as_bytes(),
        by.id.as_bytes(),
        new.id.as_bytes(),
        &new.public(),
        &roster::digest(&next).unwrap(),
        &signed(&next),
    ]);
    let mut body = upload(&next);
    body["paired_device"] = json!({
        "client_id": new.id, "ed25519_pub": B64.encode(new.public()), "label": "device",
        "platform": new.platform
    });
    body["pair_session"] = json!(id);
    body["pair_handshake"] = json!(B64.encode(handshake));
    body["enrol_proof"] = json!(B64.encode(proof));
    let (status, v) = put(r, by, level, &body).await;
    (status, v, session, handshake)
}

async fn remove_keeping(
    r: &Relay,
    a: &Account,
    by: &Device,
    counter: u64,
    gone: &Device,
    others: &[&Device],
) {
    let stay: Vec<&Device> = [by].into_iter().chain(others.iter().copied()).collect();
    let mut body = upload(&list(a, 0, counter, &stay));
    body["revoked_devices"] = json!([gone.id]);
    body["current_auth_key"] = json!(password_keys().0);
    let (status, v) = put(r, by, LEVEL_2, &body).await;
    assert_eq!(status, StatusCode::OK, "{v}");
}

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

/// Lock the account's user row, as a rotation does. Returns the backend that holds it.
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
