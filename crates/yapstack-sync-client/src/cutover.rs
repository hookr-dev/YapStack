// SPDX-License-Identifier: AGPL-3.0-only
//! Turning on sync for a library: the live file is replaced by a converted copy of itself.
//!
//! The module is private. The apps get [`perform_cutover`], [`recover_interrupted_cutover`] and
//! [`discard_legacy_sync_copy`]; the steps where a test can inject a failure are reached only
//! through `test_support`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use yapstack_sync::conversion::{
    all_user_table_row_counts, convert_library, copy_library, live_is_crr_prepared,
    remove_db_files, remove_sidecars, row_hashes, RowHashes,
};
use yapstack_sync::{schema, CrsqlDb};

use crate::durable::*;
use crate::library::*;

/// Path where the CRR-enabled sync copy of the library lives. Kept beside the
/// live DB so it shares the app data dir's backup/permissions posture.
pub fn sync_db_path(live_db: &Path) -> PathBuf {
    live_db.with_file_name("yapstack.sync.db")
}

// ----- Enable-time CRR cutover (Option A′ final stage, A3) -----
//
// The copy architecture is gone: `sync_enable` (and the already-enabled migration on
// drain start) turn the LIVE `yapstack.db` INTO the cr-sqlite CRR database, so the
// drain captures every write the UI makes. The proven A1-spike sequence is:
//   1. idempotency gate  2. VACUUM INTO live→staging  3. CRRify staging (crr_migrate +
//   cascade_gc + enforce_uniqueness + mark_prepared + reset watermarks), then carry over
//   what the app wrote meanwhile: once while it keeps writing, and once more holding the
//   write turn, so every later write waits for step 8  4. quiesce + drop ALL live handles
//   5. remove stale sidecars  6. atomic rename live→backup, staging→live  7. reopen pool
//   8. assert row counts == pre-swap and that the old file holds nothing newer; on ANY
//   failure roll back (backup→live) and report verbatim. Only then do waiting writes run.
// Extension-less writes to CRR tables fail loudly (never corrupt) — the safety net.

/// The pre-cutover backup of the live DB — the escape hatch (§5). Kept forever;
/// NEVER auto-deleted. Restore by copying it back over `yapstack.db` with sync off.
pub fn backup_db_path(live_db: &Path) -> PathBuf {
    live_db.with_file_name("yapstack.db.pre-sync-backup")
}

/// Scratch path for the CRRified staging copy built during a cutover.
pub fn cutover_staging_path(live_db: &Path) -> PathBuf {
    live_db.with_file_name("yapstack.db.crr-staging")
}

/// Where a rollback puts the converted library while it restores the original.
pub fn failed_db_path(live_db: &Path) -> PathBuf {
    live_db.with_file_name("yapstack.db.crr-cutover-failed")
}

/// SQLite's own rollback journal for `db`, not the cutover's.
pub fn rollback_journal_path(db: &Path) -> PathBuf {
    let mut path = db.as_os_str().to_owned();
    path.push("-journal");
    path.into()
}

