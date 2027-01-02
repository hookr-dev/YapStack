// SPDX-License-Identifier: AGPL-3.0-only
//! Durable audio upload queue + background uploader (audio round-trip S1, D4/D9).
//!
//! Audio is a **best-effort background lane, independent of the correctness-critical
//! changeset outbox**: recording is NEVER blocked by an upload. On session finalize /
//! dictation save the desktop enqueues `(part_id, source_file, session_id)` at NORMAL
//! priority; the re-runnable backfill walk (D9) enqueues existing local parts at LOW
//! priority. The uploader drains ONE blob at a time (so a 599 MB upload never starves the
//! UI or the changeset drain), NORMAL before LOW, sealing each source file to an encrypted
//! temp file (O(chunk) memory), content-addressing it, and pushing it through the
//! existence-checked presign (D8).
//!
//! ## Server completeness invariant (owner)
//! Every device treats audio that exists locally but not on the server as outstanding
//! upload debt. The enforcing mechanisms are (a) finalize-enqueue and (b) the re-runnable
//! idempotent backfill walk — both applied on EVERY device that ever recorded locally.
//!
//! ## Durability & state machine
//! `_yapstack_audio_upload_queue` is a LOCAL, non-CRR'd table (underscore-prefixed like the
//! outbox), so it survives restart and never syncs. Each entry moves
//! `pending → sealing → uploading → done`, or `→ failed` (with `attempts` + `last_error`).
//! A failure that waiting can clear puts it back to `pending` and pauses the lane instead
//! ([`Uploader`]).
//! Failures are surfaced through [`lane_status`] under a DISTINCT lane label — never silent
//! (repo posture; SYNC_REMEDIATION F2). Retryable on app start ([`reset_in_flight`] +
//! [`retry_failed`]) and via a manual-retry seam. Enqueue is INSERT-OR-IGNORE by `part_id`,
//! so both finalize-enqueue and the backfill walk are idempotent.
//!
//! Deleted-part entries are dropped SILENTLY (not surfaced as errors), per D9.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OptionalExtension};

use crate::transport::{StoredAudio, SyncTransport};
use crate::SyncError;
use yapstack_common::write_turnstile::WriteTurnstile;
use yapstack_crypto::audio_stream::{open_blob, seal_blob, sealed_len, AudioIdentity, AudioKeys};

/// Filename prefix for the encrypted download temp files the fetch path writes (S3). A
/// distinct prefix (separate from the upload [`SEAL_TEMP_PREFIX`]) lets a startup sweep
/// reclaim a partial download a crash left behind WITHOUT ever touching a file it did not
/// create.
pub const FETCH_TEMP_PREFIX: &str = "yapstack-audio-fetch-";

/// Filename prefix for the encrypted seal temp files the uploader writes (advisory A3).
/// A distinct, unambiguous prefix makes an orphaned temp (left by a crash mid-seal)
/// identifiable so [`sweep_orphan_temps`] can reclaim it WITHOUT ever touching a file it
/// did not create.
pub const SEAL_TEMP_PREFIX: &str = "yapstack-audio-seal-";

/// NORMAL lane — new recordings; drained before the backfill lane.
pub const PRIORITY_NORMAL: i64 = 0;
/// LOW lane — the D9 backfill of the existing local library; drains only when NORMAL empty.
pub const PRIORITY_BACKFILL: i64 = 1;

const WALK_DONE_KEY: &str = "audio_backfill_walk_completed_at";

/// How far [`Uploader::check_one`] has come: the last part, or [`ALL_CHECKED`].
const CHECKED_KEY: &str = "audio_uploads_checked_through";
const ALL_CHECKED: &str = "all";

/// Total attempts (first try + retries) a background-lane DB write makes before giving up
/// on a BUSY/locked database. See [`with_busy_retry`].
const BUSY_RETRY_ATTEMPTS: u32 = 5;

/// Backoff before the FIRST retry; doubles each attempt (200ms → 400 → 800 → 1.6s, ~3s of
/// total patience on top of the connection's own `busy_timeout`).
const BUSY_RETRY_BASE_DELAY: Duration = Duration::from_millis(200);

/// True when `e` is SQLite's transient contention class — `SQLITE_BUSY` (including the
/// `SQLITE_BUSY_SNAPSHOT` extended code, which the busy handler itself does NOT retry) or
/// `SQLITE_LOCKED`. These say "someone else holds the write lock right now", never "your
/// statement or data is wrong", so they are safe to retry verbatim.
#[must_use]
pub fn is_busy_error(e: &SyncError) -> bool {
    matches!(
        e,
        SyncError::Sqlite(rusqlite::Error::SqliteFailure(err, _))
            if matches!(
                err.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

/// Run a background-lane DB operation, retrying it with backoff while the database is BUSY.
///
/// The audio lane is a BEST-EFFORT BACKGROUND lane: at boot it contends with the changeset
/// drain's merge/capture transactions and the app's own writer, and a transient
/// "database is locked" there must NEVER become a user-visible failure (it previously
/// aborted the whole backfill walk for the session — the walk only re-ran on the next app
/// start). The connection's `busy_timeout` already waits out short holds; this adds a
/// second, coarser layer for the long ones. Only the BUSY class is retried — a real SQL or
/// schema error returns on the first attempt, unchanged and un-delayed.
///
/// Sleeps on the calling thread (the lane owns an OS thread), and only ever after an
/// observed BUSY — an uncontended call pays nothing.
///
/// # Errors
/// The operation's own error: the last BUSY error after [`BUSY_RETRY_ATTEMPTS`] attempts,
/// or any non-BUSY error immediately.
pub fn with_busy_retry<T, F>(op_label: &str, mut op: F) -> Result<T, SyncError>
where
    F: FnMut() -> Result<T, SyncError>,
{
    let mut delay = BUSY_RETRY_BASE_DELAY;
    let mut attempt = 1u32;
    loop {
        match op() {
            Ok(v) => return Ok(v),
            Err(e) if is_busy_error(&e) && attempt < BUSY_RETRY_ATTEMPTS => {
                tracing::debug!(
                    target: "yapstack::sync",
                    lane = "audio",
                    op = op_label,
                    attempt,
                    "database busy; retrying after backoff"
                );
                std::thread::sleep(delay);
                delay *= 2;
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// The upload lane's entry lifecycle (durable in `state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadState {
    Pending,
    Sealing,
    Uploading,
    Done,
    Failed,
    /// Uploaded once, but the relay was restored from a backup since and may not have it.
    Recheck,
    /// Neither this device nor the relay has the audio.
    Missing,
}

impl UploadState {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            UploadState::Pending => "pending",
            UploadState::Sealing => "sealing",
            UploadState::Uploading => "uploading",
            UploadState::Done => "done",
            UploadState::Failed => "failed",
            UploadState::Recheck => "recheck",
            UploadState::Missing => "missing",
        }
    }
}

/// The crypto context the uploader needs to seal a blob: the account vault key, the tenant
/// id (16-byte UUID), and the current vault-key rotation epoch. Supplied by the desktop
/// (vault key from the OS keychain) when it starts the lane; the engine never persists it.
#[derive(Clone, PartialEq, Eq)]
pub struct AudioSealContext {
    pub vault_key: [u8; 32],
    pub tenant_id: [u8; 16],
    pub epoch: u32,
}

/// A queued entry the uploader is about to process.
#[derive(Debug, Clone)]
pub struct QueueEntry {
    pub part_id: String,
    pub source_path: String,
    pub session_id: String,
    pub priority: i64,
    pub attempts: i64,
}

/// Point-in-time lane counts for the drain-health/status surface. Carries a DISTINCT lane
/// label so the desktop shows audio-upload health separately from changeset sync (never
/// silent). `failed` is the load-bearing "needs attention" number.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AudioLaneStatus {
    pub pending: u64,
    pub sealing: u64,
    pub uploading: u64,
    pub done: u64,
    pub failed: u64,
    pub missing: u64,
}

impl AudioLaneStatus {
    /// Outstanding work (not `done`, `failed` or `missing`).
    #[must_use]
    pub const fn outstanding(&self) -> u64 {
        self.pending + self.sealing + self.uploading
    }
}

/// One step of the uploader (it processes exactly ONE blob — the one-in-flight throttle).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrainStep {
    /// Nothing ready to upload.
    Idle,
    /// A blob reached the relay (or was already there via existence-checked dedup).
    Uploaded {
        part_id: String,
        already_exists: bool,
    },
    /// The entry's part row was deleted before upload — dropped silently (D9).
    DroppedDeleted { part_id: String },
    /// The relay was asked whether it still has an uploaded blob. If not, it's queued again.
    Rechecked { part_id: String, present: bool },
    /// The same for one that isn't in the `recheck` state; see [`Uploader::check_one`].
    Checked { part_id: String, present: bool },
    /// Neither this device nor the relay has the audio. The entry waits for
    /// [`queue_returned`].
    Missing { part_id: String },
    /// Trying again won't help. The entry is marked `failed` and surfaced via [`lane_status`];
    /// for a recheck, all of them stop instead ([`StuckUploads::Rechecks`]).
    Failed { part_id: String, error: String },
    /// Trying again later can help. The entry still waits, and the lane should do nothing for
    /// `pause`.
    Waiting {
        part_id: String,
        error: String,
        pause: Duration,
    },
    /// The account has another key than the one this recording was encrypted under. Nothing was
    /// sent, and the entry still waits. Go on once this device has the account's key.
    OtherKey { part_id: String },
}

/// Create the durable local queue table (idempotent).
///
/// # Errors
/// Propagates any sqlite error.
pub fn ensure_queue_table(conn: &Connection) -> Result<(), SyncError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _yapstack_audio_upload_queue (\
            part_id     TEXT PRIMARY KEY, \
            source_path TEXT NOT NULL, \
            session_id  TEXT NOT NULL, \
            priority    INTEGER NOT NULL DEFAULT 0, \
            state       TEXT NOT NULL DEFAULT 'pending', \
            attempts    INTEGER NOT NULL DEFAULT 0, \
            last_error  TEXT, \
            sha256      TEXT, \
            size_bytes  INTEGER, \
            created_at  TEXT NOT NULL DEFAULT (datetime('now')), \
            updated_at  TEXT NOT NULL DEFAULT (datetime('now')));",
    )?;
    Ok(())
}

