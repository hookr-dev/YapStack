// SPDX-License-Identifier: AGPL-3.0-only
//! Adding a device by pairing (CRYPTO_SPEC §15.8): the enrolment permission, the roster upload
//! that adds the device, the password check and the paired device's one sign-in. Against a
//! LIVE Postgres, as the restricted role the default deployment serves with. The mailbox has
//! its own tests in `pairing_mailbox_flow.rs`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use futures_util::StreamExt;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;
use yapstack_common::auth::PAIR_SESSION_HEADER;
use yapstack_crypto::aead::lp;
use yapstack_crypto::roster::{RosterDeviceEntry, SignedRoster};
use yapstack_server::{build_router, db, AppState, Config};

const SECRET: &str = "a-test-secret-of-a-realistic-length";

/// Every device's key comes from its id, so a test can sign for any of them.
fn key(device: Uuid) -> SigningKey {
    SigningKey::from_bytes(&Sha256::digest(device.as_bytes()).into())
}

fn public(device: Uuid) -> [u8; 32] {
    key(device).verifying_key().to_bytes()
}

fn database_url() -> String {
    std::env::var("DATABASE_URL").expect("DATABASE_URL for --ignored tests")
}

fn access(tokens: &Value) -> &str {
    tokens["access_token"].as_str().unwrap()
}

#[derive(Clone)]
struct Relay {
    app: Router,
    st: AppState,
    /// Bypasses row-level security, for the test's own questions and its held locks.
    owner: PgPool,
}

impl Relay {
    async fn new() -> Self {
        Self::with_login_limit(1000).await
    }

    async fn with_login_limit(login_per_minute: u32) -> Self {
        Self::at(&database_url(), login_per_minute).await
    }

    async fn at(url: &str, login_per_minute: u32) -> Self {
        let owner = db::connect(url).await.unwrap();
        db::migrate(&owner).await.unwrap();
        let pool = db::connect(&format!("{url}?options=-c%20role%3Dyapstack_app"))
            .await
            .unwrap();
        let config = format!(
            "database_url = \"{url}\"\njwt_secret = \"{SECRET}\"\n\
             server_pepper = \"a-test-pepper-of-a-realistic-length\"\n\
             [ratelimit]\nlogin_per_minute = {login_per_minute}\npush_per_minute = 1000\n"
        );
        let st = AppState::new(pool, Config::from_toml_str(&config).unwrap());
        Self {
            app: build_router(st.clone()),
            st,
            owner,
        }
    }

