// SPDX-License-Identifier: AGPL-3.0-only
//! Replacing a part's recording, as existing apps do it: presign, PUT, done, with no call to
//! say the PUT finished. Needs a live Postgres whose role may create databases:
//!
//! ```text
//! DATABASE_URL=postgres://.../yapstack_test cargo test -p yapstack-server --test audio_replace_flow -- --ignored
//! ```

mod support;

use std::borrow::Cow;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chrono::{Duration, Utc};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use support::StubStorage;
use tower::ServiceExt;
use uuid::Uuid;
use yapstack_server::{build_router, db, gc, AppState, Config};

const GRACE: Duration = Duration::days(7);

fn database_url() -> String {
    std::env::var("DATABASE_URL").expect("DATABASE_URL for --ignored tests")
}

/// A sweep covers every tenant in the shared database, and migrations change a role the whole
/// server shares, so these tests take turns.
async fn turn() -> tokio::sync::MutexGuard<'static, ()> {
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    TURN.lock().await
}

struct Relay {
    app: axum::Router,
    pool: PgPool,
    storage: StubStorage,
    cfg: Config,
    token: String,
    tenant: Uuid,
}

impl Relay {
    async fn start() -> Self {
        let pool = db::connect(&database_url()).await.unwrap();
        db::migrate(&pool).await.unwrap();
        Self::on(pool, &database_url()).await
    }

    async fn on(pool: PgPool, url: &str) -> Self {
        let storage = StubStorage::start().await;
        let cfg = Config::from_toml_str(&format!(
            "database_url = \"{url}\"\njwt_secret = \"s\"\nserver_pepper = \"p\"\n\
             [storage]\nendpoint = \"{}\"\nregion = \"us-east-1\"\nbucket = \"yapstack\"\n\
             access_key_id = \"k\"\nsecret_access_key = \"s\"\n",
            storage.endpoint
        ))
        .unwrap();
        let app = build_router(AppState::new(pool.clone(), cfg.clone()));
        let (token, tenant) = signup(&app).await;
        Self {
            app,
            pool,
            storage,
            cfg,
            token,
            tenant,
        }
    }

    async fn presign(&self, part: Uuid, sha: &str) -> Value {
        presign(&self.app, &self.token, part, sha).await
    }

    /// The whole of an app's upload: presign, then PUT unless it's already there.
    async fn upload(&self, part: Uuid, sha: &str) {
        let v = self.presign(part, sha).await;
        assert_eq!(v["already_exists"], false);
        self.storage.put(v["object_key"].as_str().unwrap());
    }

