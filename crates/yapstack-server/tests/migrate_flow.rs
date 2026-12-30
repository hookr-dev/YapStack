// SPDX-License-Identifier: AGPL-3.0-only
//! Starting the relay, or the migrate job, on databases in different states. Each case gets
//! its own database. They run one at a time: migrations also alter the `yapstack_app` role,
//! which every database on the server shares.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use sqlx::migrate::{Migrate, Migrator};
use sqlx::postgres::{PgPool, PgPoolOptions};
use tokio::sync::{Mutex, MutexGuard};
use yapstack_server::db::{migrate, MigrationError};

static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

struct Db {
    name: String,
    admin: PgPool,
    _turn: MutexGuard<'static, ()>,
}

impl Db {
    async fn new() -> Self {
        let turn = ONE_AT_A_TIME.lock().await;
        let admin = PgPool::connect(&server_url()).await.unwrap();
        let name = format!("migrate_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&admin)
            .await
            .unwrap();
        Self {
            name,
            admin,
            _turn: turn,
        }
    }

    /// A database holding every migration except `without`.
    async fn migrated_without(without: &[i64]) -> Self {
        let db = Self::new().await;
        let mut m = migrator().await;
        m.migrations
            .to_mut()
            .retain(|m| !without.contains(&m.version));
        m.run(&db.owner().await).await.unwrap();
        db
    }

    fn url(&self) -> String {
        let url = server_url();
        let (server, _) = url.rsplit_once('/').unwrap();
        format!("{server}/{}", self.name)
    }

    /// The serving connection of the default compose setup, which can't change the schema.
    fn app_url(&self) -> String {
        format!("{}?options=-c%20role%3Dyapstack_app", self.url())
    }

    async fn owner(&self) -> PgPool {
        connect(&self.url()).await
    }

    async fn app(&self) -> PgPool {
        connect(&self.app_url()).await
    }

    async fn applied(&self) -> Vec<i64> {
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&self.owner().await)
            .await
            .unwrap()
    }

    async fn run(&self, sql: &str) {
        sqlx::query(sql).execute(&self.owner().await).await.unwrap();
    }

    /// Several statements at once.
    async fn run_all(&self, sql: &str) {
        sqlx::raw_sql(sql)
            .execute(&self.owner().await)
            .await
            .unwrap();
    }