/// Move the converted library's `-journal`, if a full disk left one, from the live path to
/// beside the converted library. SQLite would undo its changes in whatever file is at the live
/// path next, and wreck it. Call it once the converted library is gone from there, and before
/// the original is put back. The original has no such file: it was closed in WAL mode.
pub fn set_leftover_journal_aside(live_db: &Path) -> std::io::Result<()> {
    let aside = rollback_journal_path(&failed_db_path(live_db));
    match rename_when_free(&rollback_journal_path(live_db), &aside, &|| {}) {
        Ok(()) => {
            fsync_live_dir(live_db);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Put the converted library back at the live path after the original couldn't be. Its
/// `-journal` goes first, so that the library is never there without it.
pub fn put_converted_back(live_db: &Path) -> std::io::Result<()> {
    let failed = failed_db_path(live_db);
    let journal = rollback_journal_path(live_db);
    match rename_when_free(&rollback_journal_path(&failed), &journal, &|| {}) {
        Ok(()) => fsync_live_dir(live_db),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    rename_when_free(&failed, live_db, &|| {})
}

// ----- Durable cutover journal + crash-safe boot recovery (F1) -----
//
// The cutover swaps two files with two non-atomic `rename`s (live→backup, then
// staging→live). A crash BETWEEN them leaves the live path MISSING, which — before
// this journal — let `DbService::open` create an empty DB on next boot and the
// auto-cutover then delete the leftovers, silently destroying the library.
//
// Fix: write a durable journal BEFORE the first rename and fsync the directory after
// each rename. On next boot, `recover_interrupted_cutover` runs BEFORE `DbService::open`
// and derives the correct outcome from the JOURNAL (not from mere file presence),
// completing or rolling back the interrupted swap. The journal is removed only after
// the swap is fully verified. Recovery is total: every reachable disk state has a
// defined outcome that never deletes the last copy of user data.

/// Path of the durable cutover journal. Its presence at boot means a cutover was
/// interrupted and must be recovered before the DB is opened.
pub fn cutover_journal_path(live_db: &Path) -> PathBuf {
    live_db.with_file_name(yapstack_schema::paths::CUTOVER_JOURNAL_FILE)
}

pub const CUTOVER_JOURNAL_VERSION: u32 = 1;

/// Which non-atomic step the cutover had reached when the journal was last written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CutoverPhase {
    /// Journal written; the first rename (live→backup) is NOT yet confirmed durable.
    SwapStarted,
    /// live→backup confirmed + dir fsynced; staging→live NOT yet confirmed.
    BackupMoved,
    /// staging→live confirmed + dir fsynced; only verify/cleanup remained.
    SwapCompleted,
}

/// The durable source of truth for cutover recovery. Content markers (pre-swap
/// per-table row counts + the live file size) let recovery validate a staging
/// candidate before completing the swap onto it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CutoverJournal {
    pub version: u32,
    pub phase: CutoverPhase,
    pub live_file: String,
    pub backup_file: String,
    pub staging_file: String,
    /// Per-user-table row counts captured from the ORIGINAL live DB before the swap.
    pub pre_counts: Vec<(String, i64)>,
    /// The original live file's size in bytes (a cheap secondary content marker).
    pub live_size: u64,
}

/// The bare file name of `p` (the journal records names, not absolute paths).
pub fn file_name_string(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// fsync the directory that holds the live DB (best-effort — logged, never fatal).
pub fn fsync_live_dir(live_db: &Path) {
    if let Some(dir) = live_db.parent() {
        let _ = fsync_dir(dir);
    }
}

/// Durably write (or overwrite) the cutover journal: write to a temp file, fsync it,
/// atomically rename it over the journal path, then fsync the directory.
pub fn write_journal(live_db: &Path, journal: &CutoverJournal) -> Result<(), String> {
    let path = cutover_journal_path(live_db);
    let mut tmp_os = path.clone().into_os_string();
    tmp_os.push(".tmp");
    let tmp = PathBuf::from(tmp_os);
    let bytes = serde_json::to_vec(journal).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    fsync_file(&tmp).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    fsync_live_dir(live_db);
    Ok(())
}

/// Read + parse the cutover journal, if one exists and is well-formed.
pub fn read_journal(live_db: &Path) -> Option<CutoverJournal> {
    let bytes = std::fs::read(cutover_journal_path(live_db)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Remove the cutover journal (its absence tells the next boot there is nothing to do).
///
/// Non-fatal, but never silent: an undeletable journal (a Windows sharing violation, a
/// read-only attribute) makes EVERY subsequent boot re-enter recovery. Recovery is
/// idempotent on the healthy states — journal present + live present is a "nothing to
/// restore" info branch — so the loop is harmless, and this warning is its only
/// observable symptom.
pub fn remove_journal(live_db: &Path) {
    let path = cutover_journal_path(live_db);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!(
            "sync: could not remove the cutover journal {}: {e} — every boot will re-enter \
             (idempotent) cutover recovery until it is gone",
            path.display()
        ),
    }
    fsync_live_dir(live_db);
}

/// Move a DB file (and any `-wal`/`-shm` sidecars) aside, NEVER deleting it (F1.3).
pub fn move_db_aside(from: &Path, to: &Path) -> std::io::Result<()> {
    rename_when_free(from, to, &|| {})?;
    for ext in ["-wal", "-shm"] {
        let mut f = from.as_os_str().to_owned();
        f.push(ext);
        let mut t = to.as_os_str().to_owned();
        t.push(ext);
        let (fp, tp) = (PathBuf::from(f), PathBuf::from(t));
        if fp.exists() {
            let _ = std::fs::rename(&fp, &tp);
        }
    }
    Ok(())
}

/// A monotonic-ish suffix (seconds since epoch) for a moved-aside backup filename.
pub fn timestamp_suffix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Crash-safe copy of `src` INTO the live path, KEEPING `src` (used to restore a
/// backup we must preserve forever): stale live sidecars are cleared, the copy lands
/// via a temp file + atomic rename, and the directory is fsynced.
pub fn copy_into_live(src: &Path, live: &Path) -> std::io::Result<()> {
    remove_sidecars(live);
    set_leftover_journal_aside(live)?;
    let mut tmp_os = live.as_os_str().to_owned();
    tmp_os.push(".recover-tmp");
    let tmp = PathBuf::from(tmp_os);
    let _ = std::fs::remove_file(&tmp);
    std::fs::copy(src, &tmp)?;
    // `std::fs::copy` reproduces the SOURCE's permission bits, including the Windows
    // read-only attribute. `fsync_file` (and every later DB write) opens for WRITE, so a
    // read-only backup would make this restore fail with ACCESS_DENIED on every boot.
    // Clear it on the temp copy before the fsync + rename.
    clear_readonly(&tmp)?;
    fsync_file(&tmp)?;
    rename_when_free(&tmp, live, &|| {})?;
    fsync_live_dir(live);
    Ok(())
}

/// Make `path` writable by its OWNER, undoing a read-only attribute that a
/// `std::fs::copy` carried over from its source. Split per platform deliberately:
/// `Permissions::set_readonly(false)` is the only way to drop the Windows attribute, but
/// on unix it would widen the DB to world-writable, so there we add just the owner bit.
pub fn clear_readonly(path: &Path) -> std::io::Result<()> {
    let perms = std::fs::metadata(path)?.permissions();
    if !perms.readonly() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(perms.mode() | 0o600))
    }
    #[cfg(not(unix))]
    {
        let mut perms = perms;
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(path, perms)
    }
}

/// Move `src` (a scratch staging file, safe to consume) INTO the live path atomically.
pub fn rename_into_live(src: &Path, live: &Path) -> std::io::Result<()> {
    remove_sidecars(live);
    set_leftover_journal_aside(live)?;
    rename_when_free(src, live, &|| {})?;
    fsync_live_dir(live);
    Ok(())
}

/// Tri-state file presence. `Path::exists()` collapses a metadata ERROR into `false`,
/// which is the dangerous answer here: a live DB that is PRESENT but momentarily
/// unreadable (a Windows AV/indexer lock, an access-denied ACL) would read as MISSING
/// and be "recovered" over with a stale backup. Recovery must take NO destructive action
/// on `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Present,
    Absent,
    Unknown,
}

/// Probe `p` with `try_exists`, mapping (and logging) a metadata error to `Unknown`.
pub fn presence(p: &Path) -> Presence {
    match p.try_exists() {
        Ok(true) => Presence::Present,
        Ok(false) => Presence::Absent,
        Err(e) => {
            tracing::error!(
                "sync recovery: cannot determine whether {} exists: {e} — treating its state as INDETERMINATE",
                p.display()
            );
            Presence::Unknown
        }
    }
}

/// True if `p` is definitely there (an indeterminate probe is NOT a usable copy).
pub fn definitely_present(p: &Path) -> bool {
    presence(p) == Presence::Present
}

/// True if any cutover recovery artifact is present beside the live DB. An
/// indeterminate probe counts as PRESENT: this only ever gates the F1.4 refusal, and
/// refusing a cutover is the non-destructive answer.
pub fn recovery_artifacts_present(live_db: &Path) -> bool {
    [
        cutover_journal_path(live_db),
        backup_db_path(live_db),
        cutover_staging_path(live_db),
    ]
    .iter()
    .any(|p| presence(p) != Presence::Absent)
}

/// True if the live DB holds zero rows in every SYNC table — the signature of a
/// freshly-auto-created DB (a genuine empty library, or the empty DB `DbService::open`
/// would create over an interrupted swap). SYNC tables (not all-user-tables) are used
/// deliberately: FTS `%_config` shadow tables always carry a version row, so an
/// all-tables check is never zero even on a brand-new DB. Unreadable/absent → treated
/// as empty (never cut over).
pub fn live_has_no_user_rows(live_db: &Path) -> bool {
    match synced_table_row_counts(live_db) {
        Ok(counts) => counts.iter().all(|(_, n)| *n == 0),
        Err(_) => true,
    }
}

/// Complete or roll back an interrupted cutover from its durable journal (F1.2).
///
/// MUST run at boot BEFORE `DbService::open`, which would otherwise create an empty
/// DB over a mid-swap state. Dead simple + total by construction: every reachable
/// disk state maps to a defined outcome that NEVER deletes the last copy of user data.
///
/// Decision table (live/backup/staging are the three DB paths; "staging valid" means
/// it exists and its per-user-table row counts match the journal's pre-swap marker):
///
/// ```text
/// NO journal:
///   live present                        -> normal boot, do nothing.
///   live MISSING, backup present        -> restore backup->live (copy; keep backup).
///   live MISSING, staging present only  -> restore staging->live (rename; only copy).
///   live MISSING, nothing present       -> genuinely fresh; do nothing.
/// journal SwapStarted, live present     -> first rename never landed; ORIGINAL data is
///                                          at live -> do nothing (drop journal).
/// journal SwapStarted(live missing) or BackupMoved:
///   live present                        -> second rename landed; swap done, keep backup.
///   live missing, staging valid         -> complete: rename staging->live.
///   live missing, staging bad, backup   -> roll back: restore backup->live.
///   live missing, nothing usable        -> leave as-is (should be unreachable).
/// journal SwapCompleted:
///   live present                        -> done; keep backup.
///   live missing, backup present        -> restore backup->live.
///   live missing, staging valid         -> complete: rename staging->live.
/// ```
///
/// In every branch the journal is removed at the end (the only thing deleted), unless a
/// restore failed: the live DB is then still missing while a copy of it exists. That is an
/// `Err` with what to tell the user. The caller must not open the DB, which would create an
/// empty one, and the journal is kept for the next launch to try again.
///
/// One state is outside the table: the live path cannot be PROBED at all (a metadata
/// error). That is indeterminate, not missing, so recovery does nothing whatsoever —
/// including leaving the journal in place for the next boot.
pub fn recover_interrupted_cutover(live_db: &Path) -> Result<(), String> {
    let backup = backup_db_path(live_db);
    let staging = cutover_staging_path(live_db);

    let live = presence(live_db);
    if live == Presence::Unknown {
        tracing::error!(
            "sync recovery: the live DB at {} could not be probed — taking NO recovery action \
             (a present-but-locked DB must never be replaced by a backup); the journal is kept \
             for the next boot",
            live_db.display()
        );
        return Ok(());
    }

    match read_journal(live_db) {
        Some(journal) => {
            recover_from_journal(
                live_db,
                &backup,
                &staging,
                &journal,
                live == Presence::Present,
            );
        }
        None => {
            // No journal. The only dangerous no-journal state is a MISSING live while a
            // recovery copy exists (e.g. the journal write itself was lost). NEVER let the
            // app proceed to create an empty live — restore the best available copy.
            if live == Presence::Absent {
                if definitely_present(&backup) {
                    restore_or_report(&backup, live_db, copy_into_live); // keep the backup
                } else if definitely_present(&staging) {
                    restore_or_report(&staging, live_db, rename_into_live); // the only copy
                }
                // else: genuinely fresh (no data anywhere) — nothing to recover.
            }
        }
    }

    if !definitely_present(live_db) && (definitely_present(&backup) || definitely_present(&staging))
    {
        return Err(format!(
            "Turning on sync was interrupted, and YapStack couldn't put your library back. \
             Nothing is lost: it's in {}.\n\nCheck that the disk isn't full and no other program \
             is using that folder, then open YapStack again.",
            live_db.parent().unwrap_or(live_db).display()
        ));
    }
    // The interrupted cutover is resolved: the journal is the ONLY thing deleted.
    remove_journal(live_db);
    Ok(())
}

/// The journal-driven half of [`recover_interrupted_cutover`]. See its decision table.
pub fn recover_from_journal(
    live_db: &Path,
    backup: &Path,
    staging: &Path,
    journal: &CutoverJournal,
    live_present: bool,
) {
    // "staging valid": it exists AND its user-table row counts match the pre-swap marker.
    let staging_valid = definitely_present(staging)
        && all_user_table_row_counts(staging)
            .map(|c| c == journal.pre_counts)
            .unwrap_or(false);

    match journal.phase {
        // First rename never confirmed AND the original is still at live → nothing to do.
        CutoverPhase::SwapStarted if live_present => {
            tracing::info!(
                "sync recovery: interrupted cutover (SwapStarted) — live DB intact, nothing to restore"
            );
        }
        // SwapStarted-with-live-missing (crash before the phase advance) OR BackupMoved:
        // the first rename landed; the second did not confirm.
        CutoverPhase::SwapStarted | CutoverPhase::BackupMoved => {
            if live_present {
                // BackupMoved but live present → the second rename actually completed.
                tracing::info!(
                    "sync recovery: interrupted cutover — swap already completed; keeping backup"
                );
            } else if staging_valid {
                tracing::warn!("sync recovery: completing interrupted cutover (staging→live)");
                restore_or_report(staging, live_db, rename_into_live);
            } else if definitely_present(backup) {
                tracing::warn!(
                    "sync recovery: staging missing/invalid — rolling interrupted cutover back (backup→live)"
                );
                restore_or_report(backup, live_db, copy_into_live);
            } else {
                tracing::error!(
                    "sync recovery: interrupted cutover with no usable copy of the live DB — leaving disk as-is"
                );
            }
        }
        // Second rename confirmed; only verify/cleanup remained.
        CutoverPhase::SwapCompleted => {
            if live_present {
                tracing::info!("sync recovery: interrupted cutover (SwapCompleted) — live present, keeping backup");
            } else if definitely_present(backup) {
                tracing::warn!("sync recovery: live vanished post-swap — restoring backup→live");
                restore_or_report(backup, live_db, copy_into_live);
            } else if staging_valid {
                restore_or_report(staging, live_db, rename_into_live);
            }
        }
    }
}

/// Run a restore (`copy_into_live` / `rename_into_live`) and, on failure, say LOUDLY
/// which path still holds the user's data. These call sites used to swallow the error
/// with `let _ =`, so a Windows sharing violation or a read-only source left the live
/// DB missing with no trace of why.
pub fn restore_or_report(
    src: &Path,
    live_db: &Path,
    restore: fn(&Path, &Path) -> std::io::Result<()>,
) {
    if let Err(e) = restore(src, live_db) {
        tracing::error!(
            "sync recovery: CRITICAL — restoring {} → {} failed: {e}; your data is intact at \
             {} and nothing was deleted",
            src.display(),
            live_db.display(),
            src.display()
        );
    }
}

/// Per-table row counts for every synced table (read-only). Used to assert the swap
/// preserved data exactly (step 7). Sorted for a stable comparison.
pub fn synced_table_row_counts(db: &Path) -> rusqlite::Result<Vec<(String, i64)>> {
    let conn = Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )?;
    let _ = conn.busy_timeout(AD_HOC_BUSY_TIMEOUT);
    let mut out = Vec::new();
    for t in schema::SYNC_TABLES {
        // A table may legitimately be absent on an old dev DB; treat as 0 rows.
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
                [t],
                |_| Ok(()),
            )
            .is_ok();
        let n: i64 = if exists {
            conn.query_row(&format!("SELECT count(*) FROM \"{t}\""), [], |r| r.get(0))?
        } else {
            0
        };
        out.push((t.to_string(), n));
    }
    out.sort();
    Ok(out)
}