    /// The same database, with nothing held in memory: as after a restart.
    fn restarted(&self) -> Self {
        let st = AppState::new(self.st.pool.clone(), self.st.config.as_ref().clone());
        Self {
            app: build_router(st.clone()),
            st,
            owner: self.owner.clone(),
        }
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        session: Option<&[u8; 16]>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut b = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json");
        if let Some(t) = token {
            b = b.header("authorization", format!("Bearer {t}"));
        }
        if let Some(s) = session {
            b = b.header(PAIR_SESSION_HEADER, hex::encode(s));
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

    async fn signup(&self) -> Account {
        let (email, device) = (format!("{}@example.com", Uuid::new_v4()), Uuid::new_v4());
        let auth_key = B64.encode([7u8; 32]);
        let wrap = B64.encode([1u8; 105]);
        let first = SignedRoster {
            version: 1,
            tenant_id: Uuid::nil(),
            vault_key_epoch: 0,
            counter: 0,
            devices: vec![entry(device)],
        };
        let (status, tokens) = self
            .call(
                "POST",
                "/auth/signup",
                None,
                None,
                json!({
                    "email": email, "auth_key": auth_key, "salt_enc": B64.encode([2u8; 16]),
                    "recovery_auth_key": B64.encode([3u8; 32]),
                    "wrapped_vault_key_password": wrap, "wrapped_vault_key_recovery": wrap,
                    "device_list": {
                        "device_list": serde_json::to_value(&first).unwrap(),
                        "signature": B64.encode([4u8; 64]),
                        "counter": 0, "vault_key_epoch": 0, "client_id": device,
                        "ed25519_pub": B64.encode(public(device)), "label": "first"
                    }
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{tokens}");
        let tenant = tokens["tenant_id"].as_str().unwrap().parse().unwrap();
        Account {
            relay: self.clone(),
            email,
            auth_key,
            tenant,
            t: device,
            tokens,
        }
    }

    async fn rows(&self, tenant: Uuid) -> Vec<(String, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT state, paired_client_id FROM pair_permissions WHERE workspace_id = $1 \
             ORDER BY opened_at",
        )
        .bind(tenant)
        .fetch_all(&self.owner)
        .await
        .unwrap()
    }

    /// Make the account's permissions `seconds` old, by `column`. Other tests share the
    /// database, so only this account's rows.
    async fn age(&self, tenant: Uuid, column: &str, seconds: i32) {
        sqlx::query(&format!(
            "UPDATE pair_permissions SET {column} = now() - make_interval(secs => $2) \
             WHERE workspace_id = $1 AND {column} IS NOT NULL"
        ))
        .bind(tenant)
        .bind(f64::from(seconds))
        .execute(&self.owner)
        .await
        .unwrap();
    }

    async fn status(&self, device: Uuid) -> Option<String> {
        sqlx::query_scalar("SELECT status FROM devices WHERE client_id = $1")
            .bind(device)
            .fetch_optional(&self.owner)
            .await
            .unwrap()
    }
}

fn entry(device: Uuid) -> RosterDeviceEntry {
    RosterDeviceEntry {
        client_id: device,
        ed25519_pub: B64.encode(public(device)),
        label: "a device".into(),
        added_at: String::new(),
    }
}

struct Account {
    relay: Relay,
    email: String,
    auth_key: String,
    tenant: Uuid,
    /// The approved device that signed up.
    t: Uuid,
    tokens: Value,
}

/// One pairing: what T and N share once the channel is up.
#[derive(Clone, Copy)]
struct Pairing {
    session: [u8; 16],
    handshake: [u8; 32],
}

impl Pairing {
    fn new() -> Self {
        Self {
            session: *Uuid::new_v4().as_bytes(),
            handshake: Sha256::digest(Uuid::new_v4().as_bytes()).into(),
        }
    }
}

/// What T uploads to add N, before it is turned into a request.
struct Upload {
    list: SignedRoster,
    signature: [u8; 64],
    approver: Uuid,
    paired: Uuid,
    pairing: Pairing,
}

impl Upload {
    fn digest(&self) -> [u8; 32] {
        yapstack_crypto::roster::digest(&self.list).unwrap()
    }

    /// `enrol_proof` as T makes it (§15.8), signed with `signer`'s key.
    fn proof(&self, signer: Uuid, tenant: Uuid) -> [u8; 64] {
        let message = lp(&[
            b"yapstack.pair.enrol.v1",
            &self.pairing.session,
            &self.pairing.handshake,
            tenant.as_bytes(),
            self.approver.as_bytes(),
            self.paired.as_bytes(),
            &public(self.paired),
            &self.digest(),
            &self.signature,
        ]);
        key(signer).sign(&message).to_bytes()
    }

    fn body(&self, proof: [u8; 64]) -> Value {
        json!({
            "device_list": serde_json::to_value(&self.list).unwrap(),
            "signature": B64.encode(self.signature),
            "counter": self.list.counter,
            "vault_key_epoch": self.list.vault_key_epoch,
            "active_devices": self.list.devices.iter().map(|d| d.client_id).collect::<Vec<_>>(),
            "paired_device": {
                "client_id": self.paired, "ed25519_pub": B64.encode(public(self.paired)),
                "label": "New laptop", "platform": "macos"
            },
            "pair_session": hex::encode(self.pairing.session),
            "pair_handshake": B64.encode(self.pairing.handshake),
            "enrol_proof": B64.encode(proof),
        })
    }
}

impl Account {
    fn r(&self) -> &Relay {
        &self.relay
    }

    /// Sign in with the password, as `device`.
    async fn sign_in(&self, device: Uuid) -> Value {
        let (_, v) = self
            .r()
            .call(
                "POST",
                "/auth/login/begin",
                None,
                None,
                json!({ "email": self.email }),
            )
            .await;
        let message = yapstack_crypto::sign::login_pop_message(
            &B64.decode(v["nonce"].as_str().unwrap()).unwrap(),
            device.as_bytes(),
            &public(device),
            &self.email,
        );
        let seed: [u8; 32] = Sha256::digest(device.as_bytes()).into();
        let proof = yapstack_crypto::sign::sign_login_pop(&seed, &message);
        let (status, v) = self
            .r()
            .call(
                "POST",
                "/auth/login/finish",
                None,
                None,
                json!({
                    "email": self.email, "auth_key": self.auth_key, "client_id": device,
                    "ed25519_pub": B64.encode(public(device)), "nonce": v["nonce"],
                    "proof": B64.encode(proof), "label": "waiting", "platform": "linux"
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{v}");
        v
    }

    async fn counter(&self) -> u64 {
        let c: i64 =
            sqlx::query_scalar("SELECT counter FROM device_roster WHERE workspace_id = $1")
                .bind(self.tenant)
                .fetch_one(&self.r().owner)
                .await
                .unwrap();
        c as u64
    }

    async fn active(&self) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT client_id FROM devices WHERE workspace_id = $1 AND status = 'active' \
             ORDER BY client_id",
        )
        .bind(self.tenant)
        .fetch_all(&self.r().owner)
        .await
        .unwrap()
    }

    /// The next list: everyone approved now, and `more`.
    async fn next_list(&self, more: &[Uuid]) -> SignedRoster {
        let mut devices: Vec<RosterDeviceEntry> =
            self.active().await.into_iter().map(entry).collect();
        devices.extend(more.iter().copied().map(entry));
        SignedRoster {
            version: 1,
            tenant_id: self.tenant,
            vault_key_epoch: 0,
            counter: self.counter().await + 1,
            devices,
        }
    }

    async fn open(&self, tokens: &Value, pairing: &Pairing) -> StatusCode {
        self.r()
            .call(
                "POST",
                "/pair/session",
                Some(access(tokens)),
                Some(&pairing.session),
                Value::Null,
            )
            .await
            .0
    }

    /// The upload `approver` makes to add `paired`, with a fresh signature.
    async fn upload_for(&self, approver: Uuid, paired: Uuid, pairing: Pairing) -> Upload {
        let mut signature = [0u8; 64];
        signature[..16].copy_from_slice(Uuid::new_v4().as_bytes());
        Upload {
            list: self.next_list(&[paired]).await,
            signature,
            approver,
            paired,
            pairing,
        }
    }

    async fn put(&self, tokens: &Value, body: Value) -> (StatusCode, Value) {
        self.r()
            .call("PUT", "/devices/roster", Some(access(tokens)), None, body)
            .await
    }

    /// T adds `paired` with an honest upload.
    async fn enrol(
        &self,
        tokens: &Value,
        approver: Uuid,
        paired: Uuid,
        pairing: Pairing,
    ) -> (StatusCode, Value) {
        let upload = self.upload_for(approver, paired, pairing).await;
        let proof = upload.proof(approver, self.tenant);
        self.put(tokens, upload.body(proof)).await
    }

    fn finish_body(&self, paired: Uuid, pairing: &Pairing, signer: Uuid) -> Value {
        let message = lp(&[
            b"yapstack.pair.signin.v1",
            &pairing.session,
            &pairing.handshake,
            self.tenant.as_bytes(),
            paired.as_bytes(),
        ]);
        json!({
            "email": self.email, "session_id": hex::encode(pairing.session),
            "client_id": paired, "proof": B64.encode(key(signer).sign(&message).to_bytes())
        })
    }

    async fn finish(&self, paired: Uuid, pairing: &Pairing) -> (StatusCode, Value) {
        let body = self.finish_body(paired, pairing, paired);
        self.r()
            .call("POST", "/auth/pair/finish", None, None, body)
            .await
    }

    /// Open, enrol and sign in: an ordinary pairing from T.
    async fn pair(&self, paired: Uuid) -> Value {
        let p = Pairing::new();
        assert_eq!(self.open(&self.tokens, &p).await, StatusCode::OK);
        let (status, v) = self.enrol(&self.tokens, self.t, paired, p).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let (status, v) = self.finish(paired, &p).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        v
    }

    async fn renew(&self, tokens: &Value) -> StatusCode {
        let body = json!({ "refresh_token": tokens["refresh_token"] });
        self.r()
            .call("POST", "/auth/refresh", None, None, body)
            .await
            .0
    }

    async fn sign_out(&self, tokens: &Value) {
        let body = json!({ "refresh_token": tokens["refresh_token"] });
        let (status, _) = self
            .r()
            .call("POST", "/auth/sign-out", None, None, body)
            .await;
        assert_eq!(status, StatusCode::OK);
    }

    async fn change_password(&self, tokens: &Value) -> StatusCode {
        let body = json!({
            "current_auth_key": self.auth_key, "auth_key": self.auth_key,
            "wrapped_vault_key_password": B64.encode([1u8; 105])
        });
        self.r()
            .call("PUT", "/auth/password", Some(access(tokens)), None, body)
            .await
            .0
    }

    /// `remover` removes `gone` from the account, with the password.
    async fn remove(&self, remover: &Value, gone: Uuid) -> (StatusCode, Value) {
        let mut list = self.next_list(&[]).await;
        list.devices.retain(|d| d.client_id != gone);
        let body = json!({
            "device_list": serde_json::to_value(&list).unwrap(),
            "signature": B64.encode([9u8; 64]), "counter": list.counter, "vault_key_epoch": 0,
            "active_devices": list.devices.iter().map(|d| d.client_id).collect::<Vec<_>>(),
            "revoked_devices": [gone], "current_auth_key": self.auth_key
        });
        self.put(remover, body).await
    }

    /// A second approved device, approved the ordinary way.
    async fn second_device(&self) -> (Uuid, Value) {
        let id = Uuid::new_v4();
        let tokens = self.sign_in(id).await;
        let list = self.next_list(&[id]).await;
        let body = json!({
            "device_list": serde_json::to_value(&list).unwrap(),
            "signature": B64.encode([5u8; 64]), "counter": list.counter, "vault_key_epoch": 0,
            "active_devices": list.devices.iter().map(|d| d.client_id).collect::<Vec<_>>()
        });
        let (status, v) = self.put(&self.tokens, body).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        (id, tokens)
    }

    /// The request id the device list shows for `device` now.
    async fn request_of(&self, device: Uuid) -> Value {
        let (status, list) = self
            .r()
            .call(
                "GET",
                "/devices",
                Some(access(&self.tokens)),
                None,
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{list}");
        list["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["client_id"] == json!(device))
            .unwrap()["request_id"]
            .clone()
    }

    /// `decliner` declines `request` of `device` (CRYPTO_SPEC §15.10).
    async fn decline(&self, decliner: &Value, device: Uuid, request: Value) -> (StatusCode, Value) {
        let body = json!({ "client_id": device, "request_id": request });
        self.r()
            .call(
                "POST",
                "/devices/decline",
                Some(access(decliner)),
                None,
                body,
            )
            .await
    }

    async fn is_declined(&self, device: Uuid) -> bool {
        sqlx::query_scalar("SELECT declined_at IS NOT NULL FROM devices WHERE client_id = $1")
            .bind(device)
            .fetch_one(&self.r().owner)
            .await
            .unwrap()
    }

    async fn recover(&self, device: Uuid) -> StatusCode {
        let (_, v) = self
            .r()
            .call(
                "POST",
                "/auth/login/begin",
                None,
                None,
                json!({ "email": self.email }),
            )
            .await;
        let message = yapstack_crypto::sign::login_pop_message(
            &B64.decode(v["nonce"].as_str().unwrap()).unwrap(),
            device.as_bytes(),
            &public(device),
            &self.email,
        );
        let seed: [u8; 32] = Sha256::digest(device.as_bytes()).into();
        let proof = yapstack_crypto::sign::sign_login_pop(&seed, &message);
        let body = json!({
            "email": self.email, "recovery_auth_key": B64.encode([3u8; 32]),
            "client_id": device, "ed25519_pub": B64.encode(public(device)),
            "nonce": v["nonce"], "proof": B64.encode(proof)
        });
        self.r()
            .call("POST", "/auth/recover", None, None, body)
            .await
            .0
    }
}

/// Wait until `n` sessions are queued behind the lock that backend `pid` holds. The second
/// waits for the first, which holds the row's place in the queue, so this counts both.
async fn wait_for_queue(pool: &PgPool, pid: i32, n: i64) {
    for _ in 0..500 {
        let (waiting,): (i64,) = sqlx::query_as(
            "WITH RECURSIVE queued(pid) AS ( \
               SELECT pid FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)) \
               UNION \
               SELECT a.pid FROM pg_stat_activity a JOIN queued q \
                 ON q.pid = ANY(pg_blocking_pids(a.pid))) \
             SELECT count(*) FROM queued",
        )
        .bind(pid)
        .fetch_one(pool)
        .await
        .unwrap();
        if waiting >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("nothing queued behind {pid}");
}

/// A transaction that holds one row FOR UPDATE, so that the requests started next queue up
/// behind it in the order they start. `sql` selects the row by `$1`.
async fn hold(
    pool: &PgPool,
    sql: &str,
    id: Uuid,
) -> (sqlx::Transaction<'static, sqlx::Postgres>, i32) {
    let mut tx = pool.begin().await.unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query(sql).bind(id).execute(&mut *tx).await.unwrap();
    (tx, pid)
}

const ROSTER: &str = "SELECT 1 FROM device_roster WHERE workspace_id = $1 FOR UPDATE";
const USER_OF: &str =
    "SELECT 1 FROM users WHERE id = (SELECT user_id FROM devices WHERE client_id = $1) FOR UPDATE";
const DEVICE: &str = "SELECT 1 FROM devices WHERE client_id = $1 FOR UPDATE";

/// Run `first` and then `second`, each queued behind the row `sql` selects for `id`.
macro_rules! in_order {
    ($a:expr, $sql:expr, $id:expr, $first:expr, $second:expr) => {{
        let owner = $a.r().owner.clone();
        let (held, pid) = hold(&owner, $sql, $id).await;
        let release = async {
            wait_for_queue(&owner, pid, 2).await;
            held.commit().await.unwrap();
        };
        let first = async { $first.await };
        let second = async {
            wait_for_queue(&owner, pid, 1).await;
            $second.await
        };
        let (one, two, ()) = tokio::join!(first, second, release);
        (one, two)
    }};
}

// ------------------------------------------------------------------------ the ordinary path

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_device_paired_from_an_approved_one_signs_in_once() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(r.rows(a.tenant).await, [("open".to_string(), None)]);
    let (status, v) = a.enrol(&a.tokens, a.t, n, p).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(r.status(n).await.as_deref(), Some("active"));
    assert_eq!(r.rows(a.tenant).await, [("enrolled".to_string(), Some(n))]);

    let (status, v) = a.finish(n, &p).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["tenant_id"], a.tenant.to_string());
    assert_eq!(v["email"], a.email);
    assert_eq!(v["salt_enc"], B64.encode([2u8; 16]));
    assert_eq!(v["device_list"]["counter"], 1);
    assert!(v.get("wrapped_vault_key_password").is_none());
    let claims = r.st.jwt.verify_access(access(&v)).unwrap();
    assert_eq!(claims.client_id, Some(n));
    assert_eq!(a.renew(&v).await, StatusCode::OK);
    // Once.
    assert_eq!(a.finish(n, &p).await.0, StatusCode::UNAUTHORIZED);
    assert!(r.rows(a.tenant).await.is_empty());
}

/// What the app reads (`sync_pairing_offered`): `pairing` at the top level of `/sync/info`, a
/// number of at least 1. The whole answer is pinned, so a renamed or moved field fails here.
/// Needs no database.
#[tokio::test]
async fn sync_info_offers_pairing_as_the_app_reads_it() {
    let url = "postgres://nobody@127.0.0.1:1/none";
    let config = Config::from_toml_str(&format!(
        "database_url = \"{url}\"\njwt_secret = \"{SECRET}\"\n\
         server_pepper = \"a-test-pepper-of-a-realistic-length\"\n"
    ))
    .unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy(url)
        .unwrap();
    let st = AppState::new(pool, config);
    let request = Request::builder()
        .uri("/sync/info")
        .body(Body::empty())
        .unwrap();
    let resp = build_router(st.clone()).oneshot(request).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let info: Value = serde_json::from_slice(&bytes).unwrap();
    let s = &st.config.sync;
    assert_eq!(
        info,
        json!({
            "protocol_version": s.protocol_version,
            "min_client_version": s.min_client_version,
            "engine_version": s.engine_version,
            "sign_out": 1,
            "decline": 1,
            "pairing": 1,
            "recovery_code": 1,
            "key_rotation": 1,
        })
    );
    let offered = info
        .get("pairing")
        .and_then(Value::as_u64)
        .is_some_and(|v| v >= 1);
    assert!(offered);
}

/// The relay computes the list's bytes itself, and takes the counter, epoch and members from
/// the list T signed.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_relay_trusts_no_detached_field() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let upload = a.upload_for(a.t, n, p).await;
    let proof = upload.proof(a.t, a.tenant);
    let bad_request = StatusCode::BAD_REQUEST;
    for (what, field, value) in [
        ("counter", "counter", json!(upload.list.counter + 1)),
        ("epoch", "vault_key_epoch", json!(1)),
        ("members", "active_devices", json!([a.t])),
        ("members", "active_devices", json!([a.t, n, Uuid::new_v4()])),
    ] {
        let mut body = upload.body(proof);
        body[field] = value;
        assert_eq!(a.put(&a.tokens, body).await.0, bad_request, "{what}");
    }
    // Another list beside the proof: T signed the digest of its own list. A digest sent along
    // with the request is ignored.
    let mut other = upload.body(proof);
    other["device_list"]["devices"][1]["label"] = json!("Changed");
    other["roster_digest"] = json!(B64.encode(upload.digest()));
    assert_eq!(a.put(&a.tokens, other).await.0, StatusCode::FORBIDDEN);
    // Another signature beside the proof.
    let mut other = upload.body(proof);
    other["signature"] = json!(B64.encode([8u8; 64]));
    assert_eq!(a.put(&a.tokens, other).await.0, StatusCode::FORBIDDEN);
    // The list must name the new device with the key it gave, and name the signer.
    let mut other = upload.body(proof);
    other["paired_device"]["ed25519_pub"] = json!(B64.encode(public(Uuid::new_v4())));
    assert_eq!(a.put(&a.tokens, other).await.0, bad_request);
    let mut twice = upload.list.clone();
    twice.devices.push(entry(n));
    let mut other = upload.body(proof);
    other["device_list"] = serde_json::to_value(&twice).unwrap();
    other["active_devices"] = json!([a.t, n, n]);
    assert_eq!(a.put(&a.tokens, other).await.0, bad_request);
    // Signed properly, so that only the missing signer refuses it.
    let mut without_t = a.upload_for(a.t, n, p).await;
    without_t.list.devices.retain(|d| d.client_id != a.t);
    let signed = without_t.body(without_t.proof(a.t, a.tenant));
    assert_eq!(a.put(&a.tokens, signed).await.0, StatusCode::FORBIDDEN);
    // A field missing.
    let mut other = upload.body(proof);
    other.as_object_mut().unwrap().remove("pair_handshake");
    assert_eq!(a.put(&a.tokens, other).await.0, bad_request);

    // Nothing above changed anything.
    assert_eq!(r.status(n).await, None);
    assert_eq!(a.counter().await, 0);
    assert_eq!(a.put(&a.tokens, upload.body(proof)).await.0, StatusCode::OK);
}

/// T's own key signs the enrolment, for the open permission of the sign-in that calls.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn an_upload_needs_the_callers_key_and_its_open_permission() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let (t2, t2_tokens) = a.second_device().await;
    let n = Uuid::new_v4();
    let ended = StatusCode::CONFLICT;

    // Never opened.
    let never = Pairing::new();
    let (status, v) = a.enrol(&a.tokens, a.t, n, never).await;
    assert_eq!(
        (status, v["code"].as_str()),
        (ended, Some("pair_session_ended"))
    );
    // Opened by another device.
    let theirs = Pairing::new();
    assert_eq!(a.open(&t2_tokens, &theirs).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, theirs).await.0, ended);
    // Opened by another sign-in of the same device.
    let other_sign_in = a.sign_in(a.t).await;
    let mine = Pairing::new();
    assert_eq!(a.open(&other_sign_in, &mine).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, mine).await.0, ended);
    // A proof by another device, or naming another approver.
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let upload = a.upload_for(a.t, n, p).await;
    let forbidden = StatusCode::FORBIDDEN;
    assert_eq!(
        a.put(&a.tokens, upload.body(upload.proof(t2, a.tenant)))
            .await
            .0,
        forbidden
    );
    let as_t2 = Upload {
        approver: t2,
        ..a.upload_for(a.t, n, p).await
    };
    assert_eq!(
        a.put(&a.tokens, as_t2.body(as_t2.proof(t2, a.tenant)))
            .await
            .0,
        forbidden
    );
    let other_tenant = upload.proof(a.t, Uuid::new_v4());
    assert_eq!(
        a.put(&a.tokens, upload.body(other_tenant)).await.0,
        forbidden
    );
    // Older than 10 minutes.
    r.age(a.tenant, "opened_at", 601).await;
    assert_eq!(
        a.put(&a.tokens, upload.body(upload.proof(a.t, a.tenant)))
            .await
            .0,
        ended
    );
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let upload = a.upload_for(a.t, n, p).await;
    // A sign-in that ran out after the session opened, while its access token still works.
    sqlx::query("UPDATE refresh_tokens SET expires_at = now() WHERE client_id = $1")
        .bind(a.t)
        .execute(&r.owner)
        .await
        .unwrap();
    let (status, _) = a
        .put(&a.tokens, upload.body(upload.proof(a.t, a.tenant)))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(r.status(n).await, None, "nothing was added");
    // With the session still open and a live sign-in, it works.
    let fresh = a.sign_in(a.t).await;
    let p = Pairing::new();
    assert_eq!(a.open(&fresh, &p).await, StatusCode::OK);
    let (status, v) = a.enrol(&fresh, a.t, n, p).await;
    assert_eq!(status, StatusCode::OK, "{v}");
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_paired_device_is_the_only_one_an_upload_makes_active() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let waiting = Uuid::new_v4();
    a.sign_in(waiting).await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let mut upload = a.upload_for(a.t, n, p).await;
    upload.list.devices.push(entry(waiting));
    let (status, _) = a
        .put(&a.tokens, upload.body(upload.proof(a.t, a.tenant)))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(r.status(waiting).await.as_deref(), Some("pending"));
    assert_eq!(r.status(n).await, None);
    // Nor itself, which already has a sign-in.
    let mut upload = a.upload_for(a.t, a.t, p).await;
    upload.list = a.next_list(&[]).await;
    let body = upload.body(upload.proof(a.t, a.tenant));
    assert_eq!(a.put(&a.tokens, body).await.0, StatusCode::FORBIDDEN);
}

/// Never together with a removal, and never on the recovery path.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn pairing_comes_neither_with_a_removal_nor_from_a_recovering_device() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let (t2, _) = a.second_device().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let mut upload = a.upload_for(a.t, n, p).await;
    upload.list.devices.retain(|d| d.client_id != t2);
    let mut body = upload.body(upload.proof(a.t, a.tenant));
    body["revoked_devices"] = json!([t2]);
    body["current_auth_key"] = json!(a.auth_key);
    assert_eq!(a.put(&a.tokens, body).await.0, StatusCode::FORBIDDEN);
    assert_eq!(r.status(t2).await.as_deref(), Some("active"));
    assert_eq!(r.status(n).await, None);

    // A device on the recovery path (A7) with a permission. Only a hand-made row can hold
    // both: recovery deletes the account's permissions, and only an approved device opens
    // one. Its gate lets it make no device active but itself, which refuses this.
    sqlx::query(
        "UPDATE devices SET status = 'pending', recovery_grant_at = now() WHERE client_id = $1",
    )
    .bind(a.t)
    .execute(&r.owner)
    .await
    .unwrap();
    let mut upload = a.upload_for(a.t, n, p).await;
    upload.list.devices.push(entry(a.t));
    upload.list.devices.retain(|d| d.client_id != t2);
    upload.list.devices.push(entry(t2));
    let body = upload.body(upload.proof(a.t, a.tenant));
    assert_eq!(a.put(&a.tokens, body).await.0, StatusCode::FORBIDDEN);
    assert_eq!(r.status(n).await, None);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn another_accounts_device_or_another_key_is_refused_by_name() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let b = r.signup().await;
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let (status, v) = a.enrol(&a.tokens, a.t, b.t, p).await;
    assert_eq!(
        (status, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("device_other_account"))
    );
    assert_eq!(r.status(b.t).await.as_deref(), Some("active"));

    let mine = Uuid::new_v4();
    a.sign_in(mine).await;
    sqlx::query("UPDATE devices SET ed25519_pub = $2 WHERE client_id = $1")
        .bind(mine)
        .bind(public(Uuid::new_v4()).as_slice())
        .execute(&r.owner)
        .await
        .unwrap();
    let (status, v) = a.enrol(&a.tokens, a.t, mine, p).await;
    assert_eq!(
        (status, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("device_key_mismatch"))
    );
    assert_eq!(r.status(mine).await.as_deref(), Some("pending"));
}

/// PC11: a device removed after the pairing started is not added by it. A pairing started after
/// the removal may add it again.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_device_removed_after_the_pairing_started_is_not_added() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    a.pair(n).await;
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let (status, v) = a.remove(&a.tokens, n).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let (status, v) = a.enrol(&a.tokens, a.t, n, p).await;
    assert_eq!(
        (status, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("pair_device_removed"))
    );
    assert_eq!(r.status(n).await.as_deref(), Some("revoked"));