/// Enqueue a part for upload. INSERT-OR-IGNORE by `part_id` — idempotent, so finalize and
/// the backfill walk can both target the same part without duplicating work. Returns `true`
/// iff a new row was inserted.
///
/// The caller must have created the queue table ([`ensure_queue_table`]) — the walk and the
/// uploader lane do it ONCE at start rather than paying a `CREATE TABLE IF NOT EXISTS`
/// write-statement per row against a contended DB. [`enqueue_on_save`] (the ad-hoc
/// save-path entry point) still ensures it for its own callers.
///
/// The INSERT is wrapped in [`with_busy_retry`]: a boot-time lock held by the changeset
/// drain must not turn a queued upload into a lost one.
///
/// # Errors
/// Propagates any sqlite error (BUSY only after the retry budget is spent).
pub fn enqueue(
    conn: &Connection,
    part_id: &str,
    source_path: &str,
    session_id: &str,
    priority: i64,
) -> Result<bool, SyncError> {
    // One write turn per attempt (not across the retry backoff sleeps), so the backfill walk's
    // run of enqueues and the changeset drain's transactions take the lock in arrival order.
    let n = with_busy_retry("enqueue", || {
        let _turn = WriteTurnstile::process().acquire();
        Ok(conn.execute(
            "INSERT OR IGNORE INTO _yapstack_audio_upload_queue \
             (part_id, source_path, session_id, priority) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![part_id, source_path, session_id, priority],
        )?)
    })?;
    Ok(n > 0)
}

/// Enqueue on session finalize / dictation save (NORMAL priority). Ensures the queue table
/// exists first: this is the ad-hoc entry point (a Tauri command's own short-lived
/// connection), unlike the lane paths that ensure it once at start.
///
/// # Errors
/// Propagates any sqlite error.
pub fn enqueue_on_save(
    conn: &Connection,
    part_id: &str,
    source_path: &str,
    session_id: &str,
) -> Result<bool, SyncError> {
    with_busy_retry("ensure_queue_table", || ensure_queue_table(conn))?;
    enqueue(conn, part_id, source_path, session_id, PRIORITY_NORMAL)
}

/// Report of a backfill walk pass.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BackfillReport {
    /// Local parts examined.
    pub examined: u64,
    /// Newly enqueued (not already queued/done).
    pub enqueued: u64,
    /// Parts skipped because this device doesn't have their recording.
    pub missing_file: u64,
    /// Parts whose file is here but not in a folder this device records into. They aren't
    /// uploaded, so the walk isn't complete.
    pub not_own: u64,
    /// Parts whose enqueue FAILED (a still-locked DB after the retry budget, or a sqlite
    /// fault) and were stepped over so one part could not abort the pass. A non-zero count
    /// means the walk is NOT marked complete, so the next start retries exactly these.
    pub skipped: u64,
}

impl BackfillReport {
    /// True when this pass covered every examined part (nothing stepped over) and therefore
    /// earned the durable "walk completed" marker.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.skipped == 0 && self.not_own == 0
    }
}

/// What the backfill walk's caller found at a part's path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// A recording of this device's: it's uploaded.
    Own,
    /// Nothing, as for a recording made on another device.
    Missing,
    /// A file, but not in a folder this device records into.
    NotOwn,
}

impl From<bool> for Found {
    fn from(own: bool) -> Self {
        if own {
            Found::Own
        } else {
            Found::Missing
        }
    }
}

/// Re-runnable idempotent backfill walk (D9). Reads `session_audio_parts` and, for each row
/// whose file is a recording of THIS device (per `is_own`), enqueues it at LOW priority
/// (INSERT-OR-IGNORE by `part_id`). Records walk completion. Safe to re-run: a restart
/// mid-walk simply re-examines rows and skips already-queued ones. The completeness
/// invariant means this runs on EVERY device, not just the historical back-catalog device.
///
/// `is_own(path, owner_id)` is the caller's, because only it knows the folders this device
/// records into: it uploads only recordings there. `owner_id` is the part's session, or the
/// dictation itself.
///
/// ## Per-part fault tolerance (lock-contention fix)
/// The walk runs at boot, alongside the changeset drain's merges and the app's own writes.
/// Every per-part enqueue is retried through [`with_busy_retry`], and a part that STILL
/// fails is STEPPED OVER — counted in [`BackfillReport::skipped`], logged at debug — instead
/// of aborting the pass. Before this, one `?` on a locked DB abandoned the whole walk for
/// the session (it could only re-run on the next app start), which is how a transient lock
/// turned into "this device's library never finished backing up until you restart".
///
/// The durable completion marker is written ONLY when nothing was skipped, so a pass that
/// stepped over stragglers is honestly still incomplete and the next start retries them.
///
/// # Errors
/// Propagates a sqlite error from the walk's SETUP (queue table, reading the part lists).
/// Per-part failures are never fatal — they surface as `skipped`.
pub fn backfill_walk<F, R>(conn: &Connection, mut is_own: F) -> Result<BackfillReport, SyncError>
where
    F: FnMut(&str, &str) -> R,
    R: Into<Found>,
{
    // Hoisted out of the per-row path: one `CREATE TABLE IF NOT EXISTS` write per pass, not
    // one per part.
    with_busy_retry("ensure_queue_table", || ensure_queue_table(conn))?;

    let mut report = BackfillReport::default();
    walk_source(
        conn,
        "SELECT id, session_id, file_path FROM session_audio_parts \
         WHERE file_path IS NOT NULL AND file_path <> ''",
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        &mut is_own,
        &mut report,
    )?;

    // S3 dictation fold-in: dictation audio has NO session_audio_parts row (the synthetic
    // dictation session_id has no `sessions` row, so the finalize path skips part
    // persistence). Its part identity is the dictation_history row's own UUID, with the AAD
    // `session_id` self-referential (the same value used at enqueue-on-save). Walk those rows
    // too so every dictation WAV that exists on THIS device becomes upload debt — the
    // server-completeness invariant covers dictation, not only session recordings.
    //
    // Tolerant of older schemas / engine test DBs that predate `dictation_history`.
    if crate::schema::table_exists(conn, "dictation_history").unwrap_or(false) {
        walk_source(
            conn,
            "SELECT id, wav_file_path FROM dictation_history \
             WHERE wav_file_path IS NOT NULL AND wav_file_path <> ''",
            |r| {
                // session_id == part_id (self): dictation has no owning session; the identity
                // is immutable so upload and fetch derive the SAME AAD regardless of later
                // linking.
                let dict_id: String = r.get(0)?;
                Ok((dict_id.clone(), dict_id, r.get(1)?))
            },
            &mut is_own,
            &mut report,
        )?;
    }

    // Record completion (a timestamp; presence is the "walk ran" signal — re-runnable) ONLY
    // when the pass covered everything. A pass that stepped over a locked part stays
    // unmarked so the next start walks again and picks the straggler up.
    if report.is_complete() {
        if let Err(e) = with_busy_retry("mark_walk_complete", || {
            crate::state::set_meta(conn, WALK_DONE_KEY, &chrono_now())
        }) {
            // The parts ARE queued; only the marker is missing. Leaving it unset just means
            // one more (idempotent) walk next start — never a user-visible failure.
            tracing::debug!(
                target: "yapstack::sync",
                lane = "audio",
                "backfill walk completed but its marker could not be written ({e}); will re-walk"
            );
        }
    }
    Ok(report)
}

/// Walk one audio source table, enqueueing every recording THIS device has at
/// [`PRIORITY_BACKFILL`]. `row` maps a source row to `(part_id, session_id, file_path)` — the
/// AAD identity binding stays in Rust at the call site, never folded into the SQL projection.
///
/// # Errors
/// Propagates a sqlite error from preparing/reading the source list. Per-part enqueue
/// failures are never fatal — they surface as [`BackfillReport::skipped`].
fn walk_source<F, R, M>(
    conn: &Connection,
    sql: &str,
    row: M,
    is_own: &mut F,
    report: &mut BackfillReport,
) -> Result<(), SyncError>
where
    F: FnMut(&str, &str) -> R,
    R: Into<Found>,
    M: Fn(&rusqlite::Row<'_>) -> rusqlite::Result<(String, String, String)>,
{
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], row)?;
    // Collect first so the SELECT cursor is closed before we enqueue (INSERTs into a
    // different table, but collecting keeps the borrow window tight and obvious).
    let mut parts: Vec<(String, String, String)> = Vec::new();
    for r in rows {
        parts.push(r?);
    }
    drop(stmt);
    for (part_id, session_id, file_path) in parts {
        report.examined += 1;
        match is_own(&file_path, &session_id).into() {
            Found::Own => {}
            Found::Missing => {
                report.missing_file += 1;
                continue;
            }
            Found::NotOwn => {
                report.not_own += 1;
                continue;
            }
        }
        enqueue_or_skip(
            conn,
            &part_id,
            &file_path,
            &session_id,
            PRIORITY_BACKFILL,
            report,
        );
    }
    Ok(())
}

/// Enqueue one walked part, counting the outcome. A failure is STEPPED OVER (counted in
/// [`BackfillReport::skipped`]) rather than aborting the walk: the queue is idempotent, the
/// pass stays unmarked, and the next start retries exactly the stragglers.
fn enqueue_or_skip(
    conn: &Connection,
    part_id: &str,
    file_path: &str,
    session_id: &str,
    priority: i64,
    report: &mut BackfillReport,
) {
    match enqueue(conn, part_id, file_path, session_id, priority) {
        Ok(true) => report.enqueued += 1,
        Ok(false) => {}
        Err(e) => {
            report.skipped += 1;
            // A still-locked DB is the EXPECTED boot-time case and must stay quiet (debug);
            // anything else is unexpected and worth a warn — neither aborts the walk.
            if is_busy_error(&e) {
                tracing::debug!(
                    target: "yapstack::sync",
                    lane = "audio",
                    part_id,
                    "backfill enqueue skipped — database still busy after retries; will retry next start"
                );
            } else {
                tracing::warn!(
                    target: "yapstack::sync",
                    lane = "audio",
                    part_id,
                    "backfill enqueue failed ({e}); skipped, will retry next start"
                );
            }
        }
    }
}

/// Whether a backfill walk has ever completed on this device.
///
/// # Errors
/// Propagates any sqlite error.
pub fn backfill_walk_completed(conn: &Connection) -> Result<bool, SyncError> {
    Ok(crate::state::get_meta(conn, WALK_DONE_KEY)?.is_some())
}

/// Lane counts for the status surface.
///
/// # Errors
/// Propagates any sqlite error.
pub fn lane_status(conn: &Connection) -> Result<AudioLaneStatus, SyncError> {
    ensure_queue_table(conn)?;
    let mut s = AudioLaneStatus::default();
    let mut stmt =
        conn.prepare("SELECT state, count(*) FROM _yapstack_audio_upload_queue GROUP BY state")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    for row in rows {
        let (state, n) = row?;
        let n = n.max(0) as u64;
        match state.as_str() {
            "pending" | "recheck" => s.pending += n,
            "sealing" => s.sealing = n,
            "uploading" => s.uploading = n,
            "done" => s.done = n,
            "failed" => s.failed = n,
            "missing" => s.missing = n,
            _ => {}
        }
    }
    Ok(s)
}

