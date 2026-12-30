// SPDX-License-Identifier: AGPL-3.0-only
//! Which synced tables the last migration run could not finish.

use std::sync::Mutex;

use rusqlite::Connection;

/// The tables whose [`crate::MigrationKind::CreateSyncTable`] migration the last
/// migration run couldn't finish, for sync lane status (ADR 0006 §1). The writer's run
/// fills [`SyncTableSetupFailures::process`] at open, the drain's boot heal resolves a
/// table it converts, and `sync_status` reads it.
#[derive(Debug, Default)]
pub struct SyncTableSetupFailures {
    migrations: Mutex<Vec<crate::Migration>>,
}

impl SyncTableSetupFailures {
    pub const fn new() -> Self {
        Self {
            migrations: Mutex::new(Vec::new()),
        }
    }

    /// The one the app's migration runs report to.
    pub fn process() -> &'static SyncTableSetupFailures {
        static PROCESS: SyncTableSetupFailures = SyncTableSetupFailures::new();
        &PROCESS
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<crate::Migration>> {
        self.migrations.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn clear(&self) {
        self.lock().clear();
    }

    /// `m` (a `CreateSyncTable`) didn't finish.
    pub fn add(&self, m: crate::Migration) {
        let mut migrations = self.lock();
        if !migrations.iter().any(|f| f.version == m.version) {
            migrations.push(m);
        }
    }

    /// Drop each migration whose table and indexes are in place in `conn` now, the table a
    /// CRR with current triggers (the check a failed run is recorded by,
    /// [`crate::schema_is_in_place`]). An entry whose check errors is kept.
    pub fn resolve_landed(&self, conn: &Connection) {
        self.lock()
            .retain(|m| !crate::schema_is_in_place(conn, m).unwrap_or(false));
    }

    /// The tables of the migrations that didn't finish. Read only by sync lane status,
    /// which a build without sync doesn't have.
    pub fn tables(&self) -> Vec<String> {
        self.lock()
            .iter()
            .filter_map(created_sync_table)
            .map(str::to_string)
            .collect()
    }
}

/// The table a `CreateSyncTable` migration creates.
pub fn created_sync_table(m: &crate::Migration) -> Option<&'static str> {
    match m.kind {
        crate::MigrationKind::CreateSyncTable { table } => Some(table),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_whose_check_fails_is_kept() {
        let failures = SyncTableSetupFailures::new();
        failures.add(crate::Migration {
            version: 1,
            description: "test",
            sql: "CREATE TABLE things (id TEXT PRIMARY KEY);",
            kind: crate::MigrationKind::CreateSyncTable { table: "things" },
            schema_effects: &[],
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("damaged.db");
        std::fs::write(&path, [b'x'; 4096]).unwrap();

        failures.resolve_landed(&Connection::open(&path).unwrap());
        assert_eq!(failures.tables(), ["things"]);

        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE things (id TEXT PRIMARY KEY);")
            .unwrap();
        failures.resolve_landed(&conn);
        assert!(failures.tables().is_empty());
    }
}