    let again = Pairing::new();
    assert_eq!(a.open(&a.tokens, &again).await, StatusCode::OK);
    let (status, v) = a.enrol(&a.tokens, a.t, n, again).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(a.finish(n, &again).await.0, StatusCode::OK);
}

// ------------------------------------------------------------------------ the sign-in

/// Every refusal is the same 401, and leaves the permission for the right sign-in.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_one_sign_in_needs_the_device_key_the_handshake_and_the_time() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    let finish = |body: Value| r.call("POST", "/auth/pair/finish", None, None, body);

    let wrong_key = a.finish_body(n, &p, Uuid::new_v4());
    let other_handshake = Pairing {
        handshake: [0u8; 32],
        ..p
    };
    let mut other_email = a.finish_body(n, &p, n);
    other_email["email"] = json!("nobody@example.com");
    let refusals = [
        ("signed with another key", wrong_key),
        ("signed by T", a.finish_body(n, &p, a.t)),
        ("another handshake", a.finish_body(n, &other_handshake, n)),
        ("another device", a.finish_body(a.t, &p, a.t)),
        ("another session", a.finish_body(n, &Pairing::new(), n)),
        ("an unknown email", other_email),
    ];
    let mut answers = Vec::new();
    for (what, body) in refusals {
        let (status, v) = finish(body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{what}");
        answers.push(v);
    }
    assert!(
        answers.windows(2).all(|w| w[0] == w[1]),
        "one answer for every refusal"
    );
    assert_eq!(r.rows(a.tenant).await, [("enrolled".to_string(), Some(n))]);

    // A permission that no upload has used yet.
    let open = Pairing::new();
    assert_eq!(a.open(&a.tokens, &open).await, StatusCode::OK);
    assert_eq!(a.finish(n, &open).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(a.finish(n, &p).await.0, StatusCode::OK);

    // Ten minutes after the enrolment.
    let (late, q) = (Uuid::new_v4(), Pairing::new());
    assert_eq!(a.open(&a.tokens, &q).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, late, q).await.0, StatusCode::OK);
    r.age(a.tenant, "enrolled_at", 601).await;
    assert_eq!(a.finish(late, &q).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn two_sign_ins_at_once_give_one_device_one_set_of_tokens() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    let (one, two) = tokio::join!(a.finish(n, &p), a.finish(n, &p));
    let mut statuses = [one.0, two.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::UNAUTHORIZED]);
    let (families,): (i64,) =
        sqlx::query_as("SELECT count(DISTINCT family_id) FROM refresh_tokens WHERE client_id = $1")
            .bind(n)
            .fetch_one(&r.owner)
            .await
            .unwrap();
    assert_eq!(families, 1);
}