/// On app start, any entry left `sealing`/`uploading` by a crash is reset to `pending` so a
/// re-run resumes it (uploads are idempotent via dedup + D8). Runs at the most contended
/// moment there is (boot), so both statements go through [`with_busy_retry`].
///
/// # Errors
/// Propagates any sqlite error (BUSY only after the retry budget is spent).
pub fn reset_in_flight(conn: &Connection) -> Result<usize, SyncError> {
    with_busy_retry("ensure_queue_table", || ensure_queue_table(conn))?;
    with_busy_retry("reset_in_flight", || {
        Ok(conn.execute(
            "UPDATE _yapstack_audio_upload_queue SET state='pending', updated_at=datetime('now') \
             WHERE state IN ('sealing','uploading')",
            [],
        )?)
    })
}

/// Check every uploaded blob with the relay again, after it was restored from a backup.
///
/// # Errors
/// Propagates any sqlite error.
pub fn recheck_uploaded(conn: &Connection) -> Result<(), SyncError> {
    ensure_queue_table(conn)?;
    conn.execute(
        "UPDATE _yapstack_audio_upload_queue \
         SET state = CASE WHEN sha256 IS NULL THEN 'pending' ELSE 'recheck' END \
         WHERE state IN ('done','missing')",
        [],
    )?;
    Ok(())
}

/// Whether this part's audio is known to be on neither this device nor the relay.
///
/// # Errors
/// Propagates any sqlite error.
pub fn is_missing(conn: &Connection, part_id: &str) -> Result<bool, SyncError> {
    if !crate::schema::table_exists(conn, "_yapstack_audio_upload_queue")? {
        return Ok(false);
    }
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM _yapstack_audio_upload_queue \
         WHERE part_id = ?1 AND state = 'missing')",
        [part_id],
        |r| r.get(0),
    )?)
}

/// Queue the missing recordings that `is_here` finds on this device again.
///
/// # Errors
/// Propagates any sqlite error.
pub fn queue_returned(
    conn: &Connection,
    is_here: impl Fn(&QueueEntry) -> bool,
) -> Result<usize, SyncError> {
    ensure_queue_table(conn)?;
    let missing: Vec<QueueEntry> = conn
        .prepare(
            "SELECT part_id, source_path, session_id, priority, attempts \
             FROM _yapstack_audio_upload_queue WHERE state='missing'",
        )?
        .query_map([], queue_entry)?
        .collect::<Result<_, _>>()?;
    let returned: Vec<QueueEntry> = missing.into_iter().filter(is_here).collect();
    for entry in &returned {
        with_busy_retry("queue_returned", || {
            set_state(conn, &entry.part_id, UploadState::Pending)
        })?;
    }
    Ok(returned.len())
}

fn queue_entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<QueueEntry> {
    Ok(QueueEntry {
        part_id: r.get(0)?,
        source_path: r.get(1)?,
        session_id: r.get(2)?,
        priority: r.get(3)?,
        attempts: r.get(4)?,
    })
}

/// Forget every upload, for a library that starts over with another relay account. The
/// backfill walk then queues each recording on this device again; `downloaded` names the local
/// copy of one that was recorded elsewhere, which only this call queues.
///
/// # Errors
/// Propagates any sqlite error.
pub fn upload_everything_again(
    conn: &Connection,
    downloaded: &[(String, PathBuf)],
) -> Result<(), SyncError> {
    ensure_queue_table(conn)?;
    conn.execute("DELETE FROM _yapstack_audio_upload_queue", [])?;
    crate::state::delete_meta(conn, WALK_DONE_KEY)?;
    let mut parts = conn.prepare(
        "SELECT session_id, file_path FROM session_audio_parts WHERE id=?1 \
         UNION ALL SELECT id, coalesce(wav_file_path, '') FROM dictation_history WHERE id=?1",
    )?;
    for (part_id, path) in downloaded {
        let part: Option<(String, String)> = parts
            .query_row([part_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if let Some((session_id, own_path)) = part {
            if !Path::new(&own_path).exists() {
                let path = path.to_string_lossy();
                enqueue(conn, part_id, &path, &session_id, PRIORITY_BACKFILL)?;
            }
        }
    }
    Ok(())
}

/// How many recordings in this library have audio that isn't on this device, neither recorded
/// here nor `downloaded`, so [`upload_everything_again`] can't send them. A session counts once
/// however many parts it has.
///
/// # Errors
/// Propagates any sqlite error, and a file that can't be looked up.
pub fn recordings_not_here(
    conn: &Connection,
    downloaded: &[(String, PathBuf)],
) -> Result<u64, SyncError> {
    let downloaded: HashSet<&str> = downloaded.iter().map(|(id, _)| id.as_str()).collect();
    let mut parts = conn.prepare(
        "SELECT id, session_id, file_path FROM session_audio_parts WHERE file_path <> '' \
         UNION ALL SELECT id, id, wav_file_path FROM dictation_history WHERE wav_file_path <> ''",
    )?;
    let mut rows = parts.query([])?;
    let mut missing = HashSet::new();
    while let Some(r) = rows.next()? {
        let (part_id, recording, path): (String, String, String) =
            (r.get(0)?, r.get(1)?, r.get(2)?);
        if downloaded.contains(part_id.as_str()) {
            continue;
        }
        let here = Path::new(&path)
            .try_exists()
            .map_err(|e| SyncError::Transport(format!("look up audio file: {e}")))?;
        if !here {
            missing.insert(recording);
        }
    }
    Ok(missing.len() as u64)
}

/// Parts still to upload, so their files must stay.
///
/// # Errors
/// Propagates any sqlite error.
pub fn parts_to_upload(conn: &Connection) -> Result<HashSet<String>, SyncError> {
    ensure_queue_table(conn)?;
    Ok(conn
        .prepare("SELECT part_id FROM _yapstack_audio_upload_queue WHERE state <> 'done'")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}

/// The downloaded parts in `cache_dir`, as `(part_id, path)`.
#[must_use]
pub fn downloaded_parts(cache_dir: &Path) -> Vec<(String, PathBuf)> {
    settled_cache_files(cache_dir)
        .filter_map(|(entry, name, _)| {
            let part_id = Path::new(&name).file_stem()?.to_str()?.to_owned();
            Some((part_id, entry.path()))
        })
        .collect()
}

/// Reset `failed` entries to `pending` (app-start retry + the manual-retry seam).
///
/// # Errors
/// Propagates any sqlite error (BUSY only after the retry budget is spent).
pub fn retry_failed(conn: &Connection) -> Result<usize, SyncError> {
    with_busy_retry("ensure_queue_table", || ensure_queue_table(conn))?;
    with_busy_retry("retry_failed", || {
        Ok(conn.execute(
            "UPDATE _yapstack_audio_upload_queue SET state='pending', last_error=NULL, \
             updated_at=datetime('now') WHERE state='failed'",
            [],
        )?)
    })
}

/// Bounded startup sweep for orphaned seal temp files (advisory A3). A crash between
/// creating the encrypted temp and finishing the upload can leave a
/// [`SEAL_TEMP_PREFIX`]-named file in `temp_dir`; the drain is idempotent (it re-seals on
/// retry) so those temps are pure garbage. Removes ONLY files whose name starts with
/// [`SEAL_TEMP_PREFIX`] — every non-matching entry (and any directory) is left untouched —
/// and returns the count reclaimed. A missing `temp_dir` is not an error (nothing to
/// sweep). Best-effort per file: an individual unlink error is logged by the caller via the
/// returned error only if it is the sweep-opening `read_dir` that fails; per-file failures
/// are skipped so one stuck file never blocks uploader start.
///
/// # Errors
/// Propagates only a failure to OPEN `temp_dir` for reading (other than not-found).
pub fn sweep_orphan_temps(temp_dir: &Path) -> Result<u64, SyncError> {
    let entries = match std::fs::read_dir(temp_dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(SyncError::Transport(format!("audio temp sweep: {e}"))),
    };
    let mut removed = 0u64;
    for entry in entries.flatten() {
        // Only ever touch a regular file whose name carries OUR prefix.
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(SEAL_TEMP_PREFIX) {
            continue;
        }
        match entry.file_type() {
            Ok(ft) if ft.is_file() => {}
            _ => continue, // never recurse into / remove a directory
        }
        if std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// The first entry in `state` that `wanted` accepts: NORMAL before LOW, oldest first.
fn first_in(
    conn: &Connection,
    state: UploadState,
    wanted: impl Fn(&str) -> bool,
) -> Result<Option<QueueEntry>, SyncError> {
    ensure_queue_table(conn)?;
    let mut stmt = conn.prepare(
        "SELECT part_id, source_path, session_id, priority, attempts \
         FROM _yapstack_audio_upload_queue WHERE state=?1 \
         ORDER BY priority ASC, created_at ASC, part_id ASC",
    )?;
    let mut rows = stmt.query([state.as_str()])?;
    while let Some(r) = rows.next()? {
        let part_id: String = r.get(0)?;
        if wanted(&part_id) {
            return Ok(Some(queue_entry(r)?));
        }
    }
    Ok(None)
}

fn set_state(conn: &Connection, part_id: &str, state: UploadState) -> Result<(), SyncError> {
    conn.execute(
        "UPDATE _yapstack_audio_upload_queue SET state=?2, updated_at=datetime('now') \
         WHERE part_id=?1",
        rusqlite::params![part_id, state.as_str()],
    )?;
    Ok(())
}

fn set_sealed(conn: &Connection, part_id: &str, sha256: &str, size: u64) -> Result<(), SyncError> {
    conn.execute(
        "UPDATE _yapstack_audio_upload_queue \
         SET state='uploading', sha256=?2, size_bytes=?3, updated_at=datetime('now') \
         WHERE part_id=?1",
        rusqlite::params![part_id, sha256, size as i64],
    )?;
    Ok(())
}

fn mark_failed(conn: &Connection, part_id: &str, err: &str) -> Result<(), SyncError> {
    conn.execute(
        "UPDATE _yapstack_audio_upload_queue \
         SET state='failed', attempts=attempts+1, last_error=?2, updated_at=datetime('now') \
         WHERE part_id=?1",
        rusqlite::params![part_id, err],
    )?;
    Ok(())
}

fn delete_entry(conn: &Connection, part_id: &str) -> Result<(), SyncError> {
    conn.execute(
        "DELETE FROM _yapstack_audio_upload_queue WHERE part_id=?1",
        [part_id],
    )?;
    Ok(())
}

/// Whether the audio part's SOURCE row still exists (a deleted source → drop the queue entry
/// silently, D9). An audio part is identified by its own UUID, which is EITHER a
/// `session_audio_parts.id` (session recordings) OR a `dictation_history.id` (dictation
/// audio — S3 dictation data-model fold-in: dictation WAVs have no `session_audio_parts`
/// row, so their `dictation_history.id` IS the part identity, self-referential as the AAD
/// `session_id`). Checking both tables keeps the drain, the fetch path, and the deleted-part
/// drop consistent across the two audio sources.
fn part_source_exists(conn: &Connection, part_id: &str) -> Result<bool, SyncError> {
    let n: i64 = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_audio_parts WHERE id=?1)",
        [part_id],
        |r| r.get(0),
    )?;
    if n > 0 {
        return Ok(true);
    }
    // Tolerant of older schemas / engine test DBs that predate `dictation_history`.
    if crate::schema::table_exists(conn, "dictation_history").unwrap_or(false) {
        let n: i64 = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM dictation_history WHERE id=?1)",
            [part_id],
            |r| r.get(0),
        )?;
        return Ok(n > 0);
    }
    Ok(false)
}

/// Opens a queued recording; see [`Uploader::drain_one`].
pub type OpenRecording<'a> = dyn Fn(&QueueEntry) -> std::io::Result<std::fs::File> + 'a;

/// Failures in a row after which the lane shows as failed, and after which one recording lets
/// the others go first.
const TRIES: u32 = 5;
const FIRST_PAUSE: Duration = Duration::from_secs(8);
const LONGEST_PAUSE: Duration = Duration::from_secs(5 * 60);
/// The most a server can make the lane wait with `Retry-After`.
const LONGEST_RETRY_AFTER: Duration = Duration::from_secs(60 * 60);
/// A recording that failed [`TRIES`] times isn't sent again by itself once this much was sent
/// for it. Enough for a short recording to get through a long outage, and little on a metered
/// connection.
const DATA_FOR_FAILURES: u64 = 64 * 1024 * 1024;
/// How long [`TRIES`] failures take with the usual pauses. A longer pause that the server asked
/// for doesn't hide the trouble for longer than that.
const HIDDEN_FOR: Duration = Duration::from_secs(8 + 16 + 32 + 64);

/// Whether trying again later can help, with nothing changed on this device.
fn is_passing(e: &SyncError) -> bool {
    match e {
        SyncError::Network(_)
        | SyncError::Unauthorized
        | SyncError::RateLimited { .. }
        | SyncError::NotStored
        | SyncError::NotConfirmed => true,
        SyncError::UploadCut { error, .. } => is_passing(error),
        SyncError::Http(e) => match e.status().map(|s| s.as_u16()) {
            Some(status) => status == 408 || (status >= 500 && status != 507),
            // The connection broke, or something else answered, like a hotel's sign-in page.
            None => !e.is_builder(),
        },
        e => is_busy_error(e),
    }
}

/// What the lane shows as failed although its entries still wait.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum StuckUploads {
    #[default]
    None,
    /// The relay refused a recheck, so none is asked about until the next start or a retry.
    Rechecks,
    /// The last [`TRIES`] tries failed, or that time has passed. The lane keeps trying.
    All,
}