    /// Run the relay program until it exits. Returns whether it succeeded, and its log. It
    /// has no address to listen on, so a relay that gets past the database check exits too.
    fn program(&self, url: &str, migrate_only: bool) -> (bool, String) {
        let config: PathBuf =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{}.toml", self.name));
        std::fs::write(
            &config,
            format!(
                "bind_addr = \"none\"\ndatabase_url = \"{url}\"\n\
                 jwt_secret = \"a-test-secret-of-a-realistic-length\"\n\
                 server_pepper = \"a-test-pepper-of-a-realistic-length\"\n"
            ),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_yapstack-server"))
            .env("YAPSTACK_RELAY_CONFIG", &config)
            .env("YAPSTACK_MIGRATE_ONLY", if migrate_only { "1" } else { "" })
            .env_remove("YAPSTACK_APP_PASSWORD")
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        std::fs::remove_file(&config).unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    }

    async fn finish(self) {
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

fn server_url() -> String {
    std::env::var("DATABASE_URL").expect("DATABASE_URL must be set for this #[ignore] test")
}

async fn connect(url: &str) -> PgPool {
    PgPoolOptions::new()
        .max_connections(2)
        .connect(url)
        .await
        .unwrap()
}

async fn migrator() -> Migrator {
    Migrator::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations"))
        .await
        .unwrap()
}

async fn all() -> Vec<i64> {
    migrator().await.iter().map(|m| m.version).collect()
}

/// Relays compare these with what their database has applied, so after any edit to a released
/// migration, even to a comment, every existing relay refuses to start. An empty database, as
/// in CI, wouldn't notice. Needs no database.
#[tokio::test]
async fn released_migrations_never_change() {
    const RELEASED: &[(i64, &str)] = &[
        (1, "b83abf498bb2f874e5565adde12b46c8"),
        (2, "e70b2a59f66106f460e8c53283f8b477"),
        (3, "c617240183f394b647d67fe3d3361dd3"),
        (4, "32c28b10ab2887698ffef035b867a7d7"),
        (5, "b279e81b7c687c83f81c4e226a1d975f"),
        (6, "30de76598941390515a62881fdc1611e"),
        (7, "c8aaa6832c6598cda45e9b91be60acf8"),
        (8, "0ae46e2e7c086f837b6d940f83f1dab8"),
        (9, "acc1a0edb32d77d350c59dd0e2683b15"),
        (10, "20786de50fa194c62e61ccbff4649569"),
        (11, "a9e76c6b7dc37d02a80a20ed1a1a7568"),
        (12, "2f9a77da57a767a074cbc50cd7ca9d0a"),
        (13, "8b1807e6c4bb19a1cdb2d125f23e2c5d"),
        (14, "ddbac1f2e75f1b6b97628ea3723e78a8"),
        (15, "4437621b818b18d686957da1f16fec5f"),
        (16, "0931434e451fd45a085640a6be5a596d"),
        (17, "e0020c2d4e07698e2237a999abc6f70a"),
        (18, "c23b3ae5f614a43b81242becacec8312"),
        (19, "828339552b09fd8e32e647ff7f2fdd61"),
        (20, "31fddc23a6f9e02894000ec233f41843"),
        (21, "1149409c6865332e634d39cae1362de5"),
    ];
    let shipped: Vec<(i64, String)> = migrator()
        .await
        .iter()
        .map(|m| (m.version, hex::encode(&m.checksum[..16])))
        .collect();
    for (version, checksum) in RELEASED {
        let now = shipped.iter().find(|(v, _)| v == version);
        assert!(
            now.is_some_and(|(_, c)| c == checksum),
            "migration {version:04} was changed or removed. Relays that have applied it would \
             refuse to start. Put it back as it was and add a new migration instead."
        );
    }
    for (version, checksum) in &shipped {
        assert!(
            RELEASED.iter().any(|(v, _)| v == version),
            "migration {version:04} is new. Add it to RELEASED: ({version}, \"{checksum}\"),"
        );
    }
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_fresh_database_is_set_up_and_then_left_alone() {
    let db = Db::new().await;
    // The serving role can't set it up, and says who can.
    let (ok, log) = db.program(&db.app_url(), false);
    assert!(!ok);
    assert!(log.contains("missing migration(s) 0001, 0002"), "{log}");
    assert!(log.contains("docker compose run --rm migrate"), "{log}");

    for _ in 0..2 {
        let (ok, log) = db.program(&db.url(), true);
        assert!(ok, "{log}");
        assert_eq!(db.applied().await, all().await);
    }
    migrate(&db.app().await).await.unwrap();
    db.finish().await;
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn an_ordinary_upgrade_waits_for_the_migrate_job() {
    let newest = *all().await.last().unwrap();
    let db = Db::migrated_without(&[newest]).await;

    let (ok, log) = db.program(&db.app_url(), false);
    assert!(!ok);
    let expected = format!("missing migration(s) {newest:04} and");
    assert!(log.contains(&expected), "{log}");

    let (ok, log) = db.program(&db.url(), true);
    assert!(ok, "{log}");
    assert_eq!(db.applied().await, all().await);
    migrate(&db.app().await).await.unwrap();
    db.finish().await;
}

/// Two pull requests merged out of order: the database got the higher number first.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_lower_number_arriving_late_is_applied() {
    let db = Db::migrated_without(&[13]).await;

    let refused = migrate(&db.app().await).await;
    assert!(
        matches!(&refused, Err(MigrationError::Missing(m)) if *m == [13]),
        "{refused:?}"
    );
    let (ok, log) = db.program(&db.url(), true);
    assert!(ok, "{log}");
    assert_eq!(db.applied().await, all().await);
    db.run("SELECT nonce FROM login_nonces").await;
    migrate(&db.app().await).await.unwrap();
    db.finish().await;
}

/// A rolling upgrade: the database already has migrations this relay has never heard of.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_relay_older_than_its_database_starts() {
    let newer = "INSERT INTO _sqlx_migrations \
                 (version, description, success, checksum, execution_time) \
                 VALUES (9000, 'from a newer relay', true, 'x', 0)";
    let db = Db::migrated_without(&[]).await;
    db.run(newer).await;
    migrate(&db.app().await).await.unwrap();
    let (ok, log) = db.program(&db.url(), true);
    assert!(ok, "{log}");
    db.finish().await;

    // It still adds one of its own that the newer relay didn't have.
    let db = Db::migrated_without(&[13]).await;
    db.run(newer).await;
    let (ok, log) = db.program(&db.url(), true);
    assert!(ok, "{log}");
    assert_eq!(db.applied().await, [all().await, vec![9000]].concat());
    db.finish().await;
}

#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn instances_starting_at_once_migrate_once() {
    for db in [None, Some(13)] {
        let db = match db {
            None => Db::new().await,
            Some(missing) => Db::migrated_without(&[missing]).await,
        };
        let (a, b) = (db.owner().await, db.owner().await);
        // Both have seen what is missing before either gets to apply it.
        let hold = db.owner().await;
        let mut held = hold.acquire().await.unwrap();
        held.lock().await.unwrap();
        let release = async {
            while waiting_for_the_lock(&db).await < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            held.unlock().await.unwrap();
        };
        let all_three = async { tokio::join!(migrate(&a), migrate(&b), release) };
        let (a, b, ()) = tokio::time::timeout(Duration::from_secs(30), all_three)
            .await
            .expect("both instances should have waited for the lock");
        a.unwrap();
        b.unwrap();
        assert_eq!(db.applied().await, all().await);
        db.finish().await;
    }
}

async fn waiting_for_the_lock(db: &Db) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_locks l JOIN pg_database d ON d.oid = l.database \
         WHERE d.datname = $1 AND l.locktype = 'advisory' AND NOT l.granted",
    )
    .bind(&db.name)
    .fetch_one(&db.admin)
    .await
    .unwrap()
}