// ------------------------------------------------------------------------ pairing and Decline

/// PC23: a declined device can be paired, which clears the decline, and an ordinary approval
/// of a third device afterwards succeeds. An ordinary approval of the declined one is refused.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_declined_device_can_be_paired_and_later_approvals_still_work() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let waiting = a.sign_in(n).await;
    let request = a.request_of(n).await;
    let (status, v) = a.decline(&a.tokens, n, request).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert!(a.is_declined(n).await);
    assert_eq!(a.renew(&waiting).await, StatusCode::UNAUTHORIZED);

    let list = a.next_list(&[n]).await;
    let approval = json!({
        "device_list": serde_json::to_value(&list).unwrap(),
        "signature": B64.encode([5u8; 64]), "counter": list.counter, "vault_key_epoch": 0,
        "active_devices": list.devices.iter().map(|d| d.client_id).collect::<Vec<_>>()
    });
    let (status, v) = a.put(&a.tokens, approval).await;
    assert_eq!(
        (status, &v["code"]),
        (StatusCode::CONFLICT, &json!("device_declined"))
    );

    a.pair(n).await;
    assert_eq!(r.status(n).await.as_deref(), Some("active"));
    assert!(!a.is_declined(n).await);
    // Approves a third device the ordinary way, and checks that it worked.
    a.second_device().await;
}