/// Bring the cutover copy up to date with the live DB. `copied` is what the copy's rows hashed
/// to when it last matched the live DB. Ordinary SQL on purpose: the copy's triggers record the
/// changes for sync and update the search index. Reads the live DB only, in one snapshot,
/// and returns that snapshot's hashes.
pub fn catch_up_copy(
    copy: &Connection,
    live_db: &Path,
    copied: &RowHashes,
) -> rusqlite::Result<RowHashes> {
    // Rows arrive as the live DB already settled them, so a foreign key has nothing to do.
    copy.execute_batch("PRAGMA foreign_keys=OFF;")?;
    copy.execute("ATTACH ?1 AS live", [live_db.to_string_lossy()])?;
    let tx = copy.unchecked_transaction()?;
    let saved = row_hashes(&tx, "live")?;
    for (table, rows) in &saved {
        // The live table's columns. The copy can have more.
        let columns: Vec<(String, bool)> = tx
            .prepare("SELECT '\"' || name || '\"', pk FROM pragma_table_info(?1, 'live')")?
            .query_map([table], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let names: Vec<&str> = columns.iter().map(|(c, _)| c.as_str()).collect();
        let names = names.join(", ");
        let (key, values): (Vec<_>, Vec<_>) = columns.iter().partition(|(_, in_key)| *in_key);
        let key: Vec<&str> = key.iter().map(|(c, _)| c.as_str()).collect();
        let values: Vec<String> = values
            .iter()
            .map(|(c, _)| format!("{c} = excluded.{c}"))
            .collect();

        let mut save = tx.prepare(&format!(
            "INSERT INTO main.\"{table}\" ({names}) \
             SELECT {names} FROM live.\"{table}\" WHERE rowid = ?1 \
             ON CONFLICT ({}) DO UPDATE SET {}",
            key.join(", "),
            values.join(", ")
        ))?;
        let before = copied.get(table);
        for (rowid, hash) in rows {
            if before.and_then(|b| b.get(rowid)) != Some(hash) {
                save.execute([rowid])?;
            }
        }
        // The copy now has every live row; any it has besides were deleted meanwhile.
        let in_copy: i64 =
            tx.query_row(&format!("SELECT count(*) FROM main.\"{table}\""), [], |r| {
                r.get(0)
            })?;
        if in_copy > rows.len() as i64 {
            tx.execute(
                &format!(
                    "DELETE FROM main.\"{table}\" \
                     WHERE ({0}) NOT IN (SELECT {0} FROM live.\"{table}\")",
                    key.join(", ")
                ),
                [],
            )?;
        }
    }
    tx.commit()?;
    copy.execute_batch("DETACH live;")?;
    Ok(saved)
}

/// How long the cutover waits for reads already running when it starts the swap. An agent's
/// call holds nothing the cutover waits on until its first read has its lock, which can take
/// up to the 10-second `yapstack_schema::BUSY_TIMEOUT`; from then on it has a 2-second lock
/// wait and a 3-second budget. A call still waiting for that first lock when the hold starts
/// waits for the hold instead and then finds the journal.
pub const READERS_FINISH_WITHIN: Duration = Duration::from_secs(6);

/// Wait up to `wait` until no other connection has `db` open, then keep every other one out
/// until the returned connection is dropped. Every connection to a WAL database holds a shared
/// lock on the file for as long as it is open, between statements too; a connection in
/// exclusive locking mode needs the file to itself before it can read, and then keeps that
/// lock. It changes nothing in the file. Dropping it deletes `db`'s `-wal` by name.
pub fn keep_readers_out(db: &Path, wait: Duration) -> rusqlite::Result<Connection> {
    let only = Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    only.busy_timeout(wait)?;
    only.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    only.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })?;
    Ok(only)
}

