// SPDX-License-Identifier: AGPL-3.0-only
//! Repo-owned SQLite command backend for the app's live `yapstack.db` (Option A′
//! stage 2). Replaces `tauri-plugin-sql`'s sqlx backend with connections *we*
//! control, so the entire DB path runs through cr-sqlite-initialized connections
//! (per-connection init + finalize-on-drop). For A2 the served database is the
//! same plain (non-CRR) `yapstack.db` — behaviour is identical to the plugin.
//! cr-sqlite init on a plain DB is harmless and dormant until CRR tables exist
//! (A3), which is why we do it from day one: A3 becomes a file swap only.
//!
//! ## Pool + the real concurrency invariant (F4)
//! This service owns ONE writer connection behind a mutex plus a small ring of
//! reader connections round-robined for `select`. WAL + `busy_timeout` on every
//! connection; every SQLite call runs on a blocking thread (`spawn_blocking`).
//!
//! It is tempting to call this "single-writer", but that is NOT the post-cutover
//! reality. After the A3 CRR cutover there are **three writer classes on the one
//! `yapstack.db` WAL file**: (1) this service's serialized writer (UI reads/writes),
//! (2) the sync drain's long-lived `CrsqlDb` connection (push/pull merge), and
//! (3) short-lived `open_managed` connections (audio-part inserts, boot-time
//! patches, reconciliation) opened+dropped inside a single function.
//!
//! The real invariant is therefore **serialization via WAL + `busy_timeout`**, not
//! a single writer: SQLite permits one writer at a time on a WAL file and blocks
//! the others until the lock frees. With `yapstack_schema::BUSY_TIMEOUT` = 10s, the worst-case
//! observable stall for a contended write is ~10s before it would surface
//! `SQLITE_BUSY`; in practice writes are sub-millisecond so overlap serializes
//! transparently. (writer-writer `SQLITE_BUSY` is thus possible only if a peer
//! held the write lock for >10s, which no code path does.)
//!
//! `busy_timeout` alone is not fair: a writer running transactions back to back
//! (sync capture chunks, pull merges) re-takes the lock before a parked waiter's
//! next poll. So this writer, the sync capture/merge transactions and the audio
//! queue enqueues also take a turn on the process-wide
//! [`WriteTurnstile`](yapstack_common::write_turnstile::WriteTurnstile), which
//! serves them in arrival order.
//!
//! ## Read-your-writes
//! `execute` always uses the writer and fully commits (autocommit per command)
//! before its promise resolves; each `select` starts a fresh read transaction on
//! a reader, which under WAL observes the latest committed snapshot. Because a
//! command's write is committed before the next command runs, a read that follows
//! a write across commands sees it.
//!
//! ## Feature switch (no-sync build)
//! cr-sqlite lives in `yapstack-sync`, which is only a dependency under the
//! `sync` feature. When `sync` is OFF we open plain `rusqlite` connections —
//! behaviour is byte-identical, because the extension is only ever needed for
//! CRR tables, which do not exist until the A3 cutover (and cutover requires
//! sync). See [`ManagedConn`].

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use rusqlite::types::{ToSqlOutput, Value as SqlValue, ValueRef};
use rusqlite::{Connection, ToSql};
use serde_json::Value as JsonValue;
use tauri::State;
use yapstack_common::write_turnstile::WriteTurnstile;
use yapstack_schema::sql_preview;

/// Number of reader connections. A small ring is plenty for a single-window
/// desktop app; the writer is separate so reads never block behind a write lock.
const READER_COUNT: usize = 4;

/// Rows one background step moves, and the pause after it. A step holds the write lock
/// for tens of milliseconds, and the pause leaves at least half the time to other writes.
const SEARCH_RENUMBER_ROWS: usize = 500;
const SEARCH_RENUMBER_PAUSE: std::time::Duration = std::time::Duration::from_millis(30);

/// A managed on-disk SQLite connection.
///
/// Under the `sync` feature this is a [`yapstack_sync::CrsqlDb`] — cr-sqlite is
/// initialized on this connection only, and `crsql_finalize()` runs on drop.
/// Without the feature it is a plain [`rusqlite::Connection`]. Both apply the
/// same pragmas (WAL, foreign keys ON, busy_timeout) so behaviour is identical.
pub struct ManagedConn {
    #[cfg(feature = "sync")]
    inner: yapstack_sync::CrsqlDb,
    #[cfg(not(feature = "sync"))]
    inner: Connection,
}

impl ManagedConn {
    /// Open `path`, initialize cr-sqlite (sync feature only), and apply the
    /// shared pragmas.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        // Fresh-install durability (R7): SQLite CANNOT create intermediate
        // directories — `sqlite3_open` only creates the DB FILE, never its
        // parent. The removed tauri-plugin-sql created the app-data/config dir
        // implicitly; we now own every open, so on a CLEAN install (no
        // pre-existing %APPDATA%/%LOCALAPPDATA% dirs) `Connection::open` would
        // fail with SQLITE_CANTOPEN merely because the directory is absent —
        // which previously aborted the whole app under release `panic=abort`.
        // Create the parent up front (idempotent, cheap) so every open path —
        // `DbService::open` AND every `open_managed` caller — is safe on a
        // fresh tree. lib.rs setup also creates these dirs; this is the
        // belt-and-suspenders guarantee at the point of first use.
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        #[cfg(feature = "sync")]
        {
            // CrsqlDb::open already applies busy_timeout + inits cr-sqlite +
            // confirms CRR is callable. We additionally set WAL + foreign keys
            // to match the plugin's sqlx defaults.
            let db = yapstack_sync::CrsqlDb::open(path).map_err(|e| match e {
                yapstack_sync::SyncError::Sqlite(e) => e,
                e => rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
                    Some(format!("cr-sqlite init: {e}")),
                ),
            })?;
            yapstack_schema::apply_pragmas(db.conn())?;
            Ok(Self { inner: db })
        }
        #[cfg(not(feature = "sync"))]
        {
            let conn = Connection::open(path)?;
            yapstack_schema::apply_pragmas(&conn)?;
            Ok(Self { inner: conn })
        }
    }

    /// Borrow the underlying rusqlite connection.
    pub fn conn(&self) -> &Connection {
        #[cfg(feature = "sync")]
        {
            self.inner.conn()
        }
        #[cfg(not(feature = "sync"))]
        {
            &self.inner
        }
    }
}