/// The disk fills up, or a migration meets data it can't handle: here, a table that is already
/// there.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_migration_that_fails_half_way_is_undone() {
    let db = Db::migrated_without(&[14]).await;
    let before = db.applied().await;
    db.run("CREATE TABLE tenant_sync_capability (x int)").await;
    for (migrate_only, says) in [(true, "the migrate job failed"), (false, "not starting")] {
        let (ok, log) = db.program(&db.url(), migrate_only);
        assert!(!ok);
        assert!(log.contains(says), "{log}");
        assert_eq!(log.contains("not starting"), !migrate_only, "{log}");
        assert!(
            log.contains("migration 0014 failed and was undone"),
            "{log}"
        );
        assert_eq!(db.applied().await, before);
        // 0014 adds this column before it gets to the table.
        let (left,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM information_schema.columns WHERE column_name = 'sync_capability'",
        )
        .fetch_one(&db.owner().await)
        .await
        .unwrap();
        assert_eq!(left, 0);
    }
    db.run("DROP TABLE tenant_sync_capability").await;
    let (ok, log) = db.program(&db.url(), true);
    assert!(ok, "{log}");
    db.finish().await;
}

/// On Postgres 14 and older every role may create tables, so that alone doesn't make a
/// connection the owner's. The serving role still gets the clear answer.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_role_that_may_only_create_tables_is_told_to_run_the_job() {
    let db = Db::migrated_without(&[14]).await;
    db.run("GRANT CREATE ON SCHEMA public TO yapstack_app")
        .await;
    let refused = migrate(&db.app().await).await;
    assert!(
        matches!(&refused, Err(MigrationError::Missing(m)) if *m == [14]),
        "{refused:?}"
    );
    db.finish().await;
}