/// Discard the legacy copy-architecture database (`yapstack.sync.db`) and its stale
/// `_yapstack_sync_meta` watermarks. Uniform-reset (§3): the pre-cutover copy on an
/// already-enabled device holds merged data that is discarded and re-pulled into the
/// now-CRR live DB (where it is finally visible). Idempotent / best-effort.
pub fn discard_legacy_sync_copy(live_db: &Path) {
    let legacy = sync_db_path(live_db);
    if legacy.exists() {
        tracing::info!(
            "sync: discarding legacy copy-architecture DB at {} (data re-captured/re-pulled into the CRR live DB)",
            legacy.display()
        );
    }
    remove_db_files(&legacy);
}

/// The points of the cutover where a test can write to the library or inject a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutoverStep {
    /// The next thing is the VACUUM INTO.
    BeforeVacuum,
    /// Right after the VACUUM INTO, with the app still writing. A failure here leaves the
    /// live DB byte-identical and produces no backup.
    AfterVacuum,
    /// The copy has caught up once, and the app is still writing.
    BeforeHold,
    /// The copy holds everything the app has saved, and later writes are waiting.
    CaughtUp,
    /// After the staging→live rename + reopen. A failure here exercises the backup→live
    /// rollback that restores the byte-identical original live DB.
    AfterRename,
    /// Windows refused one of the two renames because another program has the file open. The
    /// rename is about to be tried again; a failure here is ignored.
    RenameHeld,
    /// BETWEEN the two renames (live→backup done, staging→live not started). A failure here
    /// does NOT roll back: it leaves the mid-swap state on disk, as a crash would, for the
    /// journal + `recover_interrupted_cutover` to resolve (F1).
    BetweenRenames,
}

/// Perform the enable-time CRR cutover on the LIVE DB. See the module section above
/// for the full sequence. Idempotent: a no-op (returns `Ok`) if the live DB is
/// already CRR-prepared. On ANY failure the live DB is restored byte-identically and
/// the verbatim error is returned; the app's DB pool is always left reopened.
pub fn perform_cutover(live_db: &Path, db_service: &impl LibraryHost) -> Result<(), String> {
    cutover_with_steps(live_db, db_service, &|_| Ok(()))
}

