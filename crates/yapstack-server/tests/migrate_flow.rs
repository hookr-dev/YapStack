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

    /// Run the relay program until it exits. Returns whether it succeeded, and its log. It
    /// has no address to listen on, so a relay that gets past the database check exits too.
    fn program(&self, url: &str, migrate_only: bool) -> (bool, String) {
        let config: PathBuf =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{}.toml", self.name));
        std::fs::write(
            &config,
            format!(
                "bind_addr = \"none\"\ndatabase_url = \"{url}\"\n\
                 jwt_secret = \"s\"\nserver_pepper = \"p\"\n"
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