/// Whether opening failed because the file's contents are damaged, rather than because it
/// couldn't be reached.
pub fn is_damaged(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt)
    )
}

/// The write path's affected-row signal — the only success-side answer a
/// `db_execute` returns. (It once mirrored tauri-plugin-sql's `QueryResult`; that
/// plugin is gone, and `last_insert_id` went with it: every table in this schema
/// has a TEXT UUID primary key, so `last_insert_rowid()` only ever yielded an
/// implicit rowid no caller can use.)
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbExecuteResult {
    pub rows_affected: u64,
}

/// One selected row as an ordered-by-name JSON object, matching the plugin.
pub type DbRow = serde_json::Map<String, JsonValue>;

/// One writer connection + a ring of reader connections, all open on the same
/// on-disk file. Held inside [`DbService`] behind an `RwLock<Option<Pool>>` so the
/// A3 CRR cutover can drop **every** connection (`None`) for the file swap and
/// reopen a fresh pool afterwards.
struct Pool {
    writer: Mutex<ManagedConn>,
    readers: Vec<Mutex<ManagedConn>>,
    next_reader: AtomicUsize,
}

impl Pool {
    /// Open the writer, run pending migrations on it BEFORE any reader is opened,
    /// then open the reader ring.
    fn open(path: &Path) -> rusqlite::Result<Self> {
        let writer = ManagedConn::open(path)?;
        // Migrations run first, on the writer, so readers open on the migrated
        // schema and the first command observes a fully-migrated DB.
        run_migrations(writer.conn())?;
        #[cfg(feature = "sync")]
        prepare_for_sync(writer.conn());
        let mut readers = Vec::with_capacity(READER_COUNT);
        for _ in 0..READER_COUNT {
            readers.push(Mutex::new(ManagedConn::open(path)?));
        }
        Ok(Self {
            writer: Mutex::new(writer),
            readers,
            next_reader: AtomicUsize::new(0),
        })
    }

    fn execute(&self, query: &str, values: &[JsonValue]) -> rusqlite::Result<DbExecuteResult> {
        let guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let conn = guard.conn();
        let mut stmt = conn.prepare(query)?;
        bind_all(&mut stmt, values)?;
        let rows_affected = stmt.raw_execute()?;
        Ok(DbExecuteResult {
            rows_affected: rows_affected as u64,
        })
    }

    /// Run `f` on the next reader connection (round-robin).
    fn read<T>(&self, f: impl FnOnce(&Connection) -> T) -> T {
        let idx = self.next_reader.fetch_add(1, Ordering::Relaxed) % self.readers.len();
        let guard = self.readers[idx].lock().unwrap_or_else(|e| e.into_inner());
        f(guard.conn())
    }

    fn select(
        conn: &Connection,
        query: &str,
        values: &[JsonValue],
    ) -> rusqlite::Result<Vec<DbRow>> {
        let mut stmt = conn.prepare(query)?;
        let col_names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let col_count = col_names.len();
        bind_all(&mut stmt, values)?;
        let mut rows = stmt.raw_query();
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let mut map = serde_json::Map::with_capacity(col_count);
            for (i, name) in col_names.iter().enumerate() {
                map.insert(name.clone(), value_ref_to_json(row.get_ref(i)?));
            }
            out.push(map);
        }
        Ok(out)
    }
}

/// Create sync's own tables in a library set up for sync, while nothing else can write to it.
/// The library opens even if this fails; sync then creates them as it needs them.
#[cfg(feature = "sync")]
fn prepare_for_sync(conn: &Connection) {
    use yapstack_sync::schema::{ensure_local_tables, is_crr};
    let prepared = is_crr(conn, "sessions").and_then(|synced| match synced {
        true => ensure_local_tables(conn),
        false => Ok(()),
    });
    if let Err(e) = prepared {
        tracing::warn!("creating sync's own tables failed: {e}");
    }
}

/// Bind `values` to a prepared statement by **explicit placeholder number**, not by
/// first-appearance order (F7). SQLite assigns a named/numbered placeholder
/// (`$N`, `?N`, `:N`, `@N`) its bind index by first appearance, so `params_from_iter`
/// mis-binds a query like `SELECT $2, $1` (it would feed `values[0]` to `$2`). db.ts
/// treats `$N` as "the Nth bind value", so we honour that: for each real SQLite
/// parameter slot we read its name, parse the trailing integer `N`, and bind
/// `values[N-1]`. Anonymous `?` (no name) falls back to slot order. Using
/// `parameter_name` means SQLite's own parser decides what is a placeholder — a `$`
/// inside a string literal is never mistaken for one.
fn bind_all(stmt: &mut rusqlite::Statement<'_>, values: &[JsonValue]) -> rusqlite::Result<()> {
    let count = stmt.parameter_count();
    for slot in 1..=count {
        let value_index = match stmt.parameter_name(slot) {
            // "$2" / "?2" / ":2" / "@2" -> bind value #2 (1-based) regardless of where
            // it appears in the SQL text.
            Some(name) => {
                let digits: String = name.chars().filter(|c| c.is_ascii_digit()).collect();
                match digits.parse::<usize>() {
                    Ok(n) if n >= 1 => n - 1,
                    // A non-numeric named param ($foo): bind by appearance slot.
                    _ => slot - 1,
                }
            }
            // Anonymous "?" has no name: positional by appearance.
            None => slot - 1,
        };
        let v = values
            .get(value_index)
            .ok_or_else(|| rusqlite::Error::InvalidParameterCount(values.len(), count))?;
        stmt.raw_bind_parameter(slot, Bind(v))?;
    }
    Ok(())
}