/// A database that an unreleased build migrated, with a draft that has changed since.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn a_changed_migration_is_refused_and_nothing_is_applied() {
    let newest = *all().await.last().unwrap();
    for missing in [vec![], vec![newest]] {
        let db = Db::migrated_without(&missing).await;
        db.run("UPDATE _sqlx_migrations SET checksum = 'draft' WHERE version = 13")
            .await;
        let before = db.applied().await;
        for (url, migrate_only) in [(db.app_url(), false), (db.url(), false), (db.url(), true)] {
            let (ok, log) = db.program(&url, migrate_only);
            assert!(!ok);
            assert!(log.contains("migration 0013 in this database"), "{log}");
        }
        assert_eq!(db.applied().await, before);
        db.finish().await;
    }
}

/// 0021 on a relay with an account from before it: every row stays as it was, at epoch 0 and
/// without a keyring, and the account's device signs in as before.
#[tokio::test]
#[ignore = "requires a live Postgres via DATABASE_URL"]
async fn an_account_from_before_key_rotation_goes_on_as_it_was() {
    let db = Db::migrated_without(&[21]).await;
    let [user, workspace, device] = [(); 3].map(|()| uuid::Uuid::new_v4());
    let auth_key = [7u8; 32];
    let verifier = yapstack_crypto::kdf::server_verifier(&auth_key, &[9; 16]).unwrap();
    db.run_all(&format!(
        "INSERT INTO workspaces (id, name) VALUES ('{workspace}', '');
         INSERT INTO users (id, email, verifier, server_salt, salt_enc, \
                            wrapped_vault_key_password, wrapped_vault_key_recovery) \
         VALUES ('{user}', 'before@example.com', '\\x{}', '\\x{}', '\\x{}', '\\x01', '\\x02');
         INSERT INTO workspace_members (workspace_id, user_id, role) \
         VALUES ('{workspace}', '{user}', 'owner');
         INSERT INTO devices (client_id, workspace_id, user_id, ed25519_pub, status) \
         VALUES ('{device}', '{workspace}', '{user}', '\\x{}', 'active');
         INSERT INTO device_roster (workspace_id, device_list, signature, counter, \
                                    vault_key_epoch) \
         VALUES ('{workspace}', '{{\"counter\": 4}}', '\\x05', 4, 0);",
        hex::encode(verifier.as_slice()),
        hex::encode([9; 16]),
        hex::encode([8; 16]),
        hex::encode([6; 32]),
    ))
    .await;
    let owner = db.owner().await;
    let rows = || async {
        let mut all: Vec<serde_json::Value> = Vec::new();
        for table in ["users", "devices", "device_roster"] {
            all.push(
                sqlx::query_scalar(&format!("SELECT row_to_json(t) FROM {table} t"))
                    .fetch_one(&owner)
                    .await
                    .unwrap(),
            );
        }
        all
    };
    let mut before = rows().await;
    let (ok, log) = db.program(&db.url(), true);
    assert!(ok, "{log}");
    before[2]["wrapped_keyring"] = serde_json::Value::Null;
    assert_eq!(rows().await, before);

    let config = yapstack_server::Config::from_toml_str(&format!(
        "database_url = \"{}\"\njwt_secret = \"a\"\nserver_pepper = \"b\"\n",
        db.app_url()
    ))
    .unwrap();
    let app = yapstack_server::build_router(yapstack_server::AppState::new(db.app().await, config));
    let auth_key = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, auth_key);
    let body = serde_json::json!({ "email": "before@example.com", "auth_key": auth_key });
    let request = axum::http::Request::post("/auth/login/finish")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let answer = tower::ServiceExt::oneshot(app, request).await.unwrap();
    assert_eq!(answer.status(), 200);
    let answer = http_body_util::BodyExt::collect(answer.into_body())
        .await
        .unwrap()
        .to_bytes();
    let answer: serde_json::Value = serde_json::from_slice(&answer).unwrap();
    assert_eq!(answer["device_list"], before[2]["device_list"]);
    assert_eq!(answer.get("wrapped_keyring"), None);
    db.finish().await;
}