/// An encrypted recording kept between tries. Sealing again would give it a new hash, which the
/// relay counts against the account's quotas as another upload.
struct Sealed {
    entry: QueueEntry,
    /// Length and modification time of the recording it was made from.
    source: (u64, Option<SystemTime>),
    ctx: AudioSealContext,
    file: tempfile::NamedTempFile,
    sha256: String,
    size: u64,
}

/// The upload lane's memory between steps. A new one, at each start of the lane, tries
/// everything again.
#[derive(Default)]
pub struct Uploader {
    free_space: Option<Box<FreeSpaceFn>>,
    /// The latest first. A second one is of another recording, set aside while that one waits
    /// behind the others. They are deleted with this.
    sealed: Vec<Sealed>,
    /// Failures in a row that waiting can clear, whichever recording had them.
    failures: u32,
    /// The time spent waiting since the first of `failures`.
    waited: Duration,
    /// The recording that failed last while the relay and its storage could be reached, and how
    /// often in a row.
    failing: Option<(String, u32)>,
    /// For each recording that failed, since it was first tried or the user asked to try again.
    spent: HashMap<String, Spent>,
    /// Recordings that failed [`TRIES`] times. They go after all others, and take turns.
    behind: VecDeque<String>,
    recheck_refused: bool,
    /// [`Uploader::check_one`] has nothing to do until the next confirmed upload.
    check_rests: bool,
}

#[derive(Default)]
struct Spent {
    tries: u32,
    /// How many of the last ones in a row the storage took without having the file.
    not_stored: u32,
    bytes: u64,
    /// The storage took the file, and nobody could tell yet whether it has it. Until then it
    /// isn't sent again, and nothing counts as a try.
    unconfirmed: bool,
    /// The user asked to try again: an unconfirmed file is sent once more if it isn't found.
    send_again: bool,
}

impl Uploader {
    #[must_use]
    pub fn new(free_space: Box<FreeSpaceFn>) -> Self {
        Self {
            free_space: Some(free_space),
            ..Self::default()
        }
    }

    /// The relay can be reached again, so the pauses start over.
    pub fn relay_is_back(&mut self) {
        self.failures = 0;
        self.waited = Duration::ZERO;
    }

    /// The lane has done nothing for `time`.
    pub fn waited(&mut self, time: Duration) {
        if self.failures > 0 {
            self.waited += time;
        }
    }

    /// The user asked to try again.
    pub fn retry(&mut self) {
        self.relay_is_back();
        self.failing = None;
        self.spent.retain(|_, spent| {
            *spent = Spent {
                unconfirmed: spent.unconfirmed,
                send_again: true,
                ..Spent::default()
            };
            spent.unconfirmed
        });
        self.behind.clear();
        self.recheck_refused = false;
    }

    #[must_use]
    pub fn stuck(&self) -> StuckUploads {
        if self.failures >= TRIES || self.waited >= HIDDEN_FOR {
            StuckUploads::All
        } else if self.recheck_refused {
            StuckUploads::Rechecks
        } else {
            StuckUploads::None
        }
    }

    /// Forget entries whose recording was deleted, so that none is counted until its turn comes.
    ///
    /// # Errors
    /// Propagates any sqlite error.
    pub fn drop_deleted(&mut self, conn: &Connection) -> Result<(), SyncError> {
        ensure_queue_table(conn)?;
        let mut gone = String::from(
            "SELECT part_id FROM _yapstack_audio_upload_queue AS q \
             WHERE state IN ('pending','recheck','failed','missing') \
             AND NOT EXISTS (SELECT 1 FROM session_audio_parts WHERE id = q.part_id)",
        );
        if crate::schema::table_exists(conn, "dictation_history")? {
            gone += " AND NOT EXISTS (SELECT 1 FROM dictation_history WHERE id = q.part_id)";
        }
        let gone: Vec<String> = conn
            .prepare(&gone)?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for part_id in gone {
            self.drop_entry(conn, &part_id)?;
        }
        Ok(())
    }