/// The command backend: one writer + a ring of readers over `yapstack.db`.
///
/// ## Cutover-time quiesce (A3)
/// The pool is `RwLock<Option<Pool>>` plus a `swapping` fast-path flag. During the
/// enable-time CRR cutover the sync layer calls [`DbService::close_for_swap`]: it
/// raises `swapping` (so new `execute`/`select` fail-fast, never blocking), waits
/// for in-flight commands to finish (the write lock), checkpoints the writer, and
/// drops every connection so `crsql_finalize()` runs and the file can be renamed.
/// [`DbService::reopen`] rebuilds the pool on the swapped-in file. During the
/// (sub-second) window `db_select` returns a retryable `SQLITE_BUSY`
/// (`DB_SWAP_IN_PROGRESS`), and the frontend retries. A write never sees it: the cutover
/// holds the [`WriteTurnstile`] turn for longer than that window, and
/// [`DbService::execute`] waits for the turn before it touches the pool, however long that
/// takes, so no write is refused or given up on.
pub struct DbService {
    /// The served file — read only by [`DbService::reopen`] (sync-only cutover), so
    /// it is otherwise dead in the no-sync build.
    #[cfg_attr(not(feature = "sync"), allow(dead_code))]
    path: PathBuf,
    /// Fast-path gate: set true for the swap window so callers fail-fast before ever
    /// contending on the pool lock (prevents reader-preferring `RwLock` starvation of
    /// the swap writer).
    swapping: AtomicBool,
    /// `None` only during the swap window (between `close_for_swap` and `reopen`).
    pool: RwLock<Option<Pool>>,
    /// Held for each step that renumbers the search index, and by the cutover for as
    /// long as it compares row counts (see [`DbService::pause_renumbering`]).
    renumbering: Mutex<()>,
}

/// Managed Tauri state handle.
pub type DbServiceState = Arc<DbService>;

/// Retryable error surfaced to `db_execute`/`db_select` callers during the cutover
/// swap window. `SQLITE_BUSY` marks it retryable; the message is a stable sentinel
/// the frontend can recognize.
fn swap_in_progress_err() -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
        Some(
            "DB_SWAP_IN_PROGRESS: the database is briefly unavailable while sync is being \
             enabled; retry shortly"
                .to_string(),
        ),
    )
}

/// Error for an incomplete pre-swap checkpoint (F2). `busy != 0` → a concurrent
/// lock blocked the checkpoint; `log != 0` → frames still in the -wal. Either way
/// the main file is not self-contained and the swap must abort.
#[cfg(feature = "sync")]
fn checkpoint_incomplete_err(busy: i64, log: i64, checkpointed: i64) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
        Some(format!(
            "cutover pre-swap checkpoint incomplete (busy={busy}, log_frames={log}, \
             checkpointed={checkpointed}); the -wal did not fully fold into the main DB, \
             so the swap was aborted and the live DB left untouched — retry shortly"
        )),
    )
}