/// A decline and the pairing upload for the same waiting device, in both orders (§15.10). Both
/// take the roster row first, so one waits for the other. A decline that commits first doesn't
/// stop the pairing, which may add a declined device; one that comes second finds the device
/// approved. Either way N is added once, its row and the list agree, and its sign-in works.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_decline_during_the_enrolment_leaves_the_device_added() {
    for decline_first in [true, false] {
        let r = Relay::new().await;
        let a = r.signup().await;
        let n = Uuid::new_v4();
        let waiting = a.sign_in(n).await;
        let request = a.request_of(n).await;
        let p = Pairing::new();
        assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
        let upload = a.upload_for(a.t, n, p).await;
        let body = upload.body(upload.proof(a.t, a.tenant));
        let before = a.counter().await;

        let decline = a.decline(&a.tokens, n, request);
        let enrol = a.put(&a.tokens, body);
        let ((declined, d), (enrolled, v)) = if decline_first {
            in_order!(a, ROSTER, a.tenant, decline, enrol)
        } else {
            let (e, d) = in_order!(a, ROSTER, a.tenant, enrol, decline);
            (d, e)
        };
        assert_eq!(enrolled, StatusCode::OK, "{decline_first}: {v}");
        if decline_first {
            assert_eq!(declined, StatusCode::OK, "{d}");
            assert_eq!(a.renew(&waiting).await, StatusCode::UNAUTHORIZED);
        } else {
            assert_eq!(
                (declined, &d["code"]),
                (StatusCode::CONFLICT, &json!("already_approved"))
            );
        }
        assert_eq!(r.status(n).await.as_deref(), Some("active"));
        assert!(!a.is_declined(n).await);
        assert_eq!(a.counter().await, before + 1);
        assert_eq!(r.rows(a.tenant).await, [("enrolled".to_string(), Some(n))]);
        let (status, v) = a.finish(n, &p).await;
        assert_eq!(status, StatusCode::OK, "{decline_first}: {v}");
    }
}

/// After the upload has added N, before and after its sign-in, a decline is refused as for any
/// approved device, and changes nothing.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_decline_after_the_enrolment_is_refused() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    a.sign_in(n).await;
    let request = a.request_of(n).await;
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let (status, v) = a.enrol(&a.tokens, a.t, n, p).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let (status, v) = a.decline(&a.tokens, n, request.clone()).await;
    assert_eq!(
        (status, &v["code"]),
        (StatusCode::CONFLICT, &json!("already_approved"))
    );
    let (status, tokens) = a.finish(n, &p).await;
    assert_eq!(status, StatusCode::OK, "{tokens}");
    let (status, v) = a.decline(&a.tokens, n, request).await;
    assert_eq!(
        (status, &v["code"]),
        (StatusCode::CONFLICT, &json!("already_approved"))
    );
    assert_eq!(r.status(n).await.as_deref(), Some("active"));
    assert_eq!(a.renew(&tokens).await, StatusCode::OK);
}

// ------------------------------------------------------------------------ the password check

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_password_is_checked_only_for_the_device_in_the_session() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let (_, t2_tokens) = a.second_device().await;
    let p = Pairing::new();
    let check = |tokens: &Value, key: &str, session: &[u8; 16]| {
        let body = json!({ "auth_key": key });
        let token = access(tokens).to_string();
        let session = *session;
        let r = r.clone();
        async move {
            r.call("POST", "/pair/password", Some(&token), Some(&session), body)
                .await
        }
    };
    assert_eq!(
        check(&a.tokens, &a.auth_key, &p.session).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let (status, v) = check(&a.tokens, &a.auth_key, &p.session).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["wrapped_vault_key_password"], B64.encode([1u8; 105]));
    let wrong = B64.encode([8u8; 32]);
    let (status, v) = check(&a.tokens, &wrong, &p.session).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["code"], "wrong_password");
    // Another device of the account, or another sign-in of the same device.
    assert_eq!(
        check(&t2_tokens, &a.auth_key, &p.session).await.0,
        StatusCode::NOT_FOUND
    );
    let other = a.sign_in(a.t).await;
    assert_eq!(
        check(&other, &a.auth_key, &p.session).await.0,
        StatusCode::NOT_FOUND
    );
    // Once it has been used to add a device, or after ten minutes.
    let n = Uuid::new_v4();
    assert_eq!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    assert_eq!(
        check(&a.tokens, &a.auth_key, &p.session).await.0,
        StatusCode::NOT_FOUND
    );
    let late = Pairing::new();
    assert_eq!(a.open(&a.tokens, &late).await, StatusCode::OK);
    r.age(a.tenant, "opened_at", 601).await;
    assert_eq!(
        check(&a.tokens, &a.auth_key, &late.session).await.0,
        StatusCode::NOT_FOUND
    );
}