    fn drop_entry(&mut self, conn: &Connection, part_id: &str) -> Result<(), SyncError> {
        delete_entry(conn, part_id)?;
        self.forget(part_id);
        // What failed is gone, so the next recording starts afresh.
        let waiting: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM _yapstack_audio_upload_queue \
             WHERE state NOT IN ('done','failed','missing'))",
            [],
            |r| r.get(0),
        )?;
        if !waiting {
            self.relay_is_back();
        }
        Ok(())
    }

    /// Process ONE queued blob (the one-in-flight throttle): pick the next entry, seal its
    /// source to an encrypted temp file (content-addressed in the same pass), presign
    /// (existence-checked, D8), and stream-upload it if the relay doesn't already have it. With
    /// nothing to upload, ask the relay about one `recheck` entry. A deleted part is dropped
    /// silently. A failure never propagates: it either pauses the lane ([`DrainStep::Waiting`])
    /// or marks the entry `failed` ([`DrainStep::Failed`]), so no recording holds up the rest.
    ///
    /// `open_recording` opens the source if it's a recording this device uploads (see
    /// [`backfill_walk`]), and otherwise refuses; the entry is then marked failed. It answers
    /// `NotFound` only if this device surely has no copy: then the entry is `missing` if the
    /// relay has none either.
    ///
    /// The caller loops until [`DrainStep::Idle`] or [`DrainStep::Waiting`], one blob at a time.
    /// Runs on a current-thread runtime (the `&Connection` is held across `.await`, same pattern
    /// as the changeset outbox drain).
    ///
    /// # Errors
    /// Only sqlite/queue-bookkeeping errors propagate.
    pub async fn drain_one<T: SyncTransport + ?Sized>(
        &mut self,
        conn: &Connection,
        transport: &T,
        ctx: &AudioSealContext,
        temp_dir: &Path,
        open_recording: &OpenRecording<'_>,
    ) -> Result<DrainStep, SyncError> {
        // True of every file sent below: one kept from an earlier try is used only under the same
        // key, and is otherwise encrypted again.
        transport.set_key_epoch(ctx.epoch);
        let Some((entry, recheck)) = self.next(conn)? else {
            return Ok(DrainStep::Idle);
        };
        let part_id = entry.part_id.clone();

        // Deleted-part entries are dropped SILENTLY (D9). "Part row" here is the source row in
        // EITHER session_audio_parts or dictation_history (S3 dictation fold-in).
        if !part_source_exists(conn, &part_id)? {
            self.drop_entry(conn, &part_id)?;
            return Ok(DrainStep::DroppedDeleted { part_id });
        }

        let result = if recheck {
            recheck_part(conn, transport, &entry).await
        } else {
            self.upload(conn, transport, ctx, temp_dir, open_recording, &entry)
                .await
        };
        match result {
            Ok(step) => {
                self.forget(&part_id);
                self.relay_is_back();
                self.failing = None;
                self.check_rests &= recheck;
                Ok(step)
            }
            Err(e @ SyncError::Sqlite(_)) if recheck => Err(e),
            Err(SyncError::OtherKey { .. }) => {
                if !recheck {
                    with_busy_retry("wait_for_key", || {
                        set_state(conn, &part_id, UploadState::Pending)
                    })?;
                }
                Ok(DrainStep::OtherKey { part_id })
            }
            Err(e) if is_passing(&e) => self.try_later(conn, part_id, recheck, temp_dir, &e),
            Err(e) => {
                if matches!(e, SyncError::Http(_) | SyncError::UploadCut { .. }) {
                    // An answer, so the relay and its storage are there.
                    self.relay_is_back();
                }
                if recheck {
                    self.recheck_refused = true;
                    Ok(DrainStep::Failed {
                        part_id,
                        error: e.to_string(),
                    })
                } else {
                    self.give_up(conn, part_id, &e)
                }
            }
        }
    }

    /// Ask the relay about one recording that is marked uploaded, each once per device: until
    /// uploads were confirmed, one could be marked although the storage doesn't have it. One that
    /// is missing is queued again. The place reached is saved, so a restart goes on from there.
    /// `None` when there is nothing to ask for now.
    ///
    /// # Errors
    /// Only sqlite/queue-bookkeeping errors propagate.
    pub async fn check_one<T: SyncTransport + ?Sized>(
        &mut self,
        conn: &Connection,
        transport: &T,
    ) -> Result<Option<DrainStep>, SyncError> {
        if self.check_rests {
            return Ok(None);
        }
        let through = crate::state::get_meta(conn, CHECKED_KEY)?.unwrap_or_default();
        let next: Option<String> = if through == ALL_CHECKED {
            None
        } else {
            conn.query_row(
                "SELECT part_id FROM _yapstack_audio_upload_queue \
                 WHERE state='done' AND sha256 IS NOT NULL AND part_id > ?1 ORDER BY part_id LIMIT 1",
                [&through],
                |r| r.get(0),
            )
            .optional()?
        };
        let checked = |through: &str| {
            with_busy_retry("mark_upload_checked", || {
                crate::state::set_meta(conn, CHECKED_KEY, through)
            })
        };
        let Some(part_id) = next else {
            self.check_rests = true;
            if through != ALL_CHECKED {
                checked(ALL_CHECKED)?;
            }
            return Ok(None);
        };
        if !part_source_exists(conn, &part_id)? {
            delete_entry(conn, &part_id)?;
            return Ok(Some(DrainStep::DroppedDeleted { part_id }));
        }
        match is_stored(conn, transport, &part_id, Ask::Upload).await {
            Ok(Some(present)) => {
                self.forget(&part_id);
                self.relay_is_back();
                if !present {
                    with_busy_retry("queue_missing_upload", || {
                        set_state(conn, &part_id, UploadState::Pending)
                    })?;
                }
                checked(&part_id)?;
                Ok(Some(DrainStep::Checked { part_id, present }))
            }
            Ok(None) => {
                self.check_rests = true;
                tracing::warn!(
                    target: "yapstack::sync",
                    lane = "audio",
                    "can't tell whether the relay's storage has the earlier uploads; the check of \
                     them waits for the next upload"
                );
                Ok(None)
            }
            Err(e @ SyncError::Sqlite(_)) => Err(e),
            Err(SyncError::OtherKey { .. }) => Ok(Some(DrainStep::OtherKey { part_id })),
            Err(e) if is_passing(&e) => self
                .try_later(conn, part_id, true, Path::new(""), &e)
                .map(Some),
            Err(e) => {
                self.check_rests = true;
                tracing::warn!(
                    target: "yapstack::sync",
                    lane = "audio",
                    "the relay refused the check of earlier uploads: {e}"
                );
                Ok(None)
            }
        }
    }

    /// The entry to try next, and whether it is a recheck. A recording that is sealed goes
    /// before others that haven't failed too often, so that a try after an outage encrypts
    /// nothing before the relay answers.
    fn next(&mut self, conn: &Connection) -> Result<Option<(QueueEntry, bool)>, SyncError> {
        let kept: Vec<String> = self
            .sealed
            .iter()
            .map(|s| s.entry.part_id.clone())
            .collect();
        for part_id in kept {
            match first_in(conn, UploadState::Pending, |id| id == part_id)? {
                Some(entry) if !self.behind.contains(&part_id) => return Ok(Some((entry, false))),
                Some(_) => {}
                None => self.sealed.retain(|s| s.entry.part_id != part_id),
            }
        }
        let states = if self.recheck_refused {
            &[UploadState::Pending][..]
        } else {
            &[UploadState::Pending, UploadState::Recheck][..]
        };
        for &state in states {
            if let Some(entry) = first_in(conn, state, |id| !self.behind.iter().any(|b| b == id))? {
                return Ok(Some((entry, state == UploadState::Recheck)));
            }
        }
        while let Some(part_id) = self.behind.front() {
            for &state in states {
                if let Some(entry) = first_in(conn, state, |id| id == part_id)? {
                    return Ok(Some((entry, state == UploadState::Recheck)));
                }
            }
            self.behind.pop_front();
        }
        Ok(None)
    }

    fn forget(&mut self, part_id: &str) {
        self.sealed.retain(|s| s.entry.part_id != part_id);
        self.behind.retain(|id| id != part_id);
        self.spent.remove(part_id);
    }

    /// Without `needed` bytes to spare, no encrypted file is kept.
    fn make_room(&mut self, needed: u64, temp_dir: &Path) {
        let free = self.free_space.as_ref().and_then(|f| f(temp_dir));
        if free.is_some_and(|free| free < needed.saturating_add(NO_SPACE_HEADROOM_BYTES)) {
            self.sealed.clear();
        }
    }

    fn give_up(
        &mut self,
        conn: &Connection,
        part_id: String,
        e: &SyncError,
    ) -> Result<DrainStep, SyncError> {
        self.forget(&part_id);
        let error = e.to_string();
        mark_failed(conn, &part_id, &error)?;
        Ok(DrainStep::Failed { part_id, error })
    }

    fn try_later(
        &mut self,
        conn: &Connection,
        part_id: String,
        recheck: bool,
        temp_dir: &Path,
        e: &SyncError,
    ) -> Result<DrainStep, SyncError> {
        self.failures = self.failures.saturating_add(1);
        let (cause, sent) = match e {
            SyncError::UploadCut { sent, error } => (&**error, *sent),
            e => (e, 0),
        };
        let limited = matches!(cause, SyncError::RateLimited { .. });
        let answered =
            matches!(cause, SyncError::Http(_) | SyncError::NotConfirmed) || (sent > 0 && !limited);
        let unconfirmed = self.spent.get(&part_id).is_some_and(|s| s.unconfirmed);
        if (answered || sent > 0) && !unconfirmed {
            let spent = self.spent.entry(part_id.clone()).or_default();
            spent.tries += 1;
            spent.bytes += sent;
            spent.not_stored = match cause {
                SyncError::NotStored => spent.not_stored + 1,
                _ => 0,
            };
            if spent.not_stored >= TRIES {
                // The pauses stay long, as the next recording may go the same way.
                return self.give_up(conn, part_id, e);
            }
            if spent.tries >= TRIES && spent.bytes >= DATA_FOR_FAILURES {
                self.relay_is_back();
                return self.give_up(conn, part_id, e);
            }
        }
        // Not when nothing could be reached: another recording would fail the same way.
        if answered {
            let tries = match self.failing.take() {
                Some((id, tries)) if id == part_id => tries + 1,
                _ => 1,
            };
            if tries == TRIES {
                self.behind.retain(|id| *id != part_id);
                self.behind.push_back(part_id.clone());
            } else {
                self.failing = Some((part_id.clone(), tries));
            }
        }
        if !recheck {
            with_busy_retry("wait_for_relay", || {
                set_state(conn, &part_id, UploadState::Pending)
            })?;
        }
        self.make_room(0, temp_dir);
        let mut pause = FIRST_PAUSE
            .saturating_mul(1 << (self.failures - 1).min(6))
            .min(LONGEST_PAUSE);
        if let SyncError::RateLimited {
            retry_after: Some(asked),
        } = cause
        {
            pause = pause.max((*asked).min(LONGEST_RETRY_AFTER));
        }
        Ok(DrainStep::Waiting {
            part_id,
            error: e.to_string(),
            pause,
        })
    }

    /// The fallible core of a single upload.
    async fn upload<T: SyncTransport + ?Sized>(
        &mut self,
        conn: &Connection,
        transport: &T,
        ctx: &AudioSealContext,
        temp_dir: &Path,
        open_recording: &OpenRecording<'_>,
        entry: &QueueEntry,
    ) -> Result<DrainStep, SyncError> {
        let local = |what: &str, e: std::io::Error| SyncError::Transport(format!("{what}: {e}"));
        let src = match open_recording(entry) {
            Ok(src) => src,
            Err(e) => {
                let part_id = entry.part_id.clone();
                let stored = if e.kind() == std::io::ErrorKind::NotFound {
                    is_stored(conn, transport, &part_id, Ask::Part).await?
                } else {
                    None
                };
                return match stored {
                    Some(true) => {
                        set_state(conn, &part_id, UploadState::Done)?;
                        Ok(DrainStep::Uploaded {
                            part_id,
                            already_exists: true,
                        })
                    }
                    Some(false) => {
                        set_state(conn, &part_id, UploadState::Missing)?;
                        Ok(DrainStep::Missing { part_id })
                    }
                    None => Err(local("open audio source", e)),
                };
            }
        };
        let meta = src.metadata().map_err(|e| local("read audio source", e))?;
        let source = (meta.len(), meta.modified().ok());
        let kept = self
            .sealed
            .iter()
            .position(|s| s.entry.part_id == entry.part_id)
            .map(|at| self.sealed.remove(at))
            .filter(|s| {
                s.entry.session_id == entry.session_id
                    && s.source == source
                    && s.ctx == *ctx
                    && s.file.path().exists()
            });
        let is_kept = kept.is_some();
        self.sealed.splice(0..0, kept);
        if self
            .arrived_earlier(conn, transport, entry, meta.len(), is_kept)
            .await?
        {
            set_state(conn, &entry.part_id, UploadState::Done)?;
            return Ok(DrainStep::Uploaded {
                part_id: entry.part_id.clone(),
                already_exists: true,
            });
        }
        if !is_kept {
            self.sealed.truncate(1);
            self.make_room(meta.len(), temp_dir);
            set_state(conn, &entry.part_id, UploadState::Sealing)?;
            let (file, sha256, size) = seal(ctx, temp_dir, entry, src)?;
            self.sealed.insert(
                0,
                Sealed {
                    entry: entry.clone(),
                    source,
                    ctx: ctx.clone(),
                    file,
                    sha256,
                    size,
                },
            );
        }
        let sealed = &self.sealed[0];
        set_sealed(conn, &entry.part_id, &sealed.sha256, sealed.size)?;

        // Existence-checked presign (D8): `already_exists` → done, no bytes moved.
        let resp = transport
            .presign_audio(
                &sealed.sha256,
                sealed.size,
                &entry.part_id,
                &entry.session_id,
            )
            .await?;
        if !resp.already_exists {
            let url = resp.upload_url.ok_or_else(|| {
                SyncError::Transport("audio presign returned no upload_url".into())
            })?;
            transport
                .put_audio(&url, sealed.file.path(), sealed.size)
                .await?;
            // The storage's word isn't enough: the file has to be where others will get it.
            let spent = self.spent.entry(entry.part_id.clone()).or_default();
            spent.unconfirmed = true;
            match has_upload(conn, transport, &entry.part_id).await? {
                Some(true) => {}
                Some(false) => {
                    spent.unconfirmed = false;
                    return Err(not_stored(sealed.size));
                }
                None => return Err(SyncError::NotConfirmed),
            }
        }
        set_state(conn, &entry.part_id, UploadState::Done)?;
        Ok(DrainStep::Uploaded {
            part_id: entry.part_id.clone(),
            already_exists: resp.already_exists,
        })
    }

    /// Whether an earlier upload of the recording, now `len` bytes long, is in storage, so that
    /// it needs no other. A kept file is only asked about here if it was sent; otherwise the
    /// presign asks. After a restart no file is kept, and only the relay's address for the
    /// recording is looked at: a presign for a file that was never sent would reserve its size.
    async fn arrived_earlier<T: SyncTransport + ?Sized>(
        &mut self,
        conn: &Connection,
        transport: &T,
        entry: &QueueEntry,
        len: u64,
        is_kept: bool,
    ) -> Result<bool, SyncError> {
        let sealed: Option<(String, u64)> = conn
            .query_row(
                "SELECT sha256, size_bytes FROM _yapstack_audio_upload_queue \
                 WHERE part_id=?1 AND sha256 IS NOT NULL",
                [&entry.part_id],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)?.max(0) as u64)),
            )
            .optional()?;
        let Some((sha256, size)) = sealed.filter(|s| s.1 == sealed_len(len)) else {
            return Ok(false);
        };
        if let Some(spent) = self.spent.get_mut(&entry.part_id).filter(|s| s.unconfirmed) {
            return match has_upload(conn, transport, &entry.part_id).await? {
                Some(true) => Ok(true),
                _ if spent.send_again => {
                    *spent = Spent::default();
                    Ok(false)
                }
                Some(false) => {
                    spent.unconfirmed = false;
                    Err(not_stored(size))
                }
                None => Err(SyncError::NotConfirmed),
            };
        }
        if is_kept {
            return Ok(false);
        }
        let found = transport.stored_audio(&entry.part_id).await?;
        Ok(found.is_upload(&sha256, size) == Some(true))
    }
}