impl DbService {
    /// Open the pool for `path`, running migrations on the writer before serving.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let pool = Pool::open(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            swapping: AtomicBool::new(false),
            pool: RwLock::new(Some(pool)),
            renumbering: Mutex::new(()),
        })
    }

    /// Run a write (INSERT/UPDATE/DELETE/DDL) on the serialized writer.
    ///
    /// Every command is one autocommit statement, so the write turn brackets the whole
    /// write transaction. It makes the sync drain's back-to-back capture/merge transactions
    /// hand the lock to this writer in arrival order (see `WriteTurnstile`); reads never
    /// take it. The cutover holds the turn across its file swap, so it's taken before
    /// looking at the pool: a write waits the swap out and runs on the file that came of it.
    /// [`DbService::renumber_search_step`] takes it the same way.
    pub fn execute(&self, query: &str, values: &[JsonValue]) -> rusqlite::Result<DbExecuteResult> {
        let _turn = WriteTurnstile::process().acquire();
        if self.swapping.load(Ordering::Acquire) {
            return Err(swap_in_progress_err());
        }
        let guard = self.pool.read().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some(pool) => pool.execute(query, values),
            None => Err(swap_in_progress_err()),
        }
    }

    /// Run a read on the next reader connection (round-robin).
    pub fn select(&self, query: &str, values: &[JsonValue]) -> rusqlite::Result<Vec<DbRow>> {
        self.read(|conn| Pool::select(conn, query, values))?
    }

    /// Run `f` on the next reader connection. `f` must only read.
    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> T) -> rusqlite::Result<T> {
        if self.swapping.load(Ordering::Acquire) {
            return Err(swap_in_progress_err());
        }
        let guard = self.pool.read().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some(pool) => Ok(pool.read(f)),
            None => Err(swap_in_progress_err()),
        }
    }

    /// One step of renumbering the transcript search index (ADR 0015). Returns whether
    /// there is more to do. Each step takes the writer and a write turn of its own, so
    /// other writes go in between.
    ///
    /// The order of the locks matters: `renumbering`, the write turn, the pool, the writer.
    /// A save takes the last three in that order. The turn can't go first, because the
    /// cutover holds `renumbering` when it asks for the turn.
    fn renumber_search_step(&self) -> rusqlite::Result<bool> {
        let _step = self.renumbering.lock().unwrap_or_else(|e| e.into_inner());
        let _turn = WriteTurnstile::process().acquire();
        if self.swapping.load(Ordering::Acquire) {
            return Err(swap_in_progress_err());
        }
        let guard = self.pool.read().unwrap_or_else(|e| e.into_inner());
        let pool = guard.as_ref().ok_or_else(swap_in_progress_err)?;
        let writer = pool.writer.lock().unwrap_or_else(|e| e.into_inner());
        yapstack_schema::search_index::renumber_step(writer.conn(), SEARCH_RENUMBER_ROWS)
    }

    /// Waits for the renumbering step in progress, then holds off the next one until the
    /// guard drops. The cutover needs it: it counts the rows of every table, the search
    /// index's own included, and renumbering changes those. A step taken after the cutover
    /// copied the database would also be lost with the old file.
    #[cfg(feature = "sync")]
    pub fn pause_renumbering(&self) -> std::sync::MutexGuard<'_, ()> {
        self.renumbering.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Finish renumbering the search index on a background thread. Search is complete
    /// meanwhile, only slower, so nothing waits for this. A quit leaves the rest for the
    /// next launch.
    pub fn renumber_search_in_background(self: &Arc<Self>) {
        let db = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("search-renumber".into())
            .spawn(move || {
                let started = std::time::Instant::now();
                let mut steps = 0u32;
                loop {
                    match db.renumber_search_step() {
                        Ok(true) => steps += 1,
                        Ok(false) => break,
                        // The cutover swap or another writer: wait it out.
                        Err(e) if is_busy_error(&e) => {
                            std::thread::sleep(std::time::Duration::from_secs(1));
                        }
                        Err(e) => {
                            tracing::error!("renumbering the search index stopped: {e}");
                            return;
                        }
                    }
                    std::thread::sleep(SEARCH_RENUMBER_PAUSE);
                }
                if steps > 0 {
                    tracing::info!(
                        "renumbered the search index in {steps} steps, {:.1} s",
                        started.elapsed().as_secs_f64()
                    );
                }
            });
        if let Err(e) = spawned {
            tracing::error!("could not start renumbering the search index: {e}");
        }
    }

    /// Quiesce the pool for the A3 file swap: raise the fast-path gate, wait for
    /// in-flight commands (write lock), checkpoint the writer so the `-wal` merges
    /// into the main file, then drop every connection (`crsql_finalize()` runs on
    /// drop). After this returns, the on-disk file has no live handles and can be
    /// renamed. Pairs with [`DbService::reopen`].
    ///
    /// Only exists under the `sync` feature — the cutover it serves is sync-only.
    /// The short-lived per-call connections in [`crate::db`] (`open_managed`) aren't
    /// tracked here: the two that can run during a cutover take the write turn it holds.
    #[cfg(feature = "sync")]
    pub fn close_for_swap(&self) -> rusqlite::Result<()> {
        self.swapping.store(true, Ordering::Release);
        let mut guard = self.pool.write().unwrap_or_else(|e| e.into_inner());
        if let Some(pool) = guard.as_ref() {
            // F2: the checkpoint result is load-bearing. `wal_checkpoint(TRUNCATE)`
            // returns (busy, log, checkpointed): `busy != 0` means another connection
            // held a read/write lock and the checkpoint could NOT run to completion;
            // `log != 0` means frames remain in the -wal that did not fold into the
            // main file. Either way the on-disk `yapstack.db` is NOT self-contained, so
            // dropping the handle and force-deleting `-wal` (as the cutover does next)
            // would LOSE those frames. Abort the swap cleanly: leave the pool intact,
            // lower the fast-path gate, and surface the verbatim reason. The caller
            // aborts the cutover with the live DB completely untouched.
            let checkpoint = {
                let w = pool.writer.lock().unwrap_or_else(|e| e.into_inner());
                w.conn()
                    .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                        ))
                    })
            };
            match checkpoint {
                // Fully self-contained: busy=0 and no frames remain. `log <= 0` covers both
                // a full checkpoint (0) and a non-WAL DB (-1); `busy != 0` or `log > 0`
                // means the -wal did not fully fold and the swap must abort.
                Ok((0, log, _)) if log <= 0 => {}
                Ok((busy, log, ckpt)) => {
                    self.swapping.store(false, Ordering::Release);
                    return Err(checkpoint_incomplete_err(busy, log, ckpt));
                }
                Err(e) => {
                    self.swapping.store(false, Ordering::Release);
                    return Err(e);
                }
            }
        }
        *guard = None; // drop Pool -> drop every ManagedConn -> crsql_finalize.
        Ok(())
    }

    /// Rebuild the pool on the (possibly swapped) file and lower the fast-path gate.
    /// Runs migrations again; on a CRR-prepared live DB every migration is already
    /// recorded so this is a no-op. Pairs with [`DbService::close_for_swap`].
    #[cfg(feature = "sync")]
    pub fn reopen(&self) -> rusqlite::Result<()> {
        let pool = Pool::open(&self.path)?;
        {
            let mut guard = self.pool.write().unwrap_or_else(|e| e.into_inner());
            *guard = Some(pool);
        }
        self.swapping.store(false, Ordering::Release);
        Ok(())
    }

    /// Unconditionally drop the current pool WITHOUT checkpointing — raise the
    /// fast-path gate and release every connection so the served file has no live
    /// handles. Unlike [`DbService::close_for_swap`] there is no checkpoint gate: the
    /// caller is DISCARDING the served file (e.g. a cutover rollback about to rename a
    /// backup over it), so folding the `-wal` first is pointless. Load-bearing on
    /// Windows: `std::fs::rename`/`remove_file` on a file SQLite still holds open fails
    /// with a sharing violation (the SQLite VFS opens without `FILE_SHARE_DELETE`), so
    /// the pool MUST be gone before the rollback renames. Pairs with
    /// [`DbService::reopen`], which rebuilds the pool on the restored file.
    #[cfg(feature = "sync")]
    pub fn discard_pool(&self) {
        self.swapping.store(true, Ordering::Release);
        let mut guard = self.pool.write().unwrap_or_else(|e| e.into_inner());
        *guard = None; // drop Pool -> drop every ManagedConn -> crsql_finalize.
    }
}

#[cfg(feature = "sync")]
impl yapstack_sync_client::library::LibraryHost for DbService {
    fn close_for_swap(&self) -> rusqlite::Result<()> {
        DbService::close_for_swap(self)
    }
    fn reopen(&self) -> rusqlite::Result<()> {
        DbService::reopen(self)
    }
    fn discard_pool(&self) {
        DbService::discard_pool(self)
    }
    fn pause_renumbering(&self) -> std::sync::MutexGuard<'_, ()> {
        DbService::pause_renumbering(self)
    }
}

/// Binds a JSON value as a SQLite parameter, matching tauri-plugin-sql's binding
/// exactly: null → NULL, string → TEXT, **any number → f64/REAL** (SQLite column
/// affinity converts to INTEGER for integer columns, as it did under the plugin).
/// Booleans and composite values are only defensive — db.ts never binds them.
struct Bind<'a>(&'a JsonValue);

impl ToSql for Bind<'_> {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        let v = match self.0 {
            JsonValue::Null => SqlValue::Null,
            JsonValue::Bool(b) => SqlValue::Integer(i64::from(*b)),
            JsonValue::Number(n) => SqlValue::Real(n.as_f64().unwrap_or_default()),
            JsonValue::String(s) => SqlValue::Text(s.clone()),
            other @ (JsonValue::Array(_) | JsonValue::Object(_)) => {
                SqlValue::Text(serde_json::to_string(other).unwrap_or_default())
            }
        };
        Ok(ToSqlOutput::Owned(v))
    }
}

