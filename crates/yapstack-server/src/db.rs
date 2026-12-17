// SPDX-License-Identifier: AGPL-3.0-only
//! Postgres pool, migrations, and the RLS pooling guard.

use std::collections::HashMap;

use sqlx::migrate::MigrateError;
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// Connect the pool. The connection string SHOULD authenticate as the non-owner
/// `yapstack_app` role so RLS can never be bypassed (see `migrations/0001_initial.sql`).
///
/// # Errors
/// Returns a `sqlx::Error` if the pool cannot be established.
pub async fn connect(database_url: &str) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(16)
        .connect(database_url)
        .await
}

/// Why the relay refuses to start on this database.
#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error(
        "the database is missing migration(s) {} and this connection isn't allowed to add \
         them. Run the migrate job as the database owner (docker compose run --rm migrate), \
         then start the relay again",
        .0.iter().map(|v| format!("{v:04}")).collect::<Vec<_>>().join(", ")
    )]
    Missing(Vec<i64>),
    #[error(
        "migration {0:04} in this database isn't the one this relay ships, so an unreleased or \
         modified build has migrated it. Run the build that did, or restore the backup from \
         before it and migrate again"
    )]
    Changed(i64),
    #[error(
        "migration {0:04} failed and was undone: {1}. The relay that ran on this database \
         before can keep running"
    )]
    Failed(i64, #[source] sqlx::Error),
    #[error(transparent)]
    Migrate(#[from] MigrateError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Bring the database up to the migrations embedded from `migrations/`, or refuse.
///
/// Every embedded migration is looked up by number and checksum, because the newest number
/// says nothing about the ones below it: pull requests don't always merge in number order.
/// Missing ones are applied, whatever their number. Migrations this relay doesn't know are
/// fine: during a rolling upgrade an older relay runs on a newer database.
///
/// Only the owner can apply anything (the compose `migrate` service). The serving role
/// `yapstack_app` has no CREATE on `public`, and sqlx's `Migrator::run` issues
/// `CREATE TABLE IF NOT EXISTS _sqlx_migrations` even with nothing to do, so the migrator
/// only runs when something is missing. The checks before it are plain reads that role is
/// granted (migration `0007`).
///
/// # Errors
/// Returns `Missing` if a migration is missing and this role can't add it, `Changed` if one
/// was applied with other contents, `Failed` if one could not be applied, and the underlying error if a statement fails.
pub async fn migrate(pool: &PgPool) -> Result<(), MigrationError> {
    let mut migrator = sqlx::migrate!("./migrations");

    let ledger_exists: bool =
        sqlx::query_scalar("SELECT to_regclass('public._sqlx_migrations') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    let applied: HashMap<i64, Vec<u8>> = if ledger_exists {
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect()
    } else {
        HashMap::new()
    };

    let mut missing = Vec::new();
    for m in migrator.iter() {
        match applied.get(&m.version) {
            None => missing.push(m.version),
            Some(checksum) if checksum[..] != m.checksum[..] => {
                return Err(MigrationError::Changed(m.version));
            }
            Some(_) => {}
        }
    }
    if missing.is_empty() {
        return Ok(());
    }

    let may_apply: bool = sqlx::query_scalar(if ledger_exists {
        "SELECT has_schema_privilege('public', 'CREATE') \
         AND has_table_privilege('public._sqlx_migrations', 'INSERT')"
    } else {
        "SELECT has_schema_privilege('public', 'CREATE')"
    })
    .fetch_one(pool)
    .await?;
    if !may_apply {
        return Err(MigrationError::Missing(missing));
    }

    // The migrator takes a lock and reads the ledger again, so of two instances starting
    // together one applies and the other finds nothing left to do.
    migrator.set_ignore_missing(true);
    migrator.run(pool).await.map_err(|e| match e {
        MigrateError::VersionMismatch(v) => MigrationError::Changed(v),
        MigrateError::ExecuteMigration(e, v) => MigrationError::Failed(v, e),
        e => MigrationError::Migrate(e),
    })?;
    tracing::info!(migrations = ?missing, "database migrated");
    Ok(())
}

/// Set the `yapstack_app` password from `YAPSTACK_APP_PASSWORD` (owner migrate one-shot
/// only). Migration `0008` flips the role to LOGIN on an in-place upgrade, but the secret
/// lives only in the environment — not in static migration SQL — so the owner connection
/// applies it here. Idempotent: on a fresh deploy the compose init script already set the
/// same password, so this re-asserts it; when the env var is unset/empty it is a no-op
/// (migration `0008` still ensured LOGIN).
///
/// Runs as the migration OWNER (superuser on the default compose), the only role able to
/// `ALTER` another role. The serving path never calls this — `yapstack_app` cannot alter
/// itself, and its boot skips migrations entirely.
///
/// # Errors
/// Returns a `sqlx::Error` if the `ALTER ROLE` fails.
pub async fn ensure_app_role_password(pool: &PgPool) -> Result<(), sqlx::Error> {
    let password = match std::env::var("YAPSTACK_APP_PASSWORD") {
        Ok(p) if !p.is_empty() => p,
        _ => return Ok(()),
    };
    // Quote the secret as a SQL literal SERVER-SIDE (`ALTER ROLE ... PASSWORD` takes no
    // bind parameters); never interpolate the raw secret into the DDL text ourselves.
    let quoted: String = sqlx::query_scalar("SELECT quote_literal($1)")
        .bind(&password)
        .fetch_one(pool)
        .await?;
    sqlx::query(&format!("ALTER ROLE yapstack_app WITH PASSWORD {quoted}"))
        .execute(pool)
        .await?;
    Ok(())
}

/// Begin a transaction with the RLS guard set: `app.tenant_id` is bound
/// TRANSACTION-LOCAL (the `true` third arg to `set_config`), so it cannot leak across
/// pooled connections. Reading it back with `current_setting('app.tenant_id', true)`
/// returns NULL when unset, which the RLS predicates treat as "deny all" (fail-closed).
///
/// `tenant` MUST come from a validated access token, never from the request body.
///
/// # Errors
/// Returns a `sqlx::Error` if the transaction cannot start or the guard cannot be set.
pub async fn begin_tenant_tx(
    pool: &PgPool,
    tenant: Uuid,
) -> Result<Transaction<'_, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// Whether the relay has the workspace a token names. A token is signed with the relay's key,
/// which outlives its database: after the database is emptied, a device signed in before still
/// holds one that verifies. Asked only once a request is already being refused, to tell that
/// sign-in apart from a known account's device that isn't allowed.
///
/// # Errors
/// A DB error.
pub async fn workspace_exists(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM workspaces WHERE id = $1)")
        .bind(tenant)
        .fetch_one(&mut **tx)
        .await
}