fn not_stored(sent: u64) -> SyncError {
    let error = Box::new(SyncError::NotStored);
    SyncError::UploadCut { sent, error }
}

/// Ask the relay for an uploaded recording under the hash it was uploaded with. If it says no, it
/// may not reach its own storage (alpha.14 as shipped never does), so the storage is asked too.
/// `None` if that doesn't tell either.
async fn has_upload<T: SyncTransport + ?Sized>(
    conn: &Connection,
    transport: &T,
    part_id: &str,
) -> Result<Option<bool>, SyncError> {
    let (sha256, size, session_id): (String, i64, String) = conn.query_row(
        "SELECT sha256, size_bytes, session_id FROM _yapstack_audio_upload_queue \
         WHERE part_id=?1",
        [part_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let size = size.max(0) as u64;
    let answer = transport.presign_audio(&sha256, size, part_id, &session_id);
    if answer.await?.already_exists {
        return Ok(Some(true));
    }
    let found = transport.stored_audio(part_id).await?;
    Ok(found.is_upload(&sha256, size))
}

/// How to ask whether a recording is stored.
#[derive(Clone, Copy)]
enum Ask {
    /// This device's upload of it.
    Upload,
    /// Whoever uploaded it, and whichever time. This reserves nothing on the relay.
    Part,
}

impl Ask {
    async fn about<T: SyncTransport + ?Sized>(
        self,
        conn: &Connection,
        transport: &T,
        part_id: &str,
    ) -> Result<Option<bool>, SyncError> {
        match self {
            Ask::Upload => has_upload(conn, transport, part_id).await,
            Ask::Part => Ok(match transport.stored_audio(part_id).await? {
                StoredAudio::Stored { .. } => Some(true),
                StoredAudio::Unlisted | StoredAudio::Absent { .. } => Some(false),
                StoredAudio::Unclear => None,
            }),
        }
    }
}

/// Whether the storage has a recording. A no would send it again or call it missing, so it only
/// counts if one of the latest other uploads is there: a storage that lost everything may be the
/// wrong one. `None` if that can't be told.
async fn is_stored<T: SyncTransport + ?Sized>(
    conn: &Connection,
    transport: &T,
    part_id: &str,
    ask: Ask,
) -> Result<Option<bool>, SyncError> {
    let there = ask.about(conn, transport, part_id).await?;
    if there != Some(false) {
        return Ok(there);
    }
    let others: Vec<String> = conn
        .prepare(
            "SELECT part_id FROM _yapstack_audio_upload_queue WHERE state='done' AND sha256 IS NOT NULL AND part_id<>?1 \
             ORDER BY updated_at DESC LIMIT 3",
        )?
        .query_map([part_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for other in others {
        if part_source_exists(conn, &other)?
            && ask.about(conn, transport, &other).await? == Some(true)
        {
            return ask.about(conn, transport, part_id).await;
        }
    }
    Ok(None)
}

/// Ask the relay about one `recheck` entry. A presign for the hash it was uploaded under also
/// restores the relay's record of the part, so a blob still in storage needs no upload. Such a
/// presign may answer no without looking in storage, which is what the second question is for.
async fn recheck_part<T: SyncTransport + ?Sized>(
    conn: &Connection,
    transport: &T,
    entry: &QueueEntry,
) -> Result<DrainStep, SyncError> {
    let mut present = false;
    for _ in 0..2 {
        present |= has_upload(conn, transport, &entry.part_id).await? == Some(true);
        if present {
            break;
        }
    }
    let state = if present {
        UploadState::Done
    } else {
        UploadState::Pending
    };
    set_state(conn, &entry.part_id, state)?;
    Ok(DrainStep::Rechecked {
        part_id: entry.part_id.clone(),
        present,
    })
}

/// Seal a recording to an encrypted temp file, computing sha256 + size in the SAME pass.
fn seal(
    ctx: &AudioSealContext,
    temp_dir: &Path,
    entry: &QueueEntry,
    src: std::fs::File,
) -> Result<(tempfile::NamedTempFile, String, u64), SyncError> {
    let part_bytes = uuid_bytes(&entry.part_id)
        .ok_or_else(|| SyncError::Codec(format!("part_id not a UUID: {}", entry.part_id)))?;
    let session_bytes = uuid_bytes(&entry.session_id)
        .ok_or_else(|| SyncError::Codec(format!("session_id not a UUID: {}", entry.session_id)))?;
    let id = AudioIdentity {
        tenant_id: ctx.tenant_id,
        session_id: session_bytes,
        part_id: part_bytes,
        epoch: ctx.epoch,
    };
    std::fs::create_dir_all(temp_dir)
        .map_err(|e| SyncError::Transport(format!("audio temp dir: {e}")))?;
    let temp = tempfile::Builder::new()
        .prefix(SEAL_TEMP_PREFIX)
        .tempfile_in(temp_dir)
        .map_err(|e| SyncError::Transport(format!("audio temp file: {e}")))?;
    let file = std::fs::File::create(temp.path())
        .map_err(|e| SyncError::Transport(format!("audio temp create: {e}")))?;
    let mut hw = HashingWriter::new(std::io::BufWriter::new(file));
    seal_blob(&ctx.vault_key, &id, src, &mut hw)?;
    let (sha256, size) = hw.finish()?;
    Ok((temp, sha256, size))
}

/// A `Write` that tees into an inner writer while streaming a SHA-256 and byte count, so a
/// blob is content-addressed in the same pass it is sealed (no second read).
struct HashingWriter<W: std::io::Write> {
    inner: W,
    hasher: sha2::Sha256,
    len: u64,
}

impl<W: std::io::Write> HashingWriter<W> {
    fn new(inner: W) -> Self {
        use sha2::Digest;
        Self {
            inner,
            hasher: sha2::Sha256::new(),
            len: 0,
        }
    }
    fn finish(mut self) -> Result<(String, u64), SyncError> {
        use sha2::Digest;
        self.inner
            .flush()
            .map_err(|e| SyncError::Transport(format!("audio seal flush: {e}")))?;
        Ok((hex::encode(self.hasher.finalize()), self.len))
    }
}

impl<W: std::io::Write> std::io::Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.len += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Parse a UUID string (hyphenated or simple 32-hex) into its 16 raw bytes for the crypto
/// identity AAD. Returns `None` if it is not 16 bytes of hex.
fn uuid_bytes(s: &str) -> Option<[u8; 16]> {
    let hex_only: String = s.chars().filter(|c| *c != '-').collect();
    if hex_only.len() != 32 {
        return None;
    }
    let raw = hex::decode(hex_only).ok()?;
    let mut out = [0u8; 16];
    out.copy_from_slice(&raw);
    Some(out)
}

fn chrono_now() -> String {
    // A stable timestamp string; the value is informational (presence = walk ran).
    // Avoids a chrono dep in this crate by using SystemTime.
    let now = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    now.to_string()
}

// ===================== Fetch-on-demand playback (S3, D2/D3) =====================
//
// When a synced session/dictation is opened on a peer, the audio bytes are not local
// (`file_path` is the SOURCE device's absolute path). The player resolves a part in D2
// order — (1) local fetch cache, (2) same-device legacy `file_path`, (3) fetch — and this
// module owns step 3: stream the encrypted blob down (O(frame) memory), streaming-decrypt it
// (`open_blob`, O(chunk) memory) into the keep-until-clear cache, and never hold the whole
// blob in memory. One in-flight fetch per part is enforced by [`FetchRegistry`] (single-flight
// coalescing); concurrent player views subscribe to the SAME [`FetchProgress`].

/// Live, pollable progress + cancel signal for a single in-flight fetch. Shared (behind an
/// `Arc` in the [`FetchRegistry`] slot) so every view watching the same part reads one set of
/// counters and a single cancel toggles the one download. All fields are lock-free atomics.
#[derive(Debug, Default)]
pub struct FetchProgress {
    /// Encrypted bytes downloaded so far.
    pub received: AtomicU64,
    /// Server-declared content-length (0 until known / unknown).
    pub total: AtomicU64,
    /// Cooperative cancel: the transport aborts the stream at the next frame boundary.
    pub cancel: AtomicBool,
}

impl FetchProgress {
    /// `(received, total)` for the "Fetching N%" bar; `total == 0` means not yet known.
    #[must_use]
    pub fn snapshot(&self) -> (u64, u64) {
        (
            self.received.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }
    /// Request cancellation of the in-flight download (idempotent).
    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    /// Whether a cancel has been requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// Terminal classification of a fetch attempt. Transport-unreachable and decrypt/verification
/// failures ride as [`SyncError`] (`is_network()` / `SyncError::Crypto`) so the desktop can map
/// them to distinct honest player states; the outcomes here are the non-error terminals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchResult {
    /// The decrypted audio is now in the cache (or already was) — playable.
    Fetched,
    /// The relay has no blob for this part yet (row converged before its audio uploaded, or
    /// the source device never uploaded it). Stays the honest "audio is on <device>" state.
    NotOnServer,
    /// The caller cancelled the download mid-flight; the partial file was discarded.
    Cancelled,
    /// The cache volume positively reported insufficient space for this blob (disk
    /// precheck). `needed` is the TOTAL the operation requires from a clean disk —
    /// `content_length * 2 + `[`NO_SPACE_HEADROOM_BYTES`] (encrypted temp + decrypted
    /// output + headroom) — so the player can render "Not enough disk space (need ~X)".
    /// An honest terminal, never fabricated: it fires only when the injected
    /// free-space probe RETURNS a number that is too small (probe `None` = fail-open).
    NoSpace { needed: u64 },
}

/// Headroom the disk precheck demands on top of the blob's own footprint, so a fetch never
/// fills the volume to the brim (256 MiB).
pub const NO_SPACE_HEADROOM_BYTES: u64 = 256 * 1024 * 1024;

/// Injected free-space probe: available bytes on the volume containing the given path, or
/// `None` when the platform can't say (the check FAILS OPEN — a fetch is never blocked on
/// an indeterminate probe). The desktop supplies the real `statvfs`/`GetDiskFreeSpaceExW`
/// implementation; the engine stays platform-free and unit-testable.
pub type FreeSpaceFn = dyn Fn(&Path) -> Option<u64> + Send + Sync;

/// Resolve a part in D2 order for the fetch layer: a present cache file is an immediate hit
/// (step 1) and short-circuits any network work. `cache_path` is this device's cache entry
/// for the part (keyed by the caller — see the desktop's cache-key choice). Pure filesystem
/// check so the resolution order is unit-testable.
#[must_use]
pub fn cache_hit(cache_path: &Path) -> bool {
    cache_path.is_file()
}

/// The disk-precheck core: probe the cache volume and compare against the blob budget.
/// `blob_len` is the (encrypted ≈ decrypted) blob size; `already_on_disk` is how much of
/// that budget is ALREADY consumed (the encrypted temp, when checking post-download).
/// Returns `Some(needed_total)` — the full clean-disk budget, for the "need ~X" copy —
/// only when the probe POSITIVELY reports insufficient space; `None` = enough space, no
/// probe supplied, or the probe couldn't determine (fail-open, never fabricate).
fn space_shortfall(
    free_space: Option<&FreeSpaceFn>,
    cache_dir: &Path,
    blob_len: u64,
    already_on_disk: u64,
) -> Option<u64> {
    let free = free_space?(cache_dir)?;
    let needed_total = blob_len
        .saturating_mul(2)
        .saturating_add(NO_SPACE_HEADROOM_BYTES);
    let still_needed = needed_total.saturating_sub(already_on_disk);
    (free < still_needed).then_some(needed_total)
}

/// Fetch one blob to the local cache (fetch-path step 3). Streams the encrypted blob to a
/// temp file (progress-reported, cancellable), then streaming-decrypts it (`open_blob`,
/// verifying the identity wrap AAD for THIS `part_id`/`session_id`/`epoch`) into a temp in the
/// cache dir, and atomically promotes it to `cache_path`. Never holds the whole blob in
/// memory. Idempotent under coalescing: a pre-existing cache file returns [`FetchResult::Fetched`]
/// without touching the network (D2 step 1).
///
/// ## Disk precheck (S4-pulled-forward)
/// When a `free_space` probe is supplied, the fetch checks the cache volume as soon as the
/// server-declared content-length is known (a lightweight watcher beside the streaming
/// download — the transport seam is untouched) and once more just before decrypt (the
/// backstop for unknown content-length or space that shrank mid-download). Budget:
/// `content_length * 2 + `[`NO_SPACE_HEADROOM_BYTES`] (encrypted temp + decrypted output +
/// headroom). A positively-insufficient volume aborts the download and returns the honest
/// [`FetchResult::NoSpace`] terminal; a probe that returns `None` fails OPEN (the fetch
/// proceeds — never fabricate a NoSpace).
///
/// # Errors
/// - [`SyncError::Network`] — relay unreachable (desktop → "can't reach sync server").
/// - [`SyncError::Crypto`] — decrypt/verification failure, see [`open_to_cache`].
/// - other [`SyncError`] — transport/IO faults, surfaced verbatim.
#[allow(clippy::too_many_arguments)] // the fetch context is irreducible: transport+key+identity+paths+progress+probe
pub async fn fetch_blob_to_cache<'a, T: SyncTransport + ?Sized>(
    transport: &T,
    keys: impl Into<AudioKeys<'a>>,
    id: &AudioIdentity,
    part_id: &str,
    temp_dir: &Path,
    cache_path: &Path,
    progress: &FetchProgress,
    free_space: Option<&FreeSpaceFn>,
) -> Result<FetchResult, SyncError> {
    match download_blob(
        transport, part_id, temp_dir, cache_path, progress, free_space,
    )
    .await?
    {
        Download::Ended(result) => Ok(result),
        Download::Blob(blob) => {
            open_to_cache(keys, id, blob.path(), cache_path)?;
            Ok(FetchResult::Fetched)
        }
    }
}

/// What came of [`download_blob`].
pub enum Download {
    /// The encrypted blob. Dropping it deletes the file.
    Blob(tempfile::NamedTempFile),
    /// There is nothing to open.
    Ended(FetchResult),
}

/// The first half of [`fetch_blob_to_cache`]: everything but the opening.
///
/// # Errors
/// [`SyncError::Network`], or another [`SyncError`] for a transport or IO fault.
pub async fn download_blob<T: SyncTransport + ?Sized>(
    transport: &T,
    part_id: &str,
    temp_dir: &Path,
    cache_path: &Path,
    progress: &FetchProgress,
    free_space: Option<&FreeSpaceFn>,
) -> Result<Download, SyncError> {
    // D2 step 1: a present cache file wins outright — no network, no re-decrypt.
    if cache_hit(cache_path) {
        return Ok(Download::Ended(FetchResult::Fetched));
    }
    if progress.is_cancelled() {
        return Ok(Download::Ended(FetchResult::Cancelled));
    }
    std::fs::create_dir_all(temp_dir)
        .map_err(|e| SyncError::Transport(format!("audio fetch temp dir: {e}")))?;
    let cache_dir = cache_path
        .parent()
        .ok_or_else(|| SyncError::Transport("audio cache path has no parent".into()))?;
    std::fs::create_dir_all(cache_dir)
        .map_err(|e| SyncError::Transport(format!("audio cache dir: {e}")))?;

    // 1. Stream the ENCRYPTED blob to a temp file (O(frame) memory, progress-reported).
    //    A lightweight watcher runs beside the download: the moment the transport declares
    //    the content-length (`progress.total`), the disk precheck runs ONCE; on a
    //    positively-insufficient volume it aborts the stream via the cooperative cancel
    //    (classified below as NoSpace, not a user cancel) instead of downloading hundreds
    //    of MB the disk can't hold. The temp dir and cache dir are siblings beside the DB,
    //    so one volume probe covers both.
    let enc_tmp = tempfile::Builder::new()
        .prefix(FETCH_TEMP_PREFIX)
        .tempfile_in(temp_dir)
        .map_err(|e| SyncError::Transport(format!("audio fetch temp file: {e}")))?;
    let mut no_space_needed: Option<u64> = None;
    let downloaded = {
        let download = transport.get_audio_streaming(part_id, enc_tmp.path(), progress);
        tokio::pin!(download);
        loop {
            if free_space.is_none() || no_space_needed.is_some() {
                break download.await;
            }
            tokio::select! {
                res = &mut download => break res,
                () = tokio::time::sleep(Duration::from_millis(100)) => {
                    let (_, total) = progress.snapshot();
                    if total > 0 {
                        if let Some(needed) = space_shortfall(free_space, cache_dir, total, 0) {
                            no_space_needed = Some(needed);
                            progress.request_cancel();
                        } else {
                            // Checked once with a known total and it fit — stop polling.
                            break download.await;
                        }
                    }
                }
            }
        }
    };
    let available = match downloaded {
        Ok(a) => a,
        Err(SyncError::Transport(m)) if m == crate::transport::FETCH_CANCELLED => {
            return Ok(Download::Ended(match no_space_needed {
                // The WATCHER aborted the stream: an honest NoSpace, not a user cancel.
                Some(needed) => FetchResult::NoSpace { needed },
                None => FetchResult::Cancelled,
            }));
        }
        Err(e) => return Err(e),
    };
    if !available {
        return Ok(Download::Ended(FetchResult::NotOnServer));
    }

    // Pre-decrypt backstop: the encrypted temp is on disk (its size = the true blob
    // length), so demand room for the decrypted output + headroom. Catches transports
    // that never declared a content-length and space that shrank during the download.
    let enc_len = std::fs::metadata(enc_tmp.path())
        .map(|m| m.len())
        .unwrap_or_else(|_| progress.snapshot().1);
    if let Some(needed) = space_shortfall(free_space, cache_dir, enc_len, enc_len) {
        return Ok(Download::Ended(FetchResult::NoSpace { needed }));
    }
    Ok(Download::Blob(enc_tmp))
}

/// The second half of [`fetch_blob_to_cache`]: streaming-decrypt `blob` (identity-verified) → a
/// temp in the cache dir → atomic rename. A decrypt/verification failure leaves NO cache file (the
/// temp is dropped), so a tamper never poisons the cache and a retry re-downloads cleanly.
///
/// # Errors
/// [`SyncError::Crypto`] with [`CryptoError::Commitment`] if the blob was sealed with none of
/// `keys`. That is also what damage in the commitment itself or its nonce looks like. With any
/// other [`CryptoError`] the blob is damaged or another recording's. Otherwise an IO fault.
pub fn open_to_cache<'a>(
    keys: impl Into<AudioKeys<'a>>,
    id: &AudioIdentity,
    blob: &Path,
    cache_path: &Path,
) -> Result<(), SyncError> {
    let cache_dir = cache_path
        .parent()
        .ok_or_else(|| SyncError::Transport("audio cache path has no parent".into()))?;
    let dec_tmp = tempfile::Builder::new()
        .prefix(FETCH_TEMP_PREFIX)
        .tempfile_in(cache_dir)
        .map_err(|e| SyncError::Transport(format!("audio cache temp: {e}")))?;
    {
        let src = std::fs::File::open(blob)
            .map_err(|e| SyncError::Transport(format!("open fetched blob: {e}")))?;
        let mut w = std::io::BufWriter::new(
            std::fs::File::create(dec_tmp.path())
                .map_err(|e| SyncError::Transport(format!("create cache temp: {e}")))?,
        );
        // CryptoError → SyncError::Crypto (verification/tamper); IO wrapped by open_blob.
        open_blob(keys, id, src, &mut w)?;
        use std::io::Write;
        w.flush()
            .map_err(|e| SyncError::Transport(format!("flush cache temp: {e}")))?;
    }
    dec_tmp
        .persist(cache_path)
        .map_err(|e| SyncError::Transport(format!("promote cache file: {e}")))?;
    Ok(())
}

/// A single-flight fetch slot: the shared [`FetchProgress`] every subscriber polls, plus the
/// terminal outcome once the one download finishes. `Ok(FetchResult)` on a clean terminal;
/// `Err(code)` for the error terminals, where `code` is a stable classifier
/// (`"unreachable"` / `"verification"` / `"key_missing"` / `"error:<detail>"`) the desktop maps to a player
/// state — kept a `String` so this engine type needs no desktop-specific error enum.
#[derive(Debug, Default)]
pub struct FetchSlot {
    pub progress: FetchProgress,
    outcome: Mutex<Option<Result<FetchResult, String>>>,
    /// True while the part sits in the registry's FIFO admission queue (cap reached) —
    /// the observable "waiting" state the player renders as Queued.
    queued: AtomicBool,
}

impl FetchSlot {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    /// Record the terminal outcome (called once by the fetch worker).
    pub fn finish(&self, outcome: Result<FetchResult, String>) {
        *self.outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(outcome);
    }
    /// The terminal outcome, or `None` while the fetch is still in flight.
    #[must_use]
    pub fn outcome(&self) -> Option<Result<FetchResult, String>> {
        self.outcome
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// Whether the part is admission-queued (submitted but not yet started — cap reached).
    #[must_use]
    pub fn is_queued(&self) -> bool {
        self.queued.load(Ordering::Relaxed)
    }
    fn set_queued(&self, q: bool) {
        self.queued.store(q, Ordering::Relaxed);
    }
}

/// The deferred fetch-start a caller hands to [`FetchRegistry::submit`]. In production it
/// spawns the download worker thread; the registry runs it immediately (a permit was free)
/// or from the FIFO queue when a running fetch finishes. Kept a boxed closure so the
/// registry stays a pure coordination type — execution (thread/runtime/transport) is the
/// caller's.
pub type FetchStarter = Box<dyn FnOnce() + Send + 'static>;

/// Default global fetch concurrency: at most this many downloads run at once; the rest
/// wait in FIFO order (submission order = the player's part_index order).
pub const DEFAULT_FETCH_CONCURRENCY: usize = 2;

/// Single-flight registry + global admission control: at most ONE slot per `part_id`
/// (concurrent player views coalesce onto the same download and share its
/// [`FetchProgress`] — the S3 coalescing requirement), and at most `cap` downloads
/// RUNNING process-wide; further submissions queue FIFO in submission order and start as
/// running fetches call [`task_finished`](Self::task_finished). The desktop owns one
/// process-wide instance; the fetch execution (thread + runtime + transport) is the
/// caller-supplied [`FetchStarter`], keeping this a pure coordination type.
pub struct FetchRegistry {
    cap: usize,
    inner: Mutex<RegistryInner>,
}

/// One admitted-but-not-started fetch waiting for a permit. `high` is the priority CLASS
/// (mechanism only — the caller decides policy): the queue keeps every high entry as a
/// contiguous FRONT segment, FIFO within each class, so e.g. the session the user is
/// looking at starts before background dictation prefetches without ever reordering the
/// session's own part sequence.
struct QueuedFetch {
    part_id: String,
    starter: FetchStarter,
    high: bool,
}

#[derive(Default)]
struct RegistryInner {
    slots: HashMap<String, Arc<FetchSlot>>,
    /// FIFO of parts admitted but not yet started (cap reached), with their starters.
    /// Invariant: all `high` entries form a contiguous prefix (see [`QueuedFetch`]).
    queue: VecDeque<QueuedFetch>,
    /// Started-and-not-yet-finished count (each started task calls `task_finished` once).
    running: usize,
}

impl RegistryInner {
    /// The insertion index for a high-class entry: the end of the contiguous high prefix.
    fn high_segment_end(&self) -> usize {
        self.queue.iter().take_while(|q| q.high).count()
    }
}

impl Default for FetchRegistry {
    fn default() -> Self {
        Self::with_cap(DEFAULT_FETCH_CONCURRENCY)
    }
}

impl FetchRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    /// A registry with an explicit concurrency cap (tests; `new()` uses
    /// [`DEFAULT_FETCH_CONCURRENCY`]).
    #[must_use]
    pub fn with_cap(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            inner: Mutex::new(RegistryInner::default()),
        }
    }

    /// Submit a fetch for `part_id` in the NORMAL class (background prefetches). See
    /// [`submit_with_priority`](Self::submit_with_priority) for the semantics.
    pub fn submit(&self, part_id: &str, starter: FetchStarter) -> Arc<FetchSlot> {
        self.submit_with_priority(part_id, starter, false)
    }

    /// Submit a fetch for `part_id`. If a slot already exists the starter is DROPPED and the
    /// existing slot returned (single-flight coalescing). Otherwise the slot is created and
    /// the starter either runs immediately (a permit was free) or queues — `high` entries
    /// join the END of the queue's high prefix (ahead of every normal entry, behind earlier
    /// high ones, so a caller's own submission order is preserved); normal entries join the
    /// back. The slot reads [`FetchSlot::is_queued`] until promoted to running. Every
    /// started starter's task MUST eventually call
    /// [`task_finished`](Self::task_finished) exactly once.
    pub fn submit_with_priority(
        &self,
        part_id: &str,
        starter: FetchStarter,
        high: bool,
    ) -> Arc<FetchSlot> {
        let (slot, run_now) = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = g.slots.get(part_id) {
                return s.clone();
            }
            let s = FetchSlot::new();
            g.slots.insert(part_id.to_string(), s.clone());
            if g.running < self.cap {
                g.running += 1;
                (s, Some(starter))
            } else {
                s.set_queued(true);
                let entry = QueuedFetch {
                    part_id: part_id.to_string(),
                    starter,
                    high,
                };
                if high {
                    let at = g.high_segment_end();
                    g.queue.insert(at, entry);
                } else {
                    g.queue.push_back(entry);
                }
                (s, None)
            }
        };
        if let Some(start) = run_now {
            start(); // outside the lock — the starter may finish/re-enter synchronously
        }
        slot
    }

    /// Promote a QUEUED entry into the high class: it moves to the end of the queue's high
    /// prefix (ahead of every normal entry, behind earlier high ones — relative order among
    /// promoted entries is their promotion order, so a view promoting its parts in
    /// part_index order keeps them in that order). Returns `true` only when an entry
    /// actually moved; running/terminal/absent/already-high parts are untouched (`false`).
    pub fn promote(&self, part_id: &str) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(pos) = g.queue.iter().position(|q| q.part_id == part_id) else {
            return false;
        };
        if g.queue[pos].high {
            return false;
        }
        let Some(mut entry) = g.queue.remove(pos) else {
            return false;
        };
        entry.high = true;
        let at = g.high_segment_end();
        g.queue.insert(at, entry);
        true
    }

    /// A started task finished (any terminal, including cancel): release its permit and
    /// start the next queued fetch, if any (the high prefix drains first by construction).
    /// Called exactly once per started starter.
    pub fn task_finished(&self) {
        let next = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.running = g.running.saturating_sub(1);
            match g.queue.pop_front() {
                Some(q) => {
                    g.running += 1;
                    if let Some(s) = g.slots.get(&q.part_id) {
                        s.set_queued(false);
                    }
                    Some(q.starter)
                }
                None => None,
            }
        };
        if let Some(start) = next {
            start();
        }
    }

    /// Navigate-away semantics: if `part_id` is still admission-QUEUED, remove it (queue
    /// entry + slot) and return `true` — it never starts. A RUNNING (or terminal) fetch is
    /// left untouched (`false`): the download completes into the cache, bounded by the cap.
    pub fn cancel_if_queued(&self, part_id: &str) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let before = g.queue.len();
        g.queue.retain(|q| q.part_id != part_id);
        if g.queue.len() == before {
            return false;
        }
        g.slots.remove(part_id);
        true
    }

    /// The current slot for `part_id`, if one exists.
    #[must_use]
    pub fn get(&self, part_id: &str) -> Option<Arc<FetchSlot>> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .slots
            .get(part_id)
            .cloned()
    }

    /// Whether `part_id` has ANY live slot (queued, running, or unobserved terminal) — the
    /// cache-clear safety probe: a part with a live slot is skipped by the clear.
    #[must_use]
    pub fn is_active(&self, part_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .slots
            .contains_key(part_id)
    }

    /// Drop the slot (cancel/reset). Purges a queued entry too, so a queued part never
    /// starts after removal. A subsequent [`submit`](Self::submit) starts a fresh fetch —
    /// the retry seam after an error terminal and the reset after a user cancel. NOTE: a
    /// RUNNING task's permit is NOT released here — its worker still calls
    /// [`task_finished`](Self::task_finished) when the (possibly cancelled) download ends.
    pub fn remove(&self, part_id: &str) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.slots.remove(part_id);
        g.queue.retain(|q| q.part_id != part_id);
    }
}