/// Maps a SQLite value to JSON by storage class, matching the plugin's decoder:
/// INTEGER → number(i64), REAL → number(f64), TEXT → string, BLOB → array of
/// byte-numbers, NULL → null.
fn value_ref_to_json(v: ValueRef<'_>) -> JsonValue {
    match v {
        ValueRef::Null => JsonValue::Null,
        ValueRef::Integer(i) => JsonValue::Number(i.into()),
        ValueRef::Real(f) => serde_json::Number::from_f64(f)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        ValueRef::Text(bytes) => JsonValue::String(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => JsonValue::Array(
            bytes
                .iter()
                .map(|b| JsonValue::Number((*b).into()))
                .collect(),
        ),
    }
}

/// Apply the migrations this build knows with the shared runner
/// ([`yapstack_schema::run_migrations`]). A migration that fails on a divergent dev DB is
/// logged and skipped rather than aborting startup; on a fresh DB all succeed.
///
/// Returns the list of versions applied by this call (empty when already up-to-date).
pub fn run_migrations(conn: &Connection) -> rusqlite::Result<Vec<i64>> {
    run_migrations_list(conn, &yapstack_schema::migrations())
}

/// The tables whose [`yapstack_schema::MigrationKind::CreateSyncTable`] migration the last
/// migration run couldn't finish, for sync lane status (ADR 0006 §1). The writer's run
/// fills [`SyncTableSetupFailures::process`] at open, the drain's boot heal resolves a
/// table it converts, and `sync_status` reads it.
#[derive(Debug, Default)]
pub struct SyncTableSetupFailures {
    migrations: Mutex<Vec<yapstack_schema::Migration>>,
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

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<yapstack_schema::Migration>> {
        self.migrations.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn clear(&self) {
        self.lock().clear();
    }

    /// `m` (a `CreateSyncTable`) didn't finish.
    pub(crate) fn add(&self, m: yapstack_schema::Migration) {
        let mut migrations = self.lock();
        if !migrations.iter().any(|f| f.version == m.version) {
            migrations.push(m);
        }
    }

    /// Drop each migration whose table and indexes are in place in `conn` now, the table a
    /// CRR with current triggers (the check a failed run is recorded by,
    /// [`yapstack_schema::schema_is_in_place`]). An entry whose check errors is kept.
    #[cfg(feature = "sync")]
    pub fn resolve_landed(&self, conn: &Connection) {
        self.lock()
            .retain(|m| !yapstack_schema::schema_is_in_place(conn, m).unwrap_or(false));
    }

    /// The tables of the migrations that didn't finish. Read only by sync lane status,
    /// which a build without sync doesn't have.
    #[cfg(feature = "sync")]
    pub fn tables(&self) -> Vec<String> {
        self.lock()
            .iter()
            .filter_map(created_sync_table)
            .map(str::to_string)
            .collect()
    }
}

/// The table a `CreateSyncTable` migration creates.
fn created_sync_table(m: &yapstack_schema::Migration) -> Option<&'static str> {
    match m.kind {
        yapstack_schema::MigrationKind::CreateSyncTable { table } => Some(table),
        _ => None,
    }
}

/// Migration runner over an explicit list (so tests can drive the CRR-wrap path
/// with a synthetic migration). See [`run_migrations`].
pub fn run_migrations_list(
    conn: &Connection,
    migrations: &[yapstack_schema::Migration],
) -> rusqlite::Result<Vec<i64>> {
    run_migrations_list_with(conn, migrations, SyncTableSetupFailures::process())
}

/// [`run_migrations_list`], reporting the `CreateSyncTable` migrations it couldn't finish
/// to `failures` (replacing what an earlier run reported).
fn run_migrations_list_with(
    conn: &Connection,
    migrations: &[yapstack_schema::Migration],
    failures: &SyncTableSetupFailures,
) -> rusqlite::Result<Vec<i64>> {
    failures.clear();
    yapstack_schema::run_migrations(conn, migrations, &|_, _| Ok(()), |m, e| {
        tracing::error!(
            "migration v{} ({}) failed; skipping: {e}",
            m.version,
            m.description
        );
        if created_sync_table(m).is_some() {
            failures.add(*m);
        }
        Ok(())
    })
}

/// Open a single managed connection for the ad-hoc Rust-side writers in
/// [`crate::db`] (audio-part inserts, runtime-schema patches, reconciliation).
/// Routing them through here NOW means they open cr-sqlite-initialized
/// connections under the `sync` feature, so the A3 CRR cutover does not have to
/// chase them: they will already be able to write CRR tables (and they finalize
/// cleanly on drop).
pub fn open_managed(path: &Path) -> rusqlite::Result<ManagedConn> {
    ManagedConn::open(path)
}

/// True for SQLite's transient contention class — `SQLITE_BUSY` (incl. the
/// `SQLITE_BUSY_SNAPSHOT` extended code) and `SQLITE_LOCKED`. These mean "another connection
/// holds the write lock right now", never "your statement or data is wrong".
fn is_busy_error(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(err, _)
            if matches!(
                err.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

/// Log a failed DB command at the honest level for its CLASS.
///
/// A busy/locked failure is a TRANSIENT contention event that the caller retries (the
/// frontend's `invokeWithSwapRetry` in `db-backend.ts` makes up to 8 lock retries): warning
/// once per attempt turned one self-healing boot-time blip into nine scary WARN lines in the
/// owner's log for an operation that then SUCCEEDED. Rust cannot see the JS attempt number, so the honest
/// smallest change is to log the busy class at DEBUG (still in the rolling log, still
/// diagnosable) and keep WARN for every error the retry loop cannot fix. A final,
/// retries-exhausted failure is still surfaced loudly — by the frontend, which is the only
/// layer that knows it was the last attempt (T032 reporting).
fn log_db_failure(role: &'static str, preview: &str, e: &rusqlite::Error) {
    if is_busy_error(e) {
        tracing::debug!(
            role,
            sql = %preview,
            "db {role} busy/locked (transient, caller retries): {e}"
        );
    } else {
        tracing::warn!(role, sql = %preview, "db {role} failed: {e}");
    }
}

/// Run one DB command off the async runtime and report it honestly.
///
/// Honest errors: the command's `Err` string used to be the ONLY record of a
/// failed statement — the frontend swallowed it into a generic toast and nothing
/// reached the rolling log. It is logged here, at the layer that still has the
/// statement, the connection `role`, and — crucially — the TYPED error, so a
/// transient lock is not shouted at the same volume as a broken statement.
async fn run_db<T: Send + 'static>(
    svc: DbServiceState,
    query: String,
    values: Vec<JsonValue>,
    role: &'static str,
    f: impl FnOnce(&DbService, &str, &[JsonValue]) -> rusqlite::Result<T> + Send + 'static,
) -> Result<T, String> {
    // Computed before `query` moves into the blocking closure. Cheap (bounded to
    // ~40 chars) and unconditional so a failure is never silent.
    let preview = sql_preview(&query);
    let raw = tokio::task::spawn_blocking(move || f(&svc, &query, &values))
        .await
        .map_err(|e| e.to_string())?;
    if let Err(ref e) = raw {
        log_db_failure(role, &preview, e);
    }
    raw.map_err(|e| e.to_string())
}

/// `db.execute(sql, params)` — write path. Rejects on SQL error.
#[tauri::command]
#[specta::specta]
pub async fn db_execute(
    service: State<'_, DbServiceState>,
    query: String,
    values: Vec<JsonValue>,
) -> Result<DbExecuteResult, String> {
    let result = run_db(
        service.inner().clone(),
        query,
        values,
        "writer",
        |svc, q, v| svc.execute(q, v),
    )
    .await;
    // Local-write kick (SSE-latency deliverable 2): a committed local write nudges the sync
    // drain to run a push-capturing cycle promptly (debounced). No-op when sync is off or no
    // drain is running; never affects the command's result.
    #[cfg(feature = "sync")]
    if result.is_ok() {
        crate::sync::note_local_write();
    }
    result
}

/// `db.select(sql, params)` — read path. Returns rows as JSON objects.
#[tauri::command]
#[specta::specta]
pub async fn db_select(
    service: State<'_, DbServiceState>,
    query: String,
    values: Vec<JsonValue>,
) -> Result<Vec<DbRow>, String> {
    run_db(
        service.inner().clone(),
        query,
        values,
        "reader",
        |svc, q, v| svc.select(q, v),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_db() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        (dir, path)
    }

    fn service_with_schema() -> (tempfile::TempDir, DbService) {
        let (dir, path) = temp_db();
        let svc = DbService::open(&path).expect("open service");
        (dir, svc)
    }

    /// A file that isn't a library is refused and left exactly as it was.
    #[test]
    fn a_corrupt_library_is_not_opened_or_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        let corrupt = vec![0x5a; 8192];
        std::fs::write(&path, &corrupt).unwrap();
        let error = DbService::open(&path).err().unwrap();
        assert_eq!(error.to_string(), "file is not a database");
        assert!(is_damaged(&error));
        assert_eq!(std::fs::read(&path).unwrap(), corrupt);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// The header is fine here, so only reading the tables shows the damage.
    #[test]
    fn a_library_damaged_after_its_header_is_reported_as_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        drop(DbService::open(&path).unwrap());
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[100..4096].fill(0x5a);
        std::fs::write(&path, &bytes).unwrap();
        let error = DbService::open(&path).err().unwrap();
        assert!(is_damaged(&error), "{error}");
    }

    /// R7 fresh-install crash regression: opening the DB at a path whose parent
    /// directory does NOT exist must succeed (create the dir + a usable empty,
    /// migrated DB) rather than fail with SQLITE_CANTOPEN. This is the exact
    /// condition a clean Windows install hit: `%APPDATA%\<id>\yapstack.db` with
    /// `%APPDATA%\<id>` absent. Before the fix, `Connection::open` errored and
    /// the `.expect()` in setup panic-aborted the app.
    #[test]
    fn open_creates_missing_parent_dirs_fresh_install() {
        let root = tempfile::tempdir().unwrap();
        // A path two levels deep under a directory tree that does not exist yet.
        let db_path = root
            .path()
            .join("does-not-exist")
            .join("config")
            .join("yapstack.db");
        assert!(
            !db_path.parent().unwrap().exists(),
            "precondition: parent absent"
        );

        let svc = DbService::open(&db_path).expect("open must create the parent dir and succeed");
        assert!(db_path.exists(), "the DB file must have been created");

        // The DB is fully migrated and usable: the core table exists and is empty.
        let rows = svc
            .select("SELECT COUNT(*) AS c FROM sessions", &[])
            .expect("query a fresh, migrated, empty DB");
        assert_eq!(rows[0]["c"], serde_json::json!(0));
    }

    #[test]
    fn execute_and_select_round_trip_with_param_binding() {
        let (_dir, svc) = service_with_schema();
        let res = svc
            .execute(
                "INSERT INTO sessions (id, title, source) VALUES ($1, $2, $3)",
                &[json!("s1"), json!("Title"), json!("Mic")],
            )
            .unwrap();
        assert_eq!(res.rows_affected, 1);

        let rows = svc
            .select(
                "SELECT id, title, total_segments FROM sessions WHERE id = $1",
                &[json!("s1")],
            )
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], json!("s1"));
        assert_eq!(rows[0]["title"], json!("Title"));
        // total_segments is INTEGER DEFAULT 0 → number, not float.
        assert_eq!(rows[0]["total_segments"], json!(0));
    }

    #[test]
    fn read_your_writes_across_writer_and_reader() {
        let (_dir, svc) = service_with_schema();
        svc.execute(
            "INSERT INTO sessions (id, source) VALUES ($1, $2)",
            &[json!("ryw"), json!("Mic")],
        )
        .unwrap();
        // Immediately readable from a reader connection (WAL + committed write).
        let rows = svc
            .select("SELECT id FROM sessions WHERE id = $1", &[json!("ryw")])
            .unwrap();
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn value_mapping_int_float_text_blob_null() {
        let (_dir, path) = temp_db();
        let svc = DbService::open(&path).unwrap();
        svc.execute(
            "CREATE TABLE vals (i INTEGER, f REAL, t TEXT, b BLOB, n TEXT)",
            &[],
        )
        .unwrap();
        // Blob inserted via literal (db.ts never binds blobs); NULL via literal.
        svc.execute(
            "INSERT INTO vals (i, f, t, b, n) VALUES (42, 3.5, 'hi', x'01020304', NULL)",
            &[],
        )
        .unwrap();
        let rows = svc.select("SELECT i, f, t, b, n FROM vals", &[]).unwrap();
        let r = &rows[0];
        assert_eq!(r["i"], json!(42));
        assert_eq!(r["f"], json!(3.5));
        assert_eq!(r["t"], json!("hi"));
        assert_eq!(r["b"], json!([1, 2, 3, 4]));
        assert_eq!(r["n"], JsonValue::Null);
    }

    #[test]
    fn number_param_binds_like_plugin_and_reads_back_by_affinity() {
        let (_dir, path) = temp_db();
        let svc = DbService::open(&path).unwrap();
        svc.execute("CREATE TABLE t (i INTEGER, r REAL)", &[])
            .unwrap();
        // Bound as f64 (plugin semantics); INTEGER affinity stores 7 as integer.
        svc.execute(
            "INSERT INTO t (i, r) VALUES ($1, $2)",
            &[json!(7), json!(2.5)],
        )
        .unwrap();
        let rows = svc.select("SELECT i, r FROM t", &[]).unwrap();
        assert_eq!(rows[0]["i"], json!(7)); // integer, not 7.0
        assert_eq!(rows[0]["r"], json!(2.5));
    }

    #[test]
    fn writes_wait_for_the_write_turn_and_reads_do_not() {
        let (_dir, path) = temp_db();
        let svc = Arc::new(DbService::open(&path).unwrap());
        let held = WriteTurnstile::process().acquire();
        let writer = {
            let svc = svc.clone();
            std::thread::spawn(move || {
                svc.execute(
                    "INSERT INTO sessions (id, source) VALUES ('turn', 'Mic')",
                    &[],
                )
                .unwrap();
            })
        };
        while WriteTurnstile::process().waiting() < 1 {
            std::thread::yield_now();
        }
        // A read is served while the turn is held, and the queued write has not landed.
        let rows = svc
            .select("SELECT id FROM sessions WHERE id = 'turn'", &[])
            .unwrap();
        assert!(rows.is_empty());
        drop(held);
        writer.join().unwrap();
        let rows = svc
            .select("SELECT id FROM sessions WHERE id = 'turn'", &[])
            .unwrap();
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn concurrent_smoke_no_busy_escape() {
        let (_dir, path) = temp_db();
        let svc = Arc::new(DbService::open(&path).unwrap());
        svc.execute(
            "INSERT INTO sessions (id, source) VALUES ('base', 'Mic')",
            &[],
        )
        .unwrap();
        let mut handles = Vec::new();
        for n in 0..8 {
            let svc = svc.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..50 {
                    let id = format!("c{n}-{i}");
                    svc.execute(
                        "INSERT INTO sessions (id, source) VALUES ($1, $2)",
                        &[json!(id), json!("Mic")],
                    )
                    .expect("write must not BUSY");
                    let _ = svc
                        .select("SELECT COUNT(*) AS c FROM sessions", &[])
                        .expect("read must not BUSY");
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let rows = svc
            .select("SELECT COUNT(*) AS c FROM sessions", &[])
            .unwrap();
        assert_eq!(rows[0]["c"], json!(1 + 8 * 50));
    }

    /// F7: `$N` placeholders must bind by their explicit number, not by first
    /// appearance in the SQL. A query that references `$2` before `$1` must still
    /// receive `values[1]` at `$2` and `values[0]` at `$1`.
    #[test]
    fn out_of_order_dollar_params_bind_by_number_not_appearance() {
        let (_dir, path) = temp_db();
        let svc = DbService::open(&path).unwrap();
        let rows = svc
            .select("SELECT $2 AS a, $1 AS b", &[json!("one"), json!("two")])
            .unwrap();
        // Correct: a = values[1] = "two", b = values[0] = "one".
        assert_eq!(rows[0]["a"], json!("two"));
        assert_eq!(rows[0]["b"], json!("one"));

        // A repeated placeholder still binds by number.
        let rows = svc
            .select(
                "SELECT $1 AS a, $1 AS b, $2 AS c",
                &[json!("x"), json!("y")],
            )
            .unwrap();
        assert_eq!(rows[0]["a"], json!("x"));
        assert_eq!(rows[0]["b"], json!("x"));
        assert_eq!(rows[0]["c"], json!("y"));

        // Out-of-order in an INSERT round-trips correctly through the writer.
        svc.execute(
            "INSERT INTO sessions (source, id) VALUES ($2, $1)",
            &[json!("id-out-of-order"), json!("Mic")],
        )
        .unwrap();
        let got = svc
            .select(
                "SELECT source FROM sessions WHERE id = $1",
                &[json!("id-out-of-order")],
            )
            .unwrap();
        assert_eq!(got[0]["source"], json!("Mic"));
    }

    /// F2: if the pre-swap checkpoint cannot fully fold the -wal (a second connection
    /// holds a read snapshot pinning frames), `close_for_swap` aborts cleanly — it
    /// does NOT drop the pool, leaves the DB untouched, and the service keeps working.
    #[cfg(feature = "sync")]
    #[test]
    fn close_for_swap_aborts_when_checkpoint_cannot_complete() {
        let (_dir, path) = temp_db();
        let svc = DbService::open(&path).unwrap();
        svc.execute("INSERT INTO sessions (id, source) VALUES ('a', 'Mic')", &[])
            .unwrap();

        // A separate connection with an open read transaction pins a WAL snapshot so a
        // TRUNCATE checkpoint cannot reset the -wal (busy / frames remain).
        let blocker = Connection::open(&path).unwrap();
        blocker
            .busy_timeout(std::time::Duration::from_millis(50))
            .unwrap();
        blocker.execute_batch("BEGIN").unwrap();
        let _pin: i64 = blocker
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
            .unwrap();
        // Advance the WAL past the blocker's snapshot so frames cannot be truncated.
        svc.execute("INSERT INTO sessions (id, source) VALUES ('b', 'Mic')", &[])
            .unwrap();

        let err = svc
            .close_for_swap()
            .expect_err("checkpoint must not complete with a pinned reader");
        assert!(
            err.to_string().contains("checkpoint incomplete"),
            "verbatim reason: {err}"
        );
        // Pool intact + gate lowered: the service still serves reads and writes.
        let rows = svc.select("SELECT id FROM sessions", &[]).unwrap();
        assert_eq!(rows.len(), 2, "live DB untouched, service still working");
        svc.execute("INSERT INTO sessions (id, source) VALUES ('c', 'Mic')", &[])
            .unwrap();

        blocker.execute_batch("ROLLBACK").ok();
        drop(blocker);
    }

    /// Post-swap re-entry: `reopen` rebuilds a working pool on the same file and
    /// clears the swap gate (queries fail-fast while the pool is closed).
    #[cfg(feature = "sync")]
    #[test]
    fn close_for_swap_then_reopen_restores_service() {
        let (_dir, svc) = service_with_schema();
        svc.execute("INSERT INTO sessions (id, source) VALUES ('a', 'Mic')", &[])
            .unwrap();
        svc.close_for_swap().unwrap();
        // Closed window: commands fail-fast with the retryable sentinel.
        let err = svc
            .select("SELECT 1", &[])
            .expect_err("closed pool must reject");
        assert!(err.to_string().contains("DB_SWAP_IN_PROGRESS"));
        svc.reopen().unwrap();
        let rows = svc.select("SELECT id FROM sessions", &[]).unwrap();
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn busy_classification_separates_contention_from_real_failures() {
        // The log level for a failed DB command follows its CLASS. A busy/locked failure is
        // transient and the frontend retries it (up to 8 lock retries in `db-backend.ts`), so
        // shouting WARN on every attempt buried the owner's log in noise for operations that
        // then succeeded. Everything the retry loop cannot fix keeps its WARN.
        let busy = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(5), // SQLITE_BUSY — "database is locked"
            Some("database is locked".into()),
        );
        let locked = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(6), // SQLITE_LOCKED — "database table is locked"
            Some("database table is locked".into()),
        );
        let constraint = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(19), // SQLITE_CONSTRAINT — a real, un-retryable failure
            Some("UNIQUE constraint failed".into()),
        );
        assert!(is_busy_error(&busy));
        assert!(is_busy_error(&locked));
        assert!(!is_busy_error(&constraint));
        assert!(!is_busy_error(&rusqlite::Error::QueryReturnedNoRows));
        // Both classes still reach the rolling log — only the level differs.
        log_db_failure("writer", "insert into t", &busy);
        log_db_failure("writer", "insert into t", &constraint);
    }

    /// A migration that fails is skipped, left unrecorded, and the ones after it still run.
    #[test]
    fn a_failed_migration_is_skipped() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let migration = |version, sql| yapstack_schema::Migration {
            version,
            description: "test",
            sql,
            kind: yapstack_schema::MigrationKind::Plain,
            schema_effects: &[],
        };
        let bad = migration(900, "CREATE TABLE extra (x); SELECT nothing FROM nowhere;");
        let good = migration(901, "CREATE TABLE extra (x);");
        assert_eq!(run_migrations_list(&conn, &[bad, good]).unwrap(), [901]);
        assert!(!yapstack_schema::recorded_versions(&conn)
            .unwrap()
            .contains(&900));
    }

    /// Lane status names the table of a `CreateSyncTable` that failed, until a run has nothing
    /// left to finish.
    #[cfg(feature = "sync")]
    #[test]
    fn a_failed_create_sync_table_is_reported_in_lane_status() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let refused = yapstack_schema::Migration {
            version: 990,
            description: "test: not a table added after cutover",
            sql: "CREATE TABLE IF NOT EXISTS sessions (id TEXT PRIMARY KEY)",
            kind: yapstack_schema::MigrationKind::CreateSyncTable { table: "sessions" },
            schema_effects: &[],
        };
        let failures = SyncTableSetupFailures::new();
        // Recorded as applied by its own presence check, unless the table is missing.
        conn.execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE sessions;")
            .unwrap();
        for _ in 0..2 {
            let applied = run_migrations_list_with(&conn, &[refused], &failures).unwrap();
            assert!(applied.is_empty());
            assert_eq!(failures.tables(), ["sessions"]);
        }
        run_migrations_list_with(&conn, &[], &failures).unwrap();
        assert!(failures.tables().is_empty());
    }

    #[test]
    fn the_service_renumbers_an_older_search_index_in_steps() {
        let (_dir, path) = temp_db();
        {
            let conn = open_managed(&path).unwrap();
            let before_v33: Vec<_> = yapstack_schema::migrations()
                .into_iter()
                .filter(|m| m.version < 33)
                .collect();
            run_migrations_list(conn.conn(), &before_v33).unwrap();
            conn.conn()
                .execute_batch(
                    "INSERT INTO sessions (id, title, source) VALUES ('s31', 'standup', 'Mic'); \
                     INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
                         chunk_duration_seconds) VALUES ('g1', 's31', 'Mic', 'still found', 0, 1);",
                )
                .unwrap();
        }
        let svc = DbService::open(&path).unwrap();
        let old = "SELECT count(*) AS n FROM segments_fts \
                   WHERE segments_fts MATCH 'found' AND rowid < 16777216";
        assert_eq!(svc.select(old, &[]).unwrap()[0]["n"], serde_json::json!(1));
        let mut steps = 0;
        while svc.renumber_search_step().unwrap() {
            steps += 1;
            assert!(steps < 100);
        }
        assert_eq!(svc.select(old, &[]).unwrap()[0]["n"], serde_json::json!(0));
        let all = "SELECT segment_id FROM segments_fts WHERE segments_fts MATCH 'found'";
        assert_eq!(svc.select(all, &[]).unwrap().len(), 1);
    }

    #[test]
    fn renumbering_and_saves_never_wait_for_each_other() {
        let (_dir, path) = temp_db();
        let svc = Arc::new(DbService::open(&path).unwrap());
        svc.execute("INSERT INTO sessions (id, source) VALUES ('s', 'Mic')", &[])
            .unwrap();
        let (done, all_done) = std::sync::mpsc::channel();
        for saver in 0..3 {
            let (svc, done) = (svc.clone(), done.clone());
            std::thread::spawn(move || {
                for i in 0..400 {
                    if saver == 0 {
                        svc.renumber_search_step().unwrap();
                    } else {
                        let title = json!(format!("{saver} {i}"));
                        svc.execute("UPDATE sessions SET title = ? WHERE id = 's'", &[title])
                            .unwrap();
                    }
                }
                done.send(()).unwrap();
            });
        }
        for _ in 0..3 {
            if all_done
                .recv_timeout(std::time::Duration::from_secs(60))
                .is_err()
            {
                // The write turn is process-wide, so a panic here would leave every other
                // test that writes waiting for ever.
                let message = b"renumbering and saves are waiting for each other\n";
                let _ = std::io::Write::write_all(&mut std::io::stderr(), message);
                std::process::abort();
            }
        }
    }
}