/// Without a valid sign-in the answer is the usual 401, right password or wrong, so only a
/// caller who is signed in learns that a password was wrong.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_wrong_password_is_told_apart_only_after_the_token_is_checked() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let keys = yapstack_server::jwt::JwtKeys::new(SECRET.as_bytes());
    let mut claims = keys.verify_access(access(&a.tokens)).unwrap();
    claims.iat -= 3600;
    claims.exp -= 3600;
    let expired = jsonwebtoken::encode(
        &jsonwebtoken::Header::default(),
        &claims,
        &jsonwebtoken::EncodingKey::from_secret(SECRET.as_bytes()),
    )
    .unwrap();
    let wrong = B64.encode([8u8; 32]);
    for key in [&a.auth_key, &wrong] {
        for token in [Some(expired.as_str()), Some("not-a-token"), None] {
            let body = json!({ "auth_key": key });
            let (status, v) = r
                .call("POST", "/pair/password", token, Some(&p.session), body)
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{token:?} {v}");
            assert_eq!(v["code"], "unauthorized", "{token:?}");
        }
    }
    let body = json!({ "auth_key": wrong });
    let (status, v) = r
        .call(
            "POST",
            "/pair/password",
            Some(access(&a.tokens)),
            Some(&p.session),
            body,
        )
        .await;
    assert_eq!(
        (status, &v["code"]),
        (StatusCode::FORBIDDEN, &json!("wrong_password"))
    );
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_password_check_has_the_sign_in_limit() {
    let r = Relay::with_login_limit(2).await;
    let a = r.signup().await;
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let wrong = json!({ "auth_key": B64.encode([8u8; 32]) });
    let mut statuses = Vec::new();
    for _ in 0..3 {
        let (status, _) = r
            .call(
                "POST",
                "/pair/password",
                Some(access(&a.tokens)),
                Some(&p.session),
                wrong.clone(),
            )
            .await;
        statuses.push(status);
    }
    // The one sign-in is limited per address like a password sign-in.
    let finish = json!({
        "email": a.email, "session_id": hex::encode(p.session),
        "client_id": Uuid::new_v4(), "proof": B64.encode([0u8; 64])
    });
    let mut finishes = Vec::new();
    for _ in 0..3 {
        finishes.push(
            r.call("POST", "/auth/pair/finish", None, None, finish.clone())
                .await
                .0,
        );
    }
    assert_eq!(
        finishes.last(),
        Some(&StatusCode::TOO_MANY_REQUESTS),
        "{finishes:?}"
    );
    assert_eq!(
        statuses,
        [
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
            StatusCode::TOO_MANY_REQUESTS
        ],
    );
}

// ------------------------------------------------------------------------ what ends a permission

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn signing_out_or_a_reused_refresh_token_ends_the_open_permission() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    a.sign_out(&a.tokens).await;
    assert!(r.rows(a.tenant).await.is_empty());
    // The access token still works for a while, but not for this.
    assert_ne!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    assert_eq!(r.status(n).await, None);

    // A refresh token used twice ends its sign-in, and the open row with it. Another sign-in's
    // row stays.
    let (t2, fresh) = a.second_device().await;
    let kept = Pairing::new();
    assert_eq!(a.open(&fresh, &kept).await, StatusCode::OK);
    let stolen = a.sign_in(a.t).await;
    let theirs = Pairing::new();
    assert_eq!(a.open(&stolen, &theirs).await, StatusCode::OK);
    // Once the token it was exchanged for is renewed too: until then it could be a lost reply.
    let body = json!({ "refresh_token": stolen["refresh_token"] });
    let (_, next) = r.call("POST", "/auth/refresh", None, None, body).await;
    assert_eq!(a.renew(&next).await, StatusCode::OK);
    assert_eq!(a.renew(&stolen).await, StatusCode::UNAUTHORIZED);
    assert_eq!(r.rows(a.tenant).await, [("open".to_string(), None)]);
    assert_eq!(a.enrol(&fresh, t2, n, kept).await.0, StatusCode::OK);
    // An enrolled row is N's, and its approver signing out doesn't take it away.
    a.sign_out(&fresh).await;
    assert_eq!(a.finish(n, &kept).await.0, StatusCode::OK);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_password_change_or_a_recovery_ends_every_permission_of_the_account() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let b = r.signup().await;
    let theirs = Pairing::new();
    assert_eq!(b.open(&b.tokens, &theirs).await, StatusCode::OK);
    let n = Uuid::new_v4();
    let enrolled = Pairing::new();
    assert_eq!(a.open(&a.tokens, &enrolled).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, enrolled).await.0, StatusCode::OK);
    let open = Pairing::new();
    assert_eq!(a.open(&a.tokens, &open).await, StatusCode::OK);
    assert_eq!(a.change_password(&a.tokens).await, StatusCode::OK);
    assert!(r.rows(a.tenant).await.is_empty());
    assert_eq!(a.finish(n, &enrolled).await.0, StatusCode::UNAUTHORIZED);
    let (status, v) = a.enrol(&a.tokens, a.t, Uuid::new_v4(), open).await;
    assert_eq!(v["code"], "pair_session_ended", "{status}");
    assert_eq!(
        r.rows(b.tenant).await.len(),
        1,
        "another account's row stays"
    );

    let again = Pairing::new();
    assert_eq!(a.open(&a.tokens, &again).await, StatusCode::OK);
    assert_eq!(a.recover(Uuid::new_v4()).await, StatusCode::OK);
    assert!(r.rows(a.tenant).await.is_empty());
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn removing_t_or_n_ends_their_permissions() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let (t2, t2_tokens) = a.second_device().await;
    // T2's open row goes when T removes T2.
    let p2 = Pairing::new();
    assert_eq!(a.open(&t2_tokens, &p2).await, StatusCode::OK);
    // N's enrolled row goes when T removes N before it signs in.
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    let mine = Pairing::new();
    assert_eq!(a.open(&a.tokens, &mine).await, StatusCode::OK);
    assert_eq!(a.remove(&a.tokens, t2).await.0, StatusCode::OK);
    assert_eq!(r.rows(a.tenant).await.len(), 2);
    assert_eq!(a.remove(&a.tokens, n).await.0, StatusCode::OK);
    assert_eq!(
        r.rows(a.tenant).await,
        [("open".to_string(), None)],
        "only T's open row"
    );
    // Ending the session itself takes only the open row.
    let (status, _) = r
        .call(
            "DELETE",
            "/pair/session",
            Some(access(&a.tokens)),
            Some(&mine.session),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(r.rows(a.tenant).await.is_empty());
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn ending_the_session_leaves_an_enrolled_device_its_sign_in() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    let (status, _) = r
        .call(
            "DELETE",
            "/pair/session",
            Some(access(&a.tokens)),
            Some(&p.session),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(a.finish(n, &p).await.0, StatusCode::OK);
}

// ------------------------------------------------------------------------ cleanup and restarts

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn expired_permissions_are_deleted_and_ids_in_use_are_never_taken_over() {
    // A database of its own: every other test's relay sweeps the shared one as it starts, and
    // would delete the rows aged here.
    let admin = db::connect(&database_url()).await.unwrap();
    // First, because migrating either database alters the role that both share.
    db::migrate(&admin).await.unwrap();
    let name = format!("yapstack_pairing_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&admin)
        .await
        .unwrap();
    let url = format!("{}/{name}", database_url().rsplit_once('/').unwrap().0);
    let r = Relay::at(&url, 1000).await;
    let a = r.signup().await;
    let b = r.signup().await;
    let old = Pairing::new();
    assert_eq!(a.open(&a.tokens, &old).await, StatusCode::OK);
    let (_, t2_tokens) = a.second_device().await;
    let other = Pairing::new();
    assert_eq!(a.open(&t2_tokens, &other).await, StatusCode::OK);
    let bs = Pairing::new();
    assert_eq!(b.open(&b.tokens, &bs).await, StatusCode::OK);
    for tenant in [a.tenant, b.tenant] {
        r.age(tenant, "opened_at", 660).await;
    }
    // Opening a session clears the account's expired rows, the device's own open row and no
    // other account's.
    let fresh = Pairing::new();
    assert_eq!(a.open(&a.tokens, &fresh).await, StatusCode::OK);
    assert_eq!(r.rows(a.tenant).await.len(), 1);
    assert_eq!(r.rows(b.tenant).await.len(), 1);
    // The hourly sweep, as the restricted role, clears every account's.
    let swept: i64 = sqlx::query_scalar("SELECT yapstack_sweep_pair_permissions()")
        .fetch_one(&r.st.pool)
        .await
        .unwrap();
    assert!(swept >= 1);
    assert!(r.rows(b.tenant).await.is_empty());
    assert_eq!(r.rows(a.tenant).await.len(), 1, "a live row stays");
    let (direct,): (i64,) = sqlx::query_as("SELECT count(*) FROM pair_permissions")
        .fetch_one(&r.st.pool)
        .await
        .unwrap();
    assert_eq!(
        direct, 0,
        "outside a tenant the restricted role sees no rows"
    );

    // An id another account holds is refused, not taken over, though this account can't see it.
    let held = Pairing::new();
    assert_eq!(b.open(&b.tokens, &held).await, StatusCode::OK);
    let (_, t3_tokens) = a.second_device().await;
    assert_eq!(a.open(&t3_tokens, &held).await, StatusCode::CONFLICT);
    assert_eq!(r.rows(b.tenant).await.len(), 1);
    sqlx::query(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .execute(&admin)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn pairing_carries_on_after_a_relay_restart() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let a = Account {
        relay: r.restarted(),
        ..a
    };
    assert_eq!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    let a = Account {
        relay: a.r().restarted(),
        ..a
    };
    assert_eq!(a.finish(n, &p).await.0, StatusCode::OK);

    // An id another account opened before the restart is still refused, though the mailbox
    // forgot it.
    let b = r.signup().await;
    let held = Pairing::new();
    assert_eq!(b.open(&b.tokens, &held).await, StatusCode::OK);
    let a = Account {
        relay: a.r().restarted(),
        ..a
    };
    assert_eq!(a.open(&a.tokens, &held).await, StatusCode::CONFLICT);
}

/// Each reply can be lost: the device asks again and ends up paired or told why not.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_lost_reply_at_each_step() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    // Opening: the same id again is refused, as in the mailbox. A new id replaces the
    // device's row.
    let lost = Pairing::new();
    assert_eq!(a.open(&a.tokens, &lost).await, StatusCode::OK);
    assert_eq!(a.open(&a.tokens, &lost).await, StatusCode::CONFLICT);
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(r.rows(a.tenant).await.len(), 1);
    // The upload: sending it again is refused as stale, and N can still sign in.
    let upload = a.upload_for(a.t, n, p).await;
    let body = upload.body(upload.proof(a.t, a.tenant));
    assert_eq!(a.put(&a.tokens, body.clone()).await.0, StatusCode::OK);
    assert_eq!(a.put(&a.tokens, body).await.0, StatusCode::CONFLICT);
    // The sign-in: asking again is refused. N is approved, so T can pair it again.
    assert_eq!(a.finish(n, &p).await.0, StatusCode::OK);
    assert_eq!(a.finish(n, &p).await.0, StatusCode::UNAUTHORIZED);
    let again = Pairing::new();
    assert_eq!(a.open(&a.tokens, &again).await, StatusCode::OK);
    let mut upload = a.upload_for(a.t, n, again).await;
    upload.list.devices.pop();
    let (status, v) = a
        .put(&a.tokens, upload.body(upload.proof(a.t, a.tenant)))
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(a.finish(n, &again).await.0, StatusCode::OK);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn one_permission_adds_one_device() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let (n1, n2) = (Uuid::new_v4(), Uuid::new_v4());
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n1, p).await.0, StatusCode::OK);
    let (status, v) = a.enrol(&a.tokens, a.t, n2, p).await;
    assert_eq!(
        (status, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("pair_session_ended"))
    );
    assert_eq!(r.status(n2).await, None, "left as it was before");

    // Two at once.
    let q = Pairing::new();
    assert_eq!(a.open(&a.tokens, &q).await, StatusCode::OK);
    let (n3, n4) = (Uuid::new_v4(), Uuid::new_v4());
    let (one, two) = (
        a.upload_for(a.t, n3, q).await,
        a.upload_for(a.t, n4, q).await,
    );
    let (one, two) = tokio::join!(
        a.put(&a.tokens, one.body(one.proof(a.t, a.tenant))),
        a.put(&a.tokens, two.body(two.proof(a.t, a.tenant)))
    );
    let mut statuses = [one.0, two.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
}

// ------------------------------------------------------------------------ lock order and races

/// The user row is taken before anything else: an upload or a sign-in waiting for it holds
/// neither the roster nor a device.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn an_upload_and_the_sign_in_wait_at_the_user_row_first() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let upload = a.upload_for(a.t, n, p).await;
    let body = upload.body(upload.proof(a.t, a.tenant));

    let free = |sql: &'static str, id: Uuid| {
        let owner = r.owner.clone();
        async move {
            let mut tx = owner.begin().await.unwrap();
            let got = sqlx::query(sql).bind(id).execute(&mut *tx).await.is_ok();
            tx.rollback().await.unwrap();
            got
        }
    };
    let (held, pid) = hold(&r.owner, USER_OF, a.t).await;
    let put = a.put(&a.tokens, body);
    let check = async {
        wait_for_queue(&r.owner, pid, 1).await;
        let roster = "SELECT 1 FROM device_roster WHERE workspace_id = $1 FOR UPDATE NOWAIT";
        let device = "SELECT 1 FROM devices WHERE client_id = $1 FOR UPDATE NOWAIT";
        let free_now = (free(roster, a.tenant).await, free(device, a.t).await);
        held.commit().await.unwrap();
        free_now
    };
    let ((status, v), free_now) = tokio::join!(put, check);
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(
        free_now,
        (true, true),
        "the upload held the roster or a device"
    );

    let (held, pid) = hold(&r.owner, USER_OF, a.t).await;
    let finish = a.finish(n, &p);
    let check = async {
        wait_for_queue(&r.owner, pid, 1).await;
        let device = "SELECT 1 FROM devices WHERE client_id = $1 FOR UPDATE NOWAIT";
        let free_now = free(device, n).await;
        held.commit().await.unwrap();
        free_now
    };
    let ((status, _), free_now) = tokio::join!(finish, check);
    assert_eq!(status, StatusCode::OK);
    assert!(free_now, "the sign-in held N's device row");
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_sign_in_against_a_password_change_in_both_orders() {
    let r = Relay::new().await;
    // Sign-in first: N gets tokens, and the change then ends them.
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    let ((finished, tokens), changed) = in_order!(
        a,
        USER_OF,
        a.t,
        a.finish(n, &p),
        a.change_password(&a.tokens)
    );
    assert_eq!((finished, changed), (StatusCode::OK, StatusCode::OK));
    assert_eq!(a.renew(&tokens).await, StatusCode::UNAUTHORIZED);
    // Change first: the sign-in is refused.
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    let (changed, (finished, _)) = in_order!(
        a,
        USER_OF,
        a.t,
        a.change_password(&a.tokens),
        a.finish(n, &p)
    );
    assert_eq!(
        (changed, finished),
        (StatusCode::OK, StatusCode::UNAUTHORIZED)
    );
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_sign_in_against_a_removal_in_both_orders() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    let ((finished, tokens), (removed, _)) =
        in_order!(a, DEVICE, n, a.finish(n, &p), a.remove(&a.tokens, n));
    assert_eq!((finished, removed), (StatusCode::OK, StatusCode::OK));
    assert_eq!(a.renew(&tokens).await, StatusCode::UNAUTHORIZED);

    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    let ((removed, _), (finished, _)) =
        in_order!(a, DEVICE, n, a.remove(&a.tokens, n), a.finish(n, &p));
    assert_eq!(
        (removed, finished),
        (StatusCode::OK, StatusCode::UNAUTHORIZED)
    );
}