// ---- Fetch-cache management (S4 pulled forward) --------------------------------
//
// The keep-until-clear cache is user-visible storage; these primitives back the sync
// panel's "Fetched audio: N MB — Clear" row. They NEVER touch the fetch-tmp dir (in-flight
// encrypted downloads); both walk the cache dir through `settled_cache_files`, and the clear
// additionally skips any file whose part has a live registry slot.

/// Point-in-time cache footprint: decrypted audio files only (decrypt temps excluded).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CacheStats {
    pub bytes: u64,
    pub files: u64,
}

/// The cache dir's SETTLED entries — regular files (directly in `cache_dir`, no recursion)
/// whose name is valid UTF-8 and does NOT carry the [`FETCH_TEMP_PREFIX`] decrypt-temp
/// prefix — yielded as `(entry, name, len)`. Skipping in-flight decrypt temps and anything
/// that is not a regular file is the simplest rule that can never corrupt an in-flight
/// fetch. A missing dir yields nothing; best-effort per entry (an unreadable entry is simply
/// not yielded). Uses `metadata()` (FOLLOWS symlinks), unlike [`sweep_orphan_temps`], which
/// deliberately uses `file_type()` on its own prefix.
fn settled_cache_files(cache_dir: &Path) -> impl Iterator<Item = (std::fs::DirEntry, String, u64)> {
    std::fs::read_dir(cache_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            if name.starts_with(FETCH_TEMP_PREFIX) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let len = meta.len();
            Some((entry, name, len))
        })
}