pub fn cutover_with_steps(
    live_db: &Path,
    db_service: &impl LibraryHost,
    at_step: &impl Fn(CutoverStep) -> Result<(), String>,
) -> Result<(), String> {
    // Two runs would share the staging file and the journal. A second one (the setup dialog
    // closed and opened again) waits here, then finds the work done in step 1.
    static RUNNING: Mutex<()> = Mutex::new(());
    let _only_run = RUNNING.lock().unwrap_or_else(|e| e.into_inner());

    // Step 1: idempotency gate. An already-CRR live DB just needs its legacy copy gone.
    // An INDETERMINATE probe refuses outright: re-running the cutover would swap the file
    // and zero the watermarks on a DB we cannot prove needs it.
    match live_is_crr_prepared(live_db) {
        Ok(true) => {
            discard_legacy_sync_copy(live_db);
            // Item 1: the staging-block watermark reset below is skipped on the idempotency path, but
            // `reconcile_account_binding` runs immediately after `perform_cutover` on BOTH production
            // paths (`sync_enable`, `start_drain_if_enabled`) and resets+binds on any tenant mismatch
            // — including a missing (None) binding — so no separate unbound-reset is needed here.
            return Ok(());
        }
        Ok(false) => {}
        Err(e) => {
            return Err(format!(
                "cutover refused: could not determine whether the live database is already \
                 sync-prepared ({e}). It may be locked by another program (antivirus, a backup \
                 agent); close it and try again."
            ))
        }
    }

    // F1.4 empty-live guard (belt-and-suspenders on top of boot recovery): refuse to cut
    // over a live DB that looks freshly auto-created while recovery artifacts still exist —
    // that exact pattern (an empty live created by DbService::open after an interrupted
    // swap) is the data-loss trap. Boot recovery should have run first; if we still see
    // this, surface an error rather than enshrining the empty DB as the new sync DB.
    if recovery_artifacts_present(live_db) && live_has_no_user_rows(live_db) {
        return Err(
            "cutover refused: the live database looks freshly created while cutover recovery \
             artifacts (journal/backup/staging) are present. Restart the app so boot recovery \
             can restore your data before enabling sync."
                .to_string(),
        );
    }

    let staging = cutover_staging_path(live_db);
    let backup = backup_db_path(live_db);
    remove_db_files(&staging); // clear any partial staging from a prior aborted run

    // Until the row counts are compared again in step 8, or the swap is abandoned.
    let _renumbering_paused = db_service.pause_renumbering();

    at_step(CutoverStep::BeforeVacuum)?;

    // Step 2 (spike): VACUUM INTO reads the live DB and writes a fresh compacted copy;
    // the live DB is never opened for write. The rows are hashed from the copy itself, so
    // step 3b compares the live DB with what was really copied.
    let copied = copy_library(live_db, &staging)?;

    if let Err(e) = at_step(CutoverStep::AfterVacuum) {
        remove_db_files(&staging);
        return Err(e);
    }

    // Step 3: transform the staging copy into CRR form, reinstate the app-layer
    // invariants, reset watermarks to zero (§3 uniform reset), catch up with the live DB,
    // checkpoint, drop handle.
    let prep = (|| {
        let db = CrsqlDb::open(&staging).map_err(|e| e.to_string())?;
        let conn = db.conn();
        convert_library(conn)?;
        // Step 3b: the app has been writing to the live DB all along. Carry those writes over
        // while it goes on, then the last few with the write turn held. Every writer of the
        // file takes that turn, so from here until it is released, when this function is done
        // with the swap or has put the original back, a write waits instead of landing in the
        // file about to be replaced.
        let catch_up = |copied: &RowHashes| {
            catch_up_copy(conn, live_db, copied).map_err(|e| format!("catch up: {e}"))
        };
        let copied = catch_up(&copied)?;
        at_step(CutoverStep::BeforeHold)?;
        let writes_held = yapstack_common::write_turnstile::WriteTurnstile::process().acquire();
        let saved = catch_up(&copied)?;
        // Pre-swap counts across ALL user tables (F5) — the data-preservation oracle and the
        // journal's content marker.
        let pre_counts =
            all_user_table_row_counts(live_db).map_err(|e| format!("pre-swap row counts: {e}"))?;
        // Step 4a: merge the -wal into the file before we drop the handle + rename.
        // F2: the checkpoint result is load-bearing — verify a FULL checkpoint (busy=0,
        // 0 frames remaining) before we later force-remove the staging sidecars, or we
        // would silently drop un-checkpointed frames.
        // `log`/`checkpointed` are -1 when the DB is NOT in WAL mode (staging comes from
        // `VACUUM INTO`, whose target defaults to rollback-journal mode) — that means
        // there is no -wal to fold, which is fine. Only `busy != 0` (a lock blocked it) or
        // `log > 0` (frames still in an active -wal) indicate a non-self-contained file.
        let (busy, log, ckpt): (i64, i64, i64) = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(|e| e.to_string())?;
        if busy != 0 || log > 0 {
            return Err(format!(
                "staging checkpoint incomplete (busy={busy}, log_frames={log}, checkpointed={ckpt})"
            ));
        }
        Ok((writes_held, saved, pre_counts))
    })();
    let (_writes_held, saved, pre_counts) = match prep {
        Ok(prepared) => prepared,
        Err(e) => {
            remove_db_files(&staging);
            return Err(format!(
                "cutover staging prep failed (live DB untouched): {e}"
            ));
        }
    };

    if let Err(e) = at_step(CutoverStep::CaughtUp) {
        remove_db_files(&staging);
        return Err(e);
    }

    // Step 4b: quiesce + drop ALL live handles so the file can be renamed.
    if let Err(e) = db_service.close_for_swap() {
        let _ = db_service.reopen();
        remove_db_files(&staging);
        return Err(format!("cutover could not quiesce the DB pool: {e}"));
    }

    // Step 5b: preserve any pre-existing backup by MOVING it aside with a timestamp
    // suffix — NEVER delete a backup without positive proof it is stale (F1.3). Disk is
    // cheap; a user's transcripts are not. The "kept forever, never auto-deleted" promise
    // now holds.
    if backup.exists() {
        let aside = live_db.with_file_name(format!(
            "yapstack.db.pre-sync-backup.{}",
            timestamp_suffix()
        ));
        tracing::info!(
            "sync: pre-existing backup found — moving it aside to {} (never deleted)",
            aside.display()
        );
        if let Err(e) = move_db_aside(&backup, &aside) {
            // Going on would rename the live DB over that backup.
            let _ = db_service.reopen();
            remove_db_files(&staging);
            return Err(swap_error(
                &e,
                format!("cutover could not move the earlier backup aside (live DB in place): {e}"),
            ));
        }
    }

    // Step 5c: DURABLE CUTOVER JOURNAL (F1.1). Written + fsynced BEFORE the first rename.
    // From here on, boot recovery — not file presence — is the source of truth: a crash
    // between the two renames is completed or rolled back by `recover_interrupted_cutover`.
    let mut journal = CutoverJournal {
        version: CUTOVER_JOURNAL_VERSION,
        phase: CutoverPhase::SwapStarted,
        live_file: file_name_string(live_db),
        backup_file: file_name_string(&backup),
        staging_file: file_name_string(&staging),
        pre_counts: pre_counts.clone(),
        live_size: std::fs::metadata(live_db).map(|m| m.len()).unwrap_or(0),
    };
    if let Err(e) = write_journal(live_db, &journal) {
        let _ = db_service.reopen();
        remove_db_files(&staging);
        return Err(format!(
            "cutover could not write the recovery journal (live DB untouched): {e}"
        ));
    }

    // Step 5d: the journal turns new reads away; wait for the ones already running. An agent
    // that opened the file before the journal was written would otherwise go on reading
    // across the swap: on macOS and Linux nothing stops the rename, and it fails with "disk
    // I/O error" or reads the old file through the new file's -wal.
    let readers_out = match keep_readers_out(live_db, READERS_FINISH_WITHIN) {
        Ok(held) => held,
        Err(e) => {
            remove_journal(live_db);
            let _ = db_service.reopen();
            remove_db_files(&staging);
            tracing::error!(
                "sync: cutover could not quiesce the database: another program is still reading it ({e})"
            );
            return Err(LIBRARY_IN_USE.to_string());
        }
    };

    // Windows will not rename a file that is open, even by this process, so there the hold
    // ends here; a reader that opens the file from now on makes the rename wait, as before.
    // Elsewhere it lasts through the rename below, so such a reader waits on the lock and then
    // finds the journal.
    let readers_out = (!cfg!(windows)).then_some(readers_out);

    // Step 5e: remove stale sidecars for both files. Safe now: `close_for_swap` and the
    // staging prep BOTH confirmed a FULL checkpoint (0 frames), so the main files are
    // self-contained and the -wal/-shm hold nothing (F2), and no reader has them.
    remove_sidecars(live_db);
    remove_sidecars(&staging);

    // Step 6a: rename live→backup, then fsync the directory so the rename is durable, then
    // advance the journal phase. Recovery treats SwapStarted-with-live-missing identically
    // to BackupMoved, so a crash before the phase write is still handled safely.
    let while_held = || {
        let _ = at_step(CutoverStep::RenameHeld);
    };
    let moved = rename_when_free(live_db, &backup, &while_held);
    // Closed before anything opens the library again, or that would wait on this hold. Its
    // -wal is already gone from the live path, so the -wal it deletes on close is nobody's.
    drop(readers_out);
    if let Err(e) = moved {
        remove_journal(live_db);
        let _ = db_service.reopen();
        remove_db_files(&staging);
        return Err(swap_error(
            &e,
            format!("cutover rename live→backup failed (live DB in place): {e}"),
        ));
    }
    fsync_live_dir(live_db);
    journal.phase = CutoverPhase::BackupMoved;
    let _ = write_journal(live_db, &journal);

    // Injected crash BETWEEN the two renames: leave the mid-swap state on disk (live
    // missing, backup + staging present, journal at BackupMoved) for a boot-recovery test.
    at_step(CutoverStep::BetweenRenames)?;

    // Step 6b: rename staging→live, fsync the directory, advance the journal phase.
    if let Err(e) = rename_when_free(&staging, live_db, &while_held) {
        // live→backup happened but staging→live failed: restore the original from backup.
        let _ = rename_when_free(&backup, live_db, &|| {});
        if !resume_on_live(live_db, db_service) {
            tracing::error!("sync: cutover rename staging→live failed: {e}");
            return Err(RESTART_TO_RECOVER.to_string());
        }
        remove_db_files(&staging);
        return Err(swap_error(
            &e,
            format!("cutover rename staging→live failed; rolled back: {e}"),
        ));
    }
    fsync_live_dir(live_db);
    journal.phase = CutoverPhase::SwapCompleted;
    let _ = write_journal(live_db, &journal);

    // Step 7: reopen on the now-CRR live DB.
    let undo = |why: String| Err(rollback_to_backup(live_db, &backup, db_service, why));
    if let Err(e) = db_service.reopen() {
        return undo(format!("cutover reopen failed: {e}"));
    }

    if let Err(e) = at_step(CutoverStep::AfterRename) {
        return undo(e);
    }

    // Step 8: verify EVERY user table's row count survived exactly (F5).
    match all_user_table_row_counts(live_db) {
        Ok(post) if post == pre_counts => {}
        Ok(post) => {
            return undo(format!(
                "cutover row-count mismatch (pre {pre_counts:?} != post {post:?})"
            ))
        }
        Err(e) => return undo(format!("cutover post-swap count read failed: {e}")),
    }

    // Step 8b: verify nothing reached the old file after the last catch-up, not even an
    // edit, which leaves every count the same.
    match Connection::open(&backup).and_then(|old| row_hashes(&old, "main")) {
        Ok(left_behind) if left_behind == saved => {}
        Ok(_) => {
            return undo("cutover missed a change to the database during the swap".to_string())
        }
        Err(e) => {
            return undo(format!(
                "cutover post-swap read of the old file failed: {e}"
            ))
        }
    }

    // Verified and durable. Remove the journal LAST — its absence is what tells boot
    // recovery there is nothing to do. The backup is KEPT forever (never auto-deleted).
    remove_journal(live_db);

    // Success. The legacy copy (if any) is now redundant; discard it.
    discard_legacy_sync_copy(live_db);
    tracing::info!(
        "sync: CRR cutover complete — live DB is now the sync DB; pre-sync backup kept at {}",
        backup.display()
    );
    Ok(())
}