/// A password change from another device ends T's sign-in and the permission. An upload that
/// came first stays, and N's sign-in is then refused.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_upload_against_a_password_change_in_both_orders() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let (_, t2_tokens) = a.second_device().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let upload = a.upload_for(a.t, n, p).await;
    let body = upload.body(upload.proof(a.t, a.tenant));
    let ((uploaded, _), changed) = in_order!(
        a,
        USER_OF,
        a.t,
        a.put(&a.tokens, body),
        a.change_password(&t2_tokens)
    );
    assert_eq!((uploaded, changed), (StatusCode::OK, StatusCode::OK));
    assert_eq!(a.finish(n, &p).await.0, StatusCode::UNAUTHORIZED);

    let a = r.signup().await;
    let (_, t2_tokens) = a.second_device().await;
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let n = Uuid::new_v4();
    let upload = a.upload_for(a.t, n, p).await;
    let body = upload.body(upload.proof(a.t, a.tenant));
    let (changed, (uploaded, _)) = in_order!(
        a,
        USER_OF,
        a.t,
        a.change_password(&t2_tokens),
        a.put(&a.tokens, body)
    );
    assert_eq!(changed, StatusCode::OK);
    assert_ne!(uploaded, StatusCode::OK);
    assert_eq!(r.status(n).await, None);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_upload_and_the_sign_in_against_a_recovery_in_both_orders() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let upload = a.upload_for(a.t, n, p).await;
    let body = upload.body(upload.proof(a.t, a.tenant));
    let ((uploaded, _), recovered) = in_order!(
        a,
        USER_OF,
        a.t,
        a.put(&a.tokens, body),
        a.recover(Uuid::new_v4())
    );
    assert_eq!((uploaded, recovered), (StatusCode::OK, StatusCode::OK));
    assert_eq!(a.finish(n, &p).await.0, StatusCode::UNAUTHORIZED);

    let a = r.signup().await;
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let n = Uuid::new_v4();
    let upload = a.upload_for(a.t, n, p).await;
    let body = upload.body(upload.proof(a.t, a.tenant));
    let (recovered, (uploaded, v)) = in_order!(
        a,
        USER_OF,
        a.t,
        a.recover(Uuid::new_v4()),
        a.put(&a.tokens, body)
    );
    assert_eq!(recovered, StatusCode::OK);
    assert_eq!(v["code"], "pair_session_ended", "{uploaded}");

    // The sign-in, both ways.
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    assert_eq!(a.enrol(&a.tokens, a.t, n, p).await.0, StatusCode::OK);
    let ((finished, _), recovered) =
        in_order!(a, USER_OF, a.t, a.finish(n, &p), a.recover(Uuid::new_v4()));
    assert_eq!((finished, recovered), (StatusCode::OK, StatusCode::OK));
    let n = Uuid::new_v4();
    let p = Pairing::new();
    let fresh = a.sign_in(a.t).await;
    assert_eq!(a.open(&fresh, &p).await, StatusCode::OK);
    assert_eq!(a.enrol(&fresh, a.t, n, p).await.0, StatusCode::OK);
    let (recovered, (finished, _)) =
        in_order!(a, USER_OF, a.t, a.recover(Uuid::new_v4()), a.finish(n, &p));
    assert_eq!(
        (recovered, finished),
        (StatusCode::OK, StatusCode::UNAUTHORIZED)
    );
}