    /// The hash another device is sent to for this part.
    async fn served(&self, part: Uuid) -> String {
        let req = Request::builder()
            .uri(format!("/audio/part/{part}"))
            .header("authorization", format!("Bearer {}", self.token))
            .body(Body::empty())
            .unwrap();
        let resp = self.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FOUND);
        let url = resp.headers()["location"].to_str().unwrap();
        let (_, rest) = url.split_once("/blobs/").unwrap();
        rest[..64].to_string()
    }

    async fn sweep(&self, after: Duration) {
        let storage = self.cfg.storage.as_ref().unwrap();
        gc::run_sweep(&self.pool, storage, GRACE, Utc::now() + after)
            .await
            .unwrap();
    }

    /// Every blob's refcount, after checking each equals the references that exist.
    async fn refcounts(&self) -> Vec<(String, i64)> {
        let mut tx = db::begin_tenant_tx(&self.pool, self.tenant).await.unwrap();
        let rows: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT encode(b.ciphertext_sha256, 'hex'), b.refcount, \
                    (SELECT count(*) FROM audio_objects o \
                     WHERE o.workspace_id = b.workspace_id \
                       AND b.ciphertext_sha256 IN (o.ciphertext_sha256, o.pending_sha256)) \
             FROM audio_blobs b WHERE b.workspace_id = $1 ORDER BY 1",
        )
        .bind(self.tenant)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        rows.into_iter()
            .map(|(hash, refcount, references)| {
                assert_eq!(refcount, references, "refcount of {}", &hash[..4]);
                (hash, refcount)
            })
            .collect()
    }

    /// Hold the one row `sql` locks for this tenant, returning the transaction and its backend.
    async fn hold(&self, sql: &str) -> (sqlx::Transaction<'_, sqlx::Postgres>, i32) {
        let mut tx = db::begin_tenant_tx(&self.pool, self.tenant).await.unwrap();
        let held = sqlx::query(sql)
            .bind(self.tenant)
            .execute(&mut *tx)
            .await
            .unwrap();
        assert_eq!(held.rows_affected(), 1);
        let (pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        (tx, pid)
    }

    /// Start two presigns for one part, let both run until they finish or queue behind
    /// `held`, then release it.
    async fn race(
        &self,
        part: Uuid,
        shas: [&str; 2],
        held: (sqlx::Transaction<'_, sqlx::Postgres>, i32),
    ) {
        let tasks = shas.map(|sha| {
            let (app, token, sha) = (self.app.clone(), self.token.clone(), sha.to_string());
            tokio::spawn(async move { presign(&app, &token, part, &sha).await })
        });
        loop {
            let (queued,): (i64,) = sqlx::query_as(
                "WITH RECURSIVE q(pid) AS ( \
                     SELECT $1::int UNION \
                     SELECT a.pid FROM pg_stat_activity a JOIN q ON q.pid = ANY(pg_blocking_pids(a.pid)) \
                 ) SELECT count(*) - 1 FROM q",
            )
            .bind(held.1)
            .fetch_one(&self.pool)
            .await
            .unwrap();
            let finished = tasks.iter().filter(|t| t.is_finished()).count() as i64;
            if queued + finished == 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        held.0.commit().await.unwrap();
        for task in tasks {
            task.await.unwrap();
        }
    }
}

async fn presign(app: &axum::Router, token: &str, part: Uuid, sha: &str) -> Value {
    let resp = try_presign(app, token, part, sha).await;
    assert_eq!(resp.status(), StatusCode::OK);
    serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

async fn try_presign(app: &axum::Router, token: &str, part: Uuid, sha: &str) -> Response {
    let session = Uuid::from_u128(7);
    let req = Request::builder()
        .method("POST")
        .uri(format!(
            "/audio/presign?sha256={sha}&size=100&part_id={part}&session_id={session}"
        ))
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    app.clone().oneshot(req).await.unwrap()
}

async fn signup(app: &axum::Router) -> (String, Uuid) {
    let wrapped = B64.encode([0x01u8; 73]);
    let body = json!({
        "email": format!("audio-{}@example.com", Uuid::new_v4()),
        "auth_key": B64.encode([0x11u8; 32]), "salt_enc": B64.encode([0x22u8; 16]),
        "recovery_auth_key": B64.encode([0x5au8; 20]),
        "wrapped_vault_key_password": wrapped, "wrapped_vault_key_recovery": wrapped,
        "device_list": {
            "device_list": { "version": 1, "counter": 0, "vault_key_epoch": 0 },
            "signature": B64.encode([0u8; 64]), "counter": 0, "vault_key_epoch": 0,
            "client_id": Uuid::new_v4(), "ed25519_pub": B64.encode([3u8; 32]), "label": "d"
        }
    });
    let req = Request::builder()
        .method("POST")
        .uri("/auth/signup")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let v: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    (
        v["access_token"].as_str().unwrap().to_string(),
        v["tenant_id"].as_str().unwrap().parse().unwrap(),
    )
}

fn sha(c: char) -> String {
    c.to_string().repeat(64)
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn an_interrupted_replacement_leaves_the_recording_in_place() {
    let _turn = turn().await;
    let r = Relay::start().await;
    let part = Uuid::new_v4();
    let (a, b) = (sha('a'), sha('b'));
    r.upload(part, &a).await;
    assert_eq!(r.served(part).await, a);

    // The retry is presigned, but its PUT never happens.
    r.presign(part, &b).await;
    assert_eq!(r.served(part).await, a);
    assert_eq!(r.refcounts().await, [(a.clone(), 1), (b.clone(), 1)]);

    // The sweep gives a slow upload a week, then reclaims its space and leaves the recording.
    r.sweep(Duration::days(6)).await;
    assert_eq!(r.refcounts().await.len(), 2);
    r.sweep(Duration::days(9)).await;
    assert_eq!(r.refcounts().await, [(a.clone(), 1)]);
    assert_eq!(r.served(part).await, a);
    assert_eq!(r.presign(part, &a).await["already_exists"], true);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_finished_replacement_takes_over_without_being_announced() {
    let _turn = turn().await;
    let r = Relay::start().await;
    let (a, b, c) = (sha('a'), sha('b'), sha('c'));

    // Noticed by the next device to ask.
    let part = Uuid::new_v4();
    r.upload(part, &a).await;
    r.upload(part, &b).await;
    assert_eq!(r.served(part).await, b);
    assert_eq!(r.refcounts().await, [(a.clone(), 0), (b.clone(), 1)]);

    // Or by the sweep, when nobody asks. The replaced one is then reclaimed after its grace.
    r.upload(part, &c).await;
    r.sweep(Duration::zero()).await;
    let counts = r.refcounts().await;
    assert_eq!(counts, [(a, 0), (b, 0), (c.clone(), 1)]);
    r.sweep(Duration::days(8)).await;
    assert_eq!(r.refcounts().await, [(c.clone(), 1)]);
    assert_eq!(r.served(part).await, c);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_failed_retry_does_not_lose_an_upload_that_arrived() {
    let _turn = turn().await;
    let r = Relay::start().await;
    let part = Uuid::new_v4();
    let (a, b, c) = (sha('a'), sha('b'), sha('c'));

    r.presign(part, &a).await; // never uploaded
    r.upload(part, &b).await; // uploaded, but the app never heard back
    r.presign(part, &c).await; // so it tried again, and that one died
    assert_eq!(r.served(part).await, b);
    assert_eq!(r.refcounts().await, [(a, 0), (b, 1), (c, 1)]);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn storage_trouble_neither_switches_nor_drops_a_recording() {
    let _turn = turn().await;
    let r = Relay::start().await;
    let part = Uuid::new_v4();
    let (a, b) = (sha('a'), sha('b'));
    r.upload(part, &a).await;
    r.upload(part, &b).await;

    r.storage.set_failing(true);
    assert_eq!(r.served(part).await, a, "can't confirm the new one yet");
    r.sweep(Duration::days(8)).await;
    assert_eq!(r.refcounts().await, [(a, 1), (b.clone(), 1)]);

    r.storage.set_failing(false);
    assert_eq!(r.served(part).await, b);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn racing_replacements_keep_every_refcount_right() {
    let _turn = turn().await;
    let r = Relay::start().await;
    let (part, other) = (Uuid::new_v4(), Uuid::new_v4());
    let (a, b, c) = (sha('a'), sha('b'), sha('c'));
    r.upload(part, &a).await;
    r.presign(other, &a).await; // a second part using the same blob

    let held = r
        .hold("SELECT 1 FROM audio_blobs WHERE workspace_id = $1 FOR UPDATE")
        .await;
    r.race(part, [&b, &c], held).await;

    let counts = r.refcounts().await;
    assert_eq!(counts[0], (a.clone(), 2), "still used by both parts");
    assert_eq!(r.served(part).await, a);
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn racing_first_uploads_keep_every_refcount_right() {
    let _turn = turn().await;
    let r = Relay::start().await;
    r.upload(Uuid::new_v4(), &sha('a')).await; // creates the usage row both will wait for

    let held = r
        .hold("SELECT 1 FROM tenant_usage WHERE tenant_id = $1 FOR UPDATE")
        .await;
    r.race(Uuid::new_v4(), [&sha('b'), &sha('c')], held).await;
    assert_eq!(r.refcounts().await.len(), 3);
}

/// The upload request waits on storage part-way; the device is removed meanwhile.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_device_removed_while_storage_is_asked_cannot_reserve_an_upload() {
    let _turn = turn().await;
    let r = Relay::start().await;
    let part = Uuid::new_v4();
    let (a, b, c) = (sha('a'), sha('b'), sha('c'));
    r.upload(part, &a).await;
    r.presign(part, &b).await;

    let paused = r.storage.pause().await;
    let (app, token, sha) = (r.app.clone(), r.token.clone(), c.clone());
    let upload = tokio::spawn(async move { try_presign(&app, &token, part, &sha).await.status() });
    r.storage.asked().await;
    let mut tx = db::begin_tenant_tx(&r.pool, r.tenant).await.unwrap();
    sqlx::query("UPDATE devices SET status = 'revoked' WHERE workspace_id = $1")
        .bind(r.tenant)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    drop(paused);

    assert_eq!(upload.await.unwrap(), StatusCode::FORBIDDEN);
    assert_eq!(r.refcounts().await, [(a, 1), (b, 1)]);
}

/// A relay on the schema before replacements, in a database of its own.
struct OldRelay {
    relay: Relay,
    admin: PgPool,
    name: String,
}

impl OldRelay {
    async fn start() -> Self {
        let admin = db::connect(&database_url()).await.unwrap();
        let name = format!("yapstack_upgrade_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&admin)
            .await
            .unwrap();
        let url = format!("{}/{name}", database_url().rsplit_once('/').unwrap().0);
        let pool = db::connect(&url).await.unwrap();
        let mut before = sqlx::migrate!("./migrations");
        before.migrations = Cow::Owned(
            before
                .iter()
                .filter(|m| m.version <= 14)
                .cloned()
                .collect::<Vec<_>>(),
        );
        before.run(&pool).await.unwrap();
        let relay = Relay::on(pool, &url).await;
        Self { relay, admin, name }
    }

    /// The statements the relay ran for `/audio/presign` up to and including alpha.13.
    async fn presign(&self, part: Uuid, sha: &str) {
        let r = &self.relay;
        let hash = hex::decode(sha).unwrap();
        let mut tx = db::begin_tenant_tx(&r.pool, r.tenant).await.unwrap();
        let old: Option<(Vec<u8>,)> =
            sqlx::query_as("SELECT ciphertext_sha256 FROM audio_objects WHERE part_id = $1")
                .bind(part)
                .fetch_optional(&mut *tx)
                .await
                .unwrap();
        let old = old.map(|(hash,)| hash);
        if let Some(old) = old.as_ref().filter(|old| **old != hash) {
            sqlx::query(
                "UPDATE audio_blobs \
                 SET refcount = GREATEST(0, refcount - 1), \
                     released_at = CASE WHEN refcount - 1 <= 0 AND released_at IS NULL \
                                        THEN now() ELSE released_at END \
                 WHERE workspace_id = $1 AND ciphertext_sha256 = $2",
            )
            .bind(r.tenant)
            .bind(old)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO audio_objects (workspace_id, part_id, session_id, ciphertext_sha256) \
             VALUES ($1, $2, $2, $3) \
             ON CONFLICT (workspace_id, part_id) \
             DO UPDATE SET ciphertext_sha256 = EXCLUDED.ciphertext_sha256, \
                           session_id = EXCLUDED.session_id, created_at = now()",
        )
        .bind(r.tenant)
        .bind(part)
        .bind(&hash)
        .execute(&mut *tx)
        .await
        .unwrap();
        if old.as_ref() != Some(&hash) {
            sqlx::query(
                "INSERT INTO audio_blobs (workspace_id, ciphertext_sha256, size_bytes, refcount) \
                 VALUES ($1, $2, 100, 1) \
                 ON CONFLICT (workspace_id, ciphertext_sha256) \
                 DO UPDATE SET refcount = audio_blobs.refcount + 1, released_at = NULL",
            )
            .bind(r.tenant)
            .bind(&hash)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();
    }

    async fn upload(&self, part: Uuid, sha: &str) {
        self.presign(part, sha).await;
        let key = yapstack_server::storage::object_key(self.relay.tenant, sha);
        self.relay.storage.put(&key);
    }

    async fn drop_database(self) {
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

/// Upgrading a relay that has audio, some of it mid-replacement in every way it can be. The
/// first sweep runs long after the blobs were released, with the role the relay serves as.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn upgrading_goes_back_to_the_last_copy_that_arrived() {
    let _turn = turn().await;
    let old = OldRelay::start().await;
    let parts = [(); 5].map(|()| Uuid::new_v4());
    let [untouched, finished, interrupted, repeated, never] = parts;

    old.upload(untouched, &sha('1')).await;

    old.upload(finished, &sha('2')).await;
    old.upload(finished, &sha('3')).await;

    old.upload(interrupted, &sha('4')).await;
    old.presign(interrupted, &sha('5')).await;
    old.presign(interrupted, &sha('5')).await; // the same request again

    old.upload(repeated, &sha('6')).await;
    old.upload(repeated, &sha('7')).await;
    old.presign(repeated, &sha('8')).await;
    old.presign(repeated, &sha('9')).await;

    old.presign(never, &sha('a')).await;
    old.presign(never, &sha('b')).await;

    let r = &old.relay;
    db::migrate(&r.pool).await.unwrap();
    let as_app = sqlx::postgres::PgPoolOptions::new()
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE yapstack_app").execute(conn).await?;
                Ok(())
            })
        })
        .connect_with((*r.pool.connect_options()).clone())
        .await
        .unwrap();
    let storage = r.cfg.storage.as_ref().unwrap();
    let later = Utc::now() + Duration::days(30);
    gc::run_sweep(&as_app, storage, GRACE, later).await.unwrap();

    for (part, expected) in parts.into_iter().zip(['1', '3', '4', '7', 'b']) {
        assert_eq!(r.served(part).await, sha(expected));
    }
    // What is served counts once; so does a missing one that may still turn up.
    let referenced = r
        .refcounts()
        .await
        .into_iter()
        .filter(|(_, count)| *count == 1)
        .map(|(hash, _)| hash)
        .collect::<Vec<_>>();
    for kept in ['1', '3', '4', '7', 'b'] {
        assert!(referenced.contains(&sha(kept)), "{kept}");
    }

    // Replacing the recovered one works as usual from here.
    r.upload(interrupted, &sha('c')).await;
    assert_eq!(r.served(interrupted).await, sha('c'));
    r.refcounts().await;
    drop(as_app);
    old.drop_database().await;
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn nothing_is_deleted_after_upgrading_until_storage_can_be_checked() {
    let _turn = turn().await;
    let old = OldRelay::start().await;
    let part = Uuid::new_v4();
    let (a, b) = (sha('a'), sha('b'));
    old.upload(part, &a).await;
    old.presign(part, &b).await;
    let r = &old.relay;
    db::migrate(&r.pool).await.unwrap();

    r.storage.fail_checks(true);
    r.sweep(Duration::days(30)).await;
    assert_eq!(r.refcounts().await, [(a.clone(), 0), (b, 1)]);

    r.storage.fail_checks(false);
    r.sweep(Duration::days(30)).await;
    assert_eq!(r.served(part).await, a);
    old.drop_database().await;
}

/// Two parts sharing one blob (no app makes these): each is counted.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn upgrading_counts_a_blob_two_parts_shared() {
    let _turn = turn().await;
    let old = OldRelay::start().await;
    let (p, q) = (Uuid::new_v4(), Uuid::new_v4());
    let (a, b, c) = (sha('a'), sha('b'), sha('c'));
    old.upload(p, &a).await;
    old.presign(q, &a).await;
    old.presign(p, &b).await; // `a` is still used by `q`
    old.presign(q, &c).await; // and now by nobody
    let r = &old.relay;
    db::migrate(&r.pool).await.unwrap();

    r.sweep(Duration::days(30)).await;
    assert_eq!(r.served(q).await, a);
    let counts = r.refcounts().await;
    assert_eq!(counts[0], (a, 1));
    assert!(counts.contains(&(b, 1)));
    old.drop_database().await;
}