/// Total bytes + file count of the fetch cache dir. A missing dir is an empty cache (not
/// an error). Counts only settled files: [`FETCH_TEMP_PREFIX`] decrypt temps and anything
/// that is not a regular file are skipped; best-effort per entry (an unreadable entry is
/// simply not counted).
#[must_use]
pub fn cache_stats(cache_dir: &Path) -> CacheStats {
    let mut stats = CacheStats::default();
    for (_, _, len) in settled_cache_files(cache_dir) {
        stats.bytes = stats.bytes.saturating_add(len);
        stats.files += 1;
    }
    stats
}

/// Delete the cache dir's settled audio files, skipping (a) [`FETCH_TEMP_PREFIX`] decrypt
/// temps and (b) any file whose stem (the part_id) `is_active` reports live — an in-flight
/// or just-finished-but-unobserved fetch is never yanked out from under the player. Only
/// regular files directly in `cache_dir` are ever touched (no recursion, and the fetch-tmp
/// dir is a sibling this function never sees). Best-effort per file; returns what was
/// reclaimed. A missing dir reclaims nothing.
pub fn cache_clear<F: Fn(&str) -> bool>(cache_dir: &Path, is_active: F) -> CacheStats {
    let mut removed = CacheStats::default();
    for (entry, name, len) in settled_cache_files(cache_dir) {
        // Cache files are `<part_id>.<ext>`; the stem is the part identity.
        let stem = std::path::Path::new(&name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&name);
        if is_active(stem) {
            continue; // live fetch slot → the part is (or may momentarily be) in use
        }
        if std::fs::remove_file(entry.path()).is_ok() {
            removed.bytes = removed.bytes.saturating_add(len);
            removed.files += 1;
        }
    }
    removed
}