/// True if Windows refused to rename a file because another program has it open.
pub fn held_by_another_program(e: &std::io::Error) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    cfg!(windows) && e.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
}

/// Rename one of the library's files, waiting up to 5 seconds for another program to let go
/// of it: an AI app partway through a read, or a virus scan. The cutover journal turns new
/// reads away, and one already running stops within 3 seconds. `while_held` runs before each
/// new try. Any other error fails at once.
pub fn rename_when_free(from: &Path, to: &Path, while_held: &impl Fn()) -> std::io::Result<()> {
    let give_up = Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::rename(from, to) {
            Err(e) if held_by_another_program(&e) && Instant::now() < give_up => {
                while_held();
                std::thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

/// What the setup dialog says when another program has the library open at the swap.
pub const LIBRARY_IN_USE: &str =
    "Another program is using your library. Close it, then turn on sync again.";

/// What to tell the user about a rename that failed with `e`. `detail` is for the log when
/// there is something they can do about it.
pub fn swap_error(e: &std::io::Error, detail: String) -> String {
    if held_by_another_program(e) {
        tracing::error!("sync: {detail}");
        return LIBRARY_IN_USE.to_string();
    }
    detail
}

/// Restore the original live DB from its backup after a post-rename failure, then
/// reopen the pool. Best-effort: the backup is the source of truth for recovery.
///
/// Returns what to tell the user: `why` the swap is undone, and how that ended.
pub fn rollback_to_backup(
    live_db: &Path,
    backup: &Path,
    db_service: &impl LibraryHost,
    why: String,
) -> String {
    // Drop any live pool BEFORE renaming: this helper is reached after a SUCCESSFUL
    // `reopen()` (post-rename fault / row-count mismatch), so the pool holds open
    // handles on `live_db`. On Windows a `rename`/`remove_file` over a file SQLite
    // still has open fails with a sharing violation (the VFS opens without
    // FILE_SHARE_DELETE); unix tolerates it, which is why this was invisible on macOS.
    // No checkpoint (`close_for_swap`) — the CRR live is being discarded, and a
    // checkpoint gate could refuse to drop and re-strand the handles.
    db_service.discard_pool();
    // Move the (now-CRR) failed live aside, then restore the byte-identical backup.
    let failed = failed_db_path(live_db);
    remove_db_files(&failed);
    let moved_aside = rename_when_free(live_db, &failed, &|| {}).is_ok();
    remove_sidecars(live_db);
    let cleared = if moved_aside {
        set_leftover_journal_aside(live_db)
    } else if presence(&rollback_journal_path(live_db)) == Presence::Absent {
        Ok(())
    } else {
        // The converted library is still there and needs its -journal, so both stay.
        Err(std::io::Error::other(
            "the converted library couldn't be moved aside",
        ))
    };
    let restored = cleared.and_then(|()| rename_when_free(backup, live_db, &|| {}));
    let rolled_back = restored.is_ok();
    match restored {
        // Only NOW is the scratch copy redundant: the pre-sync original is back at the
        // live path. Deleting it before this point would delete the only current copy.
        Ok(()) => remove_db_files(&failed),
        Err(e) => {
            // Documented Windows failure mode (a sharing violation on the live path). The
            // scratch we just moved aside is the user's CURRENT data — never delete it.
            // Put it back at the live path if we can; otherwise leave it where it is and
            // name the exact path that holds it.
            if moved_aside && put_converted_back(live_db).is_ok() {
                tracing::error!(
                    "sync: CRITICAL — cutover rollback could not restore the backup {} → {}: {e}; \
                     the post-cutover DB was moved back into place at {} and the pre-sync data is \
                     intact at the backup path — nothing was deleted",
                    backup.display(),
                    live_db.display(),
                    live_db.display()
                );
            } else {
                tracing::error!(
                    "sync: CRITICAL — cutover rollback could not restore the backup {} → {}: {e}; \
                     your data is intact at {} (pre-sync) and {} (post-cutover) — nothing was \
                     deleted; restore one of them over {} manually",
                    backup.display(),
                    live_db.display(),
                    backup.display(),
                    if moved_aside {
                        failed.display()
                    } else {
                        live_db.display()
                    },
                    live_db.display()
                );
            }
        }
    }
    if !resume_on_live(live_db, db_service) {
        tracing::error!("sync: {why}");
        return RESTART_TO_RECOVER.to_string();
    }
    if rolled_back {
        format!("{why}; rolled back")
    } else {
        format!(
            "{why}. The library from before couldn't be put back; it's kept at {}",
            backup.display()
        )
    }
}

/// Shown when a swap could be neither finished nor undone (see [`resume_on_live`]).
pub const RESTART_TO_RECOVER: &str = "Turning on sync didn't finish, and YapStack can't open your \
    library right now. Nothing is lost: restart YapStack to open it again.";

/// Go back to using the live DB after a swap that was undone, and drop the journal so the
/// next boot doesn't recover a state already restored. If no file could be put back at the
/// live path, returns false and keeps both the journal and the DB closed: opening it would
/// create an empty library there, which boot recovery would then take for the real one.
pub fn resume_on_live(live_db: &Path, db_service: &impl LibraryHost) -> bool {
    fsync_live_dir(live_db);
    if !definitely_present(live_db) {
        tracing::error!(
            "sync: CRITICAL — nothing is at {} after a failed cutover; the library stays closed \
             until the next launch restores it from the copies beside it",
            live_db.display()
        );
        return false;
    }
    remove_journal(live_db);
    let _ = db_service.reopen();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::library;

    /// Build a journal for a test scenario at `phase` with the given content marker.
    fn test_journal(live: &Path, phase: CutoverPhase, pre_counts: Vec<(String, i64)>) {
        write_journal(
            live,
            &CutoverJournal {
                version: CUTOVER_JOURNAL_VERSION,
                phase,
                live_file: file_name_string(live),
                backup_file: file_name_string(&backup_db_path(live)),
                staging_file: file_name_string(&cutover_staging_path(live)),
                pre_counts,
                live_size: 0,
            },
        )
        .unwrap();
    }

    /// Boot-recovery matrix — (journal + BackupMoved, valid staging) → complete the swap.
    #[test]
    fn recovery_matrix_journal_backup_moved_valid_staging_completes() {
        let (_dir, path) = library();
        let counts = all_user_table_row_counts(&path).unwrap();
        let backup = backup_db_path(&path);
        let staging = cutover_staging_path(&path);
        std::fs::copy(&path, &staging).unwrap(); // a valid staging candidate
        std::fs::rename(&path, &backup).unwrap(); // live→backup done
        test_journal(&path, CutoverPhase::BackupMoved, counts.clone());

        recover_interrupted_cutover(&path).unwrap();

        assert!(path.exists(), "staging→live completed");
        assert!(!staging.exists(), "valid staging consumed");
        assert!(backup.exists(), "backup kept");
        assert!(!cutover_journal_path(&path).exists(), "journal removed");
        assert_eq!(all_user_table_row_counts(&path).unwrap(), counts);
    }

    /// Boot-recovery matrix — (no journal, live missing, backup present) → restore backup.
    #[test]
    fn recovery_matrix_no_journal_live_missing_backup_restores() {
        let (_dir, path) = library();
        let counts = all_user_table_row_counts(&path).unwrap();
        let backup = backup_db_path(&path);
        std::fs::rename(&path, &backup).unwrap();
        assert!(!path.exists());

        recover_interrupted_cutover(&path).unwrap();

        assert!(path.exists(), "restored from backup");
        assert!(backup.exists(), "backup kept (copied, not consumed)");
        assert_eq!(all_user_table_row_counts(&path).unwrap(), counts);
        assert!(!cutover_journal_path(&path).exists());
    }

    /// Boot-recovery matrix — (no journal, live missing, staging only) → restore staging.
    #[test]
    fn recovery_matrix_no_journal_live_missing_staging_only_restores() {
        let (_dir, path) = library();
        let counts = all_user_table_row_counts(&path).unwrap();
        let staging = cutover_staging_path(&path);
        std::fs::rename(&path, &staging).unwrap(); // staging is the only copy
        assert!(!path.exists());

        recover_interrupted_cutover(&path).unwrap();

        assert!(path.exists(), "restored from staging");
        assert!(!staging.exists(), "staging consumed (it was the only copy)");
        assert_eq!(all_user_table_row_counts(&path).unwrap(), counts);
    }

    /// Boot-recovery matrix — (journal present but staging corrupt) → roll back to backup,
    /// deleting nothing except the completed journal.
    #[test]
    fn recovery_matrix_journal_present_staging_corrupt_rolls_back_to_backup() {
        let (_dir, path) = library();
        let counts = all_user_table_row_counts(&path).unwrap();
        let backup = backup_db_path(&path);
        let staging = cutover_staging_path(&path);
        std::fs::rename(&path, &backup).unwrap();
        std::fs::write(&staging, b"not a sqlite database").unwrap(); // corrupt staging
        test_journal(&path, CutoverPhase::BackupMoved, counts.clone());

        recover_interrupted_cutover(&path).unwrap();

        assert!(path.exists(), "restored from backup (staging was corrupt)");
        assert!(backup.exists(), "backup kept");
        assert!(staging.exists(), "corrupt staging NOT deleted");
        assert!(
            !cutover_journal_path(&path).exists(),
            "only the journal was removed"
        );
        assert_eq!(
            all_user_table_row_counts(&path).unwrap(),
            counts,
            "the real data is live"
        );
    }

    /// The same at the next launch: the copy can't be put back yet (a full disk, or here a
    /// folder in the way). The app must not go on to create an empty library, however often
    /// it's opened, and gets the real one back once it can.
    #[test]
    fn a_restore_that_fails_at_launch_is_tried_again_at_the_next() {
        for journal in [true, false] {
            let (_dir, path) = library();
            let counts = all_user_table_row_counts(&path).unwrap();
            std::fs::rename(&path, backup_db_path(&path)).unwrap();
            if journal {
                test_journal(&path, CutoverPhase::BackupMoved, counts.clone());
            }
            let in_the_way = PathBuf::from(format!("{}.recover-tmp", path.display()));
            std::fs::create_dir(&in_the_way).unwrap();

            for _launch in 0..2 {
                let told = recover_interrupted_cutover(&path).expect_err("nothing to open");
                assert!(told.contains("Nothing is lost"), "{told}");
                assert!(!path.exists());
                assert_eq!(cutover_journal_path(&path).exists(), journal);
            }

            std::fs::remove_dir(&in_the_way).unwrap();
            recover_interrupted_cutover(&path).unwrap();
            assert_eq!(all_user_table_row_counts(&path).unwrap(), counts);
            assert!(!cutover_journal_path(&path).exists());
        }
    }

    /// A live path whose existence cannot be DETERMINED (here a self-referencing symlink:
    /// `stat` fails with ELOOP, so `Path::exists()` reports "missing" while `try_exists`
    /// errors) must make recovery do NOTHING. The pre-fix code read it as missing and
    /// copied a stale backup over it, then dropped the journal.
    #[cfg(unix)]
    #[test]
    fn recovery_does_nothing_when_the_live_probe_is_indeterminate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        std::os::unix::fs::symlink(&path, &path).unwrap();
        assert!(path.try_exists().is_err(), "fixture is indeterminate");
        assert!(!path.exists(), "…which `exists()` would call MISSING");

        let backup = backup_db_path(&path);
        std::fs::write(&backup, b"STALE-BACKUP").unwrap();
        test_journal(&path, CutoverPhase::BackupMoved, Vec::new());

        recover_interrupted_cutover(&path).unwrap();

        assert!(
            std::fs::symlink_metadata(&path).unwrap().is_symlink(),
            "the indeterminate live entry was NOT replaced by the stale backup"
        );
        assert!(
            cutover_journal_path(&path).exists(),
            "the journal is kept so the next boot can retry"
        );
        assert_eq!(std::fs::read(&backup).unwrap(), b"STALE-BACKUP");
    }

    /// `std::fs::copy` reproduces the source's read-only attribute, and the restore then
    /// fsyncs through a WRITE handle — ACCESS_DENIED on Windows, EACCES on unix — so a
    /// read-only backup would fail to restore on every boot. The copy must clear it.
    #[cfg(unix)]
    #[test]
    fn copy_into_live_clears_a_read_only_source_attribute() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("yapstack.db.pre-sync-backup");
        let live = dir.path().join("yapstack.db");
        std::fs::write(&src, b"backup-bytes").unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o444)).unwrap();

        copy_into_live(&src, &live).expect("a read-only backup must still restore");

        assert_eq!(std::fs::read(&live).unwrap(), b"backup-bytes");
        let mode = std::fs::metadata(&live).unwrap().permissions().mode();
        assert_eq!(mode & 0o200, 0o200, "the restored live DB must be writable");
        assert_eq!(mode & 0o022, 0, "…for the OWNER only, not the world");
    }

    /// An app that has let go of the library already, and opens it only to look at it.
    struct Closed(PathBuf);

    impl LibraryHost for Closed {
        fn close_for_swap(&self) -> rusqlite::Result<()> {
            Ok(())
        }
        fn reopen(&self) -> rusqlite::Result<()> {
            Connection::open(&self.0)?.query_row("SELECT count(*) FROM sessions", [], |_| Ok(()))
        }
        fn discard_pool(&self) {}
        fn pause_renumbering(&self) -> std::sync::MutexGuard<'_, ()> {
            unreachable!("only the start of a cutover pauses it")
        }
    }

    /// The library `path` as the disk filling up can leave it: swapped for a converted copy,
    /// with a change to that copy cut short, so its `-journal` is waiting to undo it.
    fn swapped_with_a_leftover_journal(path: &Path) {
        std::fs::copy(path, cutover_staging_path(path)).unwrap();
        std::fs::rename(path, backup_db_path(path)).unwrap();
        std::fs::rename(cutover_staging_path(path), path).unwrap();
        let db = CrsqlDb::open(path).unwrap();
        db.conn()
            .execute_batch("PRAGMA journal_mode=DELETE;")
            .unwrap();
        convert_library(db.conn()).unwrap();
        // So little cache that the change reaches the file before it's committed.
        db.conn()
            .execute_batch(
                "PRAGMA cache_size=1; BEGIN; \
                 CREATE TABLE cut_short AS SELECT * FROM segments; \
                 INSERT INTO cut_short (text) VALUES (hex(zeroblob(200000))); \
                 UPDATE sessions SET title = 'cut short';",
            )
            .unwrap();
        let journal = rollback_journal_path(path);
        let cut_short = [path, &journal].map(|p| std::fs::read(p).unwrap());
        drop(db);
        std::fs::write(path, &cut_short[0]).unwrap();
        std::fs::write(&journal, &cut_short[1]).unwrap();
    }

    fn titles(path: &Path) -> Vec<String> {
        let conn = Connection::open(path).unwrap();
        let intact: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(intact, "ok");
        let mut stmt = conn
            .prepare("SELECT title FROM sessions ORDER BY id")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    /// The disk filled up while the converted library was opened. The original comes back
    /// without the `-journal` that belongs to the converted one.
    #[test]
    fn a_rollback_takes_the_converted_librarys_journal_away() {
        let (_dir, path) = library();
        let original = std::fs::read(&path).unwrap();
        swapped_with_a_leftover_journal(&path);

        let told = rollback_to_backup(
            &path,
            &backup_db_path(&path),
            &Closed(path.clone()),
            "injected".to_string(),
        );

        assert_eq!(told, "injected; rolled back");
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(titles(&path), ["First", "Second"]);
        assert!(!live_is_crr_prepared(&path).unwrap());
        let failed = failed_db_path(&path);
        for gone in [
            rollback_journal_path(&path),
            rollback_journal_path(&failed),
            failed,
        ] {
            assert!(!gone.exists(), "{}", gone.display());
        }
    }

    /// The same, with the app stopped before the original was back. The next launch puts it
    /// there, and must not leave it beside that `-journal` either.
    #[test]
    fn recovery_takes_a_converted_librarys_journal_away() {
        for cutover_journal in [true, false] {
            let (_dir, path) = library();
            let counts = all_user_table_row_counts(&path).unwrap();
            swapped_with_a_leftover_journal(&path);
            if cutover_journal {
                test_journal(&path, CutoverPhase::SwapCompleted, counts);
            }
            std::fs::rename(&path, failed_db_path(&path)).unwrap();

            recover_interrupted_cutover(&path).unwrap();

            assert!(!rollback_journal_path(&path).exists());
            assert_eq!(titles(&path), ["First", "Second"]);
            assert!(!live_is_crr_prepared(&path).unwrap());
        }
    }

    /// If the original can't be put back, the converted library stays, and stays readable: it
    /// keeps the `-journal` it needs.
    #[test]
    fn a_rollback_that_fails_leaves_the_converted_library_its_journal() {
        for blocked in [false, true] {
            let (_dir, path) = library();
            swapped_with_a_leftover_journal(&path);
            let backup = backup_db_path(&path);
            if blocked {
                std::fs::create_dir(failed_db_path(&path)).unwrap(); // it can't be moved aside
            } else {
                std::fs::rename(&backup, path.with_extension("elsewhere")).unwrap();
            }

            let told = rollback_to_backup(
                &path,
                &backup,
                &Closed(path.clone()),
                "injected".to_string(),
            );

            assert!(!told.contains("rolled back"), "{told}");
            assert_eq!(backup.exists(), blocked);
            assert_eq!(titles(&path), ["First", "Second"]);
            assert!(live_is_crr_prepared(&path).unwrap());
        }
    }

    /// The converted library is never at the live path without its `-journal`: if that can't be
    /// put back, the library isn't either.
    #[test]
    fn a_converted_library_goes_back_only_after_its_journal() {
        let (_dir, path) = library();
        let (failed, journal) = (failed_db_path(&path), rollback_journal_path(&path));
        swapped_with_a_leftover_journal(&path);
        std::fs::rename(&path, &failed).unwrap();
        set_leftover_journal_aside(&path).unwrap();
        std::fs::create_dir(&journal).unwrap(); // it can't be put back

        put_converted_back(&path).unwrap_err();
        assert!(!path.exists());
        assert!(failed.is_file());
        assert!(rollback_journal_path(&failed).is_file());

        std::fs::remove_dir(&journal).unwrap();
        put_converted_back(&path).unwrap();
        assert!(journal.is_file());
        assert_eq!(titles(&path), ["First", "Second"]);
        assert!(live_is_crr_prepared(&path).unwrap());
    }

    /// Without a `-journal`, the original can replace a converted library that can't be moved
    /// aside.
    #[test]
    fn a_rollback_needs_no_room_beside_a_library_without_a_journal() {
        let (_dir, path) = library();
        let original = std::fs::read(&path).unwrap();
        swapped_with_a_leftover_journal(&path);
        titles(&path); // opening it uses up the `-journal`
        assert!(!rollback_journal_path(&path).exists());
        std::fs::create_dir(failed_db_path(&path)).unwrap(); // it can't be moved aside

        let told = rollback_to_backup(
            &path,
            &backup_db_path(&path),
            &Closed(path.clone()),
            "injected".to_string(),
        );

        assert_eq!(told, "injected; rolled back");
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }
}