/// T removed by another device while its upload waits: one of the two wins on the roster, and
/// the other is refused as stale.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_upload_against_removing_t_in_both_orders() {
    let r = Relay::new().await;
    for t_first in [true, false] {
        let a = r.signup().await;
        let (_, t2_tokens) = a.second_device().await;
        let n = Uuid::new_v4();
        let p = Pairing::new();
        assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
        let upload = a.upload_for(a.t, n, p).await;
        let body = upload.body(upload.proof(a.t, a.tenant));
        let roster = "SELECT 1 FROM device_roster WHERE workspace_id = $1 FOR UPDATE";
        let ((uploaded, _), (removed, _)) = if t_first {
            in_order!(
                a,
                roster,
                a.tenant,
                a.put(&a.tokens, body),
                a.remove(&t2_tokens, a.t)
            )
        } else {
            let (removed, uploaded) = in_order!(
                a,
                roster,
                a.tenant,
                a.remove(&t2_tokens, a.t),
                a.put(&a.tokens, body)
            );
            (uploaded, removed)
        };
        // The loser is refused: as stale, or as no longer approved.
        if t_first {
            assert_eq!((uploaded, removed), (StatusCode::OK, StatusCode::CONFLICT));
        } else {
            assert_eq!(removed, StatusCode::OK);
            assert!([StatusCode::CONFLICT, StatusCode::FORBIDDEN].contains(&uploaded));
        }
        if !t_first {
            assert_eq!(r.status(n).await, None);
            assert!(r.rows(a.tenant).await.is_empty());
        }
    }
}

// ------------------------------------------------------------------------ the mailbox reader

/// A message is read up to 4 KiB and no further: a body that never ends is refused after a few
/// chunks, not read to its end.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_message_reader_stops_at_4_kib() {
    let r = Relay::new().await;
    let pulled = Arc::new(AtomicUsize::new(0));
    let counter = pulled.clone();
    let chunks = futures_util::stream::iter(0..10_000).map(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![0u8; 1024]))
    });
    let request = Request::builder()
        .method("PUT")
        .uri("/pair/message?slot=1")
        .header(PAIR_SESSION_HEADER, hex::encode([1u8; 16]))
        .body(Body::from_stream(chunks))
        .unwrap();
    let resp = r.app.clone().oneshot(request).await.unwrap();
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(
        pulled.load(Ordering::SeqCst) <= 6,
        "{} chunks read",
        pulled.load(Ordering::SeqCst)
    );
}

/// The upload takes the devices of its list before the permission, as sign-out and opening a
/// session take the caller's device before they end one. Otherwise each holds what the other
/// waits for.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn the_upload_holds_the_devices_before_it_waits_for_the_permission() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let upload = a.upload_for(a.t, n, p).await;
    let body = upload.body(upload.proof(a.t, a.tenant));
    let permission = "SELECT 1 FROM pair_permissions WHERE workspace_id = $1 FOR UPDATE";
    let (held, pid) = hold(&r.owner, permission, a.tenant).await;
    let put = a.put(&a.tokens, body);
    let check = async {
        wait_for_queue(&r.owner, pid, 1).await;
        let mut tx = r.owner.begin().await.unwrap();
        let t_free = sqlx::query("SELECT 1 FROM devices WHERE client_id = $1 FOR SHARE NOWAIT")
            .bind(a.t)
            .execute(&mut *tx)
            .await
            .is_ok();
        tx.rollback().await.unwrap();
        held.rollback().await.unwrap();
        t_free
    };
    let ((status, v), t_free) = tokio::join!(put, check);
    assert_eq!(status, StatusCode::OK, "{v}");
    assert!(
        !t_free,
        "the upload waited for the permission without T's device row"
    );
}

/// A password change revokes the tokens before it ends the permissions, the order sign-out and
/// reuse detection use. Otherwise it and a reused refresh token each hold what the other waits
/// for.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_password_change_ends_the_tokens_before_the_permissions() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let (t2, _) = a.second_device().await;
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let token = "SELECT 1 FROM refresh_tokens WHERE client_id = $1 FOR UPDATE";
    let (held, pid) = hold(&r.owner, token, t2).await;
    let change = a.change_password(&a.tokens);
    let check = async {
        wait_for_queue(&r.owner, pid, 1).await;
        let mut tx = r.owner.begin().await.unwrap();
        let free =
            sqlx::query("SELECT 1 FROM pair_permissions WHERE workspace_id = $1 FOR UPDATE NOWAIT")
                .bind(a.tenant)
                .execute(&mut *tx)
                .await
                .is_ok();
        tx.rollback().await.unwrap();
        held.rollback().await.unwrap();
        free
    };
    let (changed, free) = tokio::join!(change, check);
    assert_eq!(changed, StatusCode::OK);
    assert!(
        free,
        "the change held the permissions while it waited for a token"
    );
    assert!(r.rows(a.tenant).await.is_empty());
}

/// A cancel that comes while the upload runs either ends the permission first, and the upload
/// is refused, or waits for it. It never leaves N approved with no permission for its sign-in.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_cancel_during_the_upload_never_leaves_n_without_its_permission() {
    let r = Relay::new().await;
    let a = r.signup().await;
    let n = Uuid::new_v4();
    let p = Pairing::new();
    assert_eq!(a.open(&a.tokens, &p).await, StatusCode::OK);
    let upload = a.upload_for(a.t, n, p).await;
    let body = upload.body(upload.proof(a.t, a.tenant));
    // A cancel that has deleted the row and not yet committed.
    let mut cancel = r.owner.begin().await.unwrap();
    let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(&mut *cancel)
        .await
        .unwrap();
    sqlx::query("DELETE FROM pair_permissions WHERE workspace_id = $1")
        .bind(a.tenant)
        .execute(&mut *cancel)
        .await
        .unwrap();
    let put = a.put(&a.tokens, body);
    let commit = async {
        wait_for_queue(&r.owner, pid, 1).await;
        cancel.commit().await.unwrap();
    };
    let ((status, v), ()) = tokio::join!(put, commit);
    assert_eq!(
        (status, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("pair_session_ended"))
    );
    assert_eq!(r.status(n).await, None);
}
