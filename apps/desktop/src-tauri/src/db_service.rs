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

/// Repo-owned migration runner. Preserves continuity with tauri-plugin-sql's
/// sqlx bookkeeping: the plugin recorded each applied migration in the
/// `_sqlx_migrations` table. We ensure that table exists, treat every version
/// already recorded there as applied (regardless of checksum), and run only the
/// missing ones — so a user's existing DB (the owner's) NEVER re-runs an old
/// migration. Newly-applied migrations are recorded in the same table shape so
/// the bookkeeping stays coherent. A migration that fails on a divergent dev DB
/// is logged and skipped rather than aborting startup; on a fresh DB all succeed.
/// When the renderer's pre-v31 schema patches (or cutover) already created every
/// object the failed migration declares in
/// [`yapstack_schema::Migration::schema_effects`], it is recorded instead, so it isn't
/// retried and logged as an error on every boot.
///
/// Returns the list of versions applied by this call (empty when already
/// up-to-date).
///
/// ## Note for future migration authors (A3 CRR ownership)
/// After the enable-time cutover the live `yapstack.db` **is** the cr-sqlite CRR
/// database. A schema change to a synced table (see
/// [`yapstack_sync::schema::SYNC_TABLES`]) must NOT be a bare `ALTER TABLE`: that
/// desyncs the per-row clock/pks shadow tables cr-sqlite maintains. This runner
/// detects a CRR-prepared DB and automatically routes a **single-statement
/// `ALTER TABLE <sync_table> …`** migration through
/// [`yapstack_sync::schema::crsql_alter`] (`crsql_begin_alter`/`crsql_commit_alter`),
/// which rebuilds the shadow tables and backfills the new column at
/// `col_version=1`. What you must know:
///   * Keep a sync-table schema migration to ONE `ALTER TABLE` statement so the
///     auto-wrap applies; split multi-step changes across migration versions.
///   * An index on a sync table is a [`yapstack_schema::MigrationKind::SyncIndex`]
///     migration: only guarded `CREATE INDEX` (and re-created `DROP INDEX`)
///     statements, applied plainly (an index touches no rows or clocks); every
///     UNIQUE index is refused.
///     Any other `Plain` migration that names a sync table is refused, and one
///     touching only NON-sync tables is applied plainly.
///   * A new synced table is a [`yapstack_schema::MigrationKind::CreateSyncTable`]
///     migration: its guarded CREATE TABLE and indexes, converted to a CRR before it
///     is recorded. One the run can't finish is reported to
///     [`SyncTableSetupFailures::process`] for sync lane status.
///   * The app's own triggers on a sync table, and the local tables they fill, are a
///     [`yapstack_schema::MigrationKind::SyncTrigger`] migration, applied plainly and
///     refused if it did anything else.
///   * On a non-CRR DB (fresh install before cutover, or the `no-sync` build) every
///     migration is applied plainly, exactly as before.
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
    /// [`schema_effects_present`]). An entry whose check errors is kept.
    #[cfg(feature = "sync")]
    pub fn resolve_landed(&self, conn: &Connection) {
        self.lock()
            .retain(|m| !schema_effects_present(conn, &recordable_effects(m)).unwrap_or(false));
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
    conn.execute_batch(yapstack_schema::SQLX_MIGRATIONS_DDL)?;

    let applied: std::collections::HashSet<i64> = {
        let mut stmt = conn.prepare("SELECT version FROM _sqlx_migrations")?;
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };

    let mut newly_applied = Vec::new();
    for m in migrations {
        if applied.contains(&m.version) {
            continue;
        }
        match apply_migration(conn, m) {
            Ok(()) => newly_applied.push(m.version),
            Err(e) => {
                if record_if_schema_present(conn, m) {
                    tracing::info!(
                        "migration v{} ({}) could not apply ({e}), but every object it \
                         creates is already present; recorded it as applied",
                        m.version,
                        m.description
                    );
                } else {
                    tracing::error!(
                        "migration v{} ({}) failed; skipping: {e}",
                        m.version,
                        m.description
                    );
                    if created_sync_table(m).is_some() {
                        failures.add(*m);
                    }
                }
            }
        }
    }
    Ok(newly_applied)
}

/// For a migration that couldn't apply: record it when everything it creates
/// ([`recordable_effects`]) is present already (put there out of band), so it isn't
/// retried and failed on every boot. False when it declares none, any is missing, or
/// the probe or bookkeeping insert errors, leaving the migration unrecorded.
fn record_if_schema_present(conn: &Connection, m: &yapstack_schema::Migration) -> bool {
    let effects = recordable_effects(m);
    !effects.is_empty()
        && schema_effects_present(conn, &effects).unwrap_or(false)
        && record_migration(conn, m, 0).is_ok()
}

/// The objects whose presence lets a failed `m` be recorded: its declared
/// [`yapstack_schema::Migration::schema_effects`], or for a `CreateSyncTable` its table and every
/// index its SQL creates. On a CRR DB the table must also be a CRR with current triggers
/// ([`schema_effects_present`]), so a table the migration created but couldn't convert
/// keeps it pending.
fn recordable_effects(m: &yapstack_schema::Migration) -> Vec<yapstack_schema::SchemaObject> {
    use yapstack_schema::SchemaObject;
    let yapstack_schema::MigrationKind::CreateSyncTable { table } = m.kind else {
        return m.schema_effects.to_vec();
    };
    let indexes = sql_statements(m.sql)
        .filter_map(parse_index_stmt)
        .filter_map(|s| match s {
            IndexStmt::Create { name, .. } => Some(SchemaObject::Index(name)),
            IndexStmt::Drop { .. } => None,
        });
    std::iter::once(SchemaObject::Table(table))
        .chain(indexes)
        .collect()
}

/// True when every declared object exists by name in `conn`.
///
/// On a CRR-prepared DB, a synced table (or the table of a declared column) must
/// also be a CRR whose crsql triggers match its current columns: a plain table
/// there doesn't sync, and a column added by a bare ALTER leaves the update trigger
/// on the old column list until the boot heal rebuilds it, after which a later
/// boot records the migration. A build without sync can't check the triggers, so
/// it never records on a CRR DB.
fn schema_effects_present(
    conn: &Connection,
    effects: &[yapstack_schema::SchemaObject],
) -> rusqlite::Result<bool> {
    use yapstack_schema::SchemaObject;
    // Plain sqlite_master probes rather than yapstack_sync::schema's `table_exists` /
    // `is_crr` / `column_exists`: those exist only with the `sync` feature and
    // return SyncError, and this runs in every build.
    let named = |ty: &str, name: &str| -> rusqlite::Result<bool> {
        conn.prepare("SELECT 1 FROM sqlite_master WHERE type = ?1 AND name = ?2")?
            .exists([ty, name])
    };
    let crr_prepared = named("table", "sessions__crsql_clock")?;
    for effect in effects {
        let (present, table) = match *effect {
            SchemaObject::Table(t) => (named("table", t)?, Some(t)),
            SchemaObject::Column(t, c) => (
                conn.prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?
                    .exists([t, c])?,
                Some(t),
            ),
            SchemaObject::Index(i) => (named("index", i)?, None),
            SchemaObject::Trigger(t) => (named("trigger", t)?, None),
            SchemaObject::VirtualTable(t) => (named("table", t)?, Some(t)),
        };
        if !present {
            return Ok(false);
        }
        let Some(t) = table.filter(|t| crr_prepared && names_sync_table(t)) else {
            continue;
        };
        #[cfg(feature = "sync")]
        if !named("table", &format!("{t}__crsql_clock"))?
            || yapstack_sync::schema::crr_triggers_are_stale(conn, t).unwrap_or(true)
        {
            return Ok(false);
        }
        #[cfg(not(feature = "sync"))]
        {
            let _ = t;
            return Ok(false);
        }
    }
    Ok(true)
}

/// Insert the sqlx-compatible bookkeeping row for an applied migration. Empty
/// checksum: the runner never validates it (sqlx is gone) and dev DBs have
/// divergent history we must not re-check.
fn record_migration(
    conn: &Connection,
    m: &yapstack_schema::Migration,
    elapsed_nanos: i64,
) -> rusqlite::Result<()> {
    let checksum: Vec<u8> = Vec::new();
    conn.execute(
        "INSERT INTO _sqlx_migrations
           (version, description, success, checksum, execution_time)
         VALUES (?, ?, 1, ?, ?)",
        rusqlite::params![m.version, m.description, checksum, elapsed_nanos],
    )?;
    Ok(())
}

/// Apply one migration and record its bookkeeping. On a CRR-prepared DB a single
/// `ALTER TABLE <sync_table>` is routed through cr-sqlite's alter-wrapping; every
/// other migration is applied plainly in a transaction with its bookkeeping row.
fn apply_migration(conn: &Connection, m: &yapstack_schema::Migration) -> rusqlite::Result<()> {
    let start = std::time::Instant::now();

    if m.kind == yapstack_schema::MigrationKind::SyncIndex {
        // Validated the same way on CRR and non-CRR DBs, so a fresh DB can never
        // gain an index that cutover would then drop (I-NT2).
        validate_sync_index_migration(conn, m)?;
    }

    if let yapstack_schema::MigrationKind::CreateSyncTable { table } = m.kind {
        // Validated the same way on every DB, so a never-synced DB can't gain a table a
        // CRR DB would refuse. Not CRR-prepared, it is applied plainly below and cutover
        // converts the table.
        let stmts = validate_create_sync_table_migration(conn, m, table)?;
        #[cfg(feature = "sync")]
        if yapstack_sync::schema::is_crr(conn, "sessions").map_err(sync_to_rusqlite)? {
            return apply_create_sync_table_on_crr(conn, m, table, &stmts, start);
        }
        #[cfg(not(feature = "sync"))]
        let _ = stmts;
    }

    #[cfg(feature = "sync")]
    if m.kind == yapstack_schema::MigrationKind::Plain {
        // On a CRR-prepared DB, sync-table schema changes MUST route through
        // cr-sqlite's alter wrapping or they silently desync the clock/pks shadow
        // tables. Enforce this (F3), don't merely document it.
        if yapstack_sync::schema::is_crr(conn, "sessions").map_err(sync_to_rusqlite)? {
            match parse_single_alter_table(m.sql) {
                // A clean single `ALTER TABLE <sync_table>`: wrap in
                // crsql_begin_alter/crsql_commit_alter so the clock/pks shadow tables are
                // rebuilt and the new column backfills at col_version=1. crsql_alter runs
                // its own transaction, so the bookkeeping row is recorded immediately
                // after (autocommit). The only non-atomic window — the alter commits but
                // the (local, single-row) bookkeeping insert fails — is vanishingly
                // unlikely; on a re-run the ALTER would fail loudly (duplicate column)
                // rather than corrupt, and the column is already present.
                Some(table) if yapstack_sync::schema::SYNC_TABLES.contains(&table.as_str()) => {
                    yapstack_sync::schema::crsql_alter(conn, &table, m.sql)
                        .map_err(sync_to_rusqlite)?;
                    return record_migration(conn, m, start.elapsed().as_nanos() as i64);
                }
                // NOT a clean wrapped single ALTER. If it nonetheless references a sync
                // table (bare ALTER, multi-statement batch, DROP, etc.), applying it
                // plainly would corrupt cr-sqlite's shadow tables — FAIL LOUDLY.
                _ => {
                    if let Some(t) = mentions_sync_table(m.sql) {
                        return Err(crr_unsafe_migration_err(m, &t));
                    }
                }
            }
        }
    }

    conn.execute_batch("BEGIN;")?;
    let res = if m.kind == yapstack_schema::MigrationKind::SyncTrigger {
        apply_sync_trigger_sql(conn, m)
    } else {
        conn.execute_batch(m.sql)
    }
    .and_then(|()| record_migration(conn, m, start.elapsed().as_nanos() as i64));
    match res {
        Ok(()) => conn.execute_batch("COMMIT;"),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(e)
        }
    }
}

/// Run a [`yapstack_schema::MigrationKind::SyncTrigger`] migration inside the caller's
/// transaction, and refuse it (the caller rolls back) when it did more than its kind may:
/// wrote a row, changed anything on a synced table except the app's own triggers, or left a
/// trigger whose body names a synced table. The effect is checked rather than the SQL,
/// because a trigger's body holds statements of its own. The same on every DB, so a
/// never-synced one can't take what a CRR one would refuse.
fn apply_sync_trigger_sql(
    conn: &Connection,
    m: &yapstack_schema::Migration,
) -> rusqlite::Result<()> {
    let rows_before = conn.total_changes();
    let schema_before = sync_table_schema(conn)?;
    let triggers_before = app_triggers(conn)?;
    conn.execute_batch(m.sql)?;
    if conn.total_changes() != rows_before {
        return Err(migration_refusal(m, "it writes rows"));
    }
    if sync_table_schema(conn)? != schema_before {
        return Err(migration_refusal(
            m,
            "it changes a synced table beyond the app's own triggers",
        ));
    }
    for (name, sql) in app_triggers(conn)? {
        if triggers_before.get(&name) == Some(&sql) {
            continue;
        }
        if let Some(table) = trigger_body_names_sync_table(&sql) {
            return Err(migration_refusal(
                m,
                &format!("trigger `{name}` names the synced table `{table}` in its body"),
            ));
        }
    }
    Ok(())
}

/// Every trigger but cr-sqlite's, with its SQL.
fn app_triggers(conn: &Connection) -> rusqlite::Result<std::collections::HashMap<String, String>> {
    conn.prepare(
        "SELECT name, sql FROM sqlite_master \
         WHERE type = 'trigger' AND name NOT LIKE '%\\_\\_crsql\\_%' ESCAPE '\\'",
    )?
    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect()
}

/// The synced table a trigger's body reads or writes, if any. A trigger that writes one
/// would make every device publish its own copy of a change, and cutover can't rename a
/// table that a trigger's body names.
fn trigger_body_names_sync_table(sql: &str) -> Option<String> {
    #[cfg(feature = "sync")]
    {
        let upper = sql.to_ascii_uppercase();
        let begin = upper.match_indices("BEGIN").map(|(i, _)| i).find(|&i| {
            let around =
                |c: Option<char>| c.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
            around(upper[..i].chars().next_back()) && around(upper[i + 5..].chars().next())
        })?;
        mentions_sync_table(&sql[begin..])
    }
    #[cfg(not(feature = "sync"))]
    {
        let _ = sql;
        None
    }
}

/// The SQL of every table, index and cr-sqlite trigger of the synced tables. A build
/// without sync doesn't know which tables those are, nor has any CRR to protect.
fn sync_table_schema(conn: &Connection) -> rusqlite::Result<Vec<(String, Option<String>)>> {
    #[cfg(feature = "sync")]
    {
        conn.prepare(
            "SELECT name, sql, tbl_name FROM sqlite_master \
             WHERE type <> 'trigger' OR name LIKE '%\\_\\_crsql\\_%' ESCAPE '\\' ORDER BY name",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))?
        .filter(|row| !matches!(row, Ok((_, _, table)) if !names_sync_table(table)))
        .map(|row| row.map(|(name, sql, _)| (name, sql)))
        .collect()
    }
    #[cfg(not(feature = "sync"))]
    {
        let _ = conn;
        Ok(Vec::new())
    }
}

/// Apply a validated `CreateSyncTable` migration on a CRR DB: the CREATE, then the
/// conversion ([`yapstack_sync::schema::ensure_crr`], which puts `foreign_keys` back as
/// it found it), then the indexes and the bookkeeping row in one transaction. The
/// migration is recorded last and every step is idempotent, so a run cut short anywhere
/// leaves it unrecorded and the next run finishes it.
#[cfg(feature = "sync")]
fn apply_create_sync_table_on_crr(
    conn: &Connection,
    m: &yapstack_schema::Migration,
    table: &str,
    stmts: &[&str],
    start: std::time::Instant,
) -> rusqlite::Result<()> {
    let Some((create, indexes)) = stmts.split_first() else {
        return Err(migration_refusal(m, "no CREATE TABLE statement"));
    };
    conn.execute_batch(create)?;
    yapstack_sync::schema::ensure_crr(conn, table).map_err(sync_to_rusqlite)?;
    conn.execute_batch("BEGIN;")?;
    let res = indexes
        .iter()
        .try_for_each(|i| conn.execute_batch(i))
        .and_then(|()| record_migration(conn, m, start.elapsed().as_nanos() as i64));
    match res {
        Ok(()) => conn.execute_batch("COMMIT;"),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(e)
        }
    }
}

/// The loud error for a SyncIndex or CreateSyncTable migration that breaks its kind's
/// rules.
fn migration_refusal(m: &yapstack_schema::Migration, why: &str) -> rusqlite::Error {
    let kind = match m.kind {
        yapstack_schema::MigrationKind::Plain => "Plain",
        yapstack_schema::MigrationKind::SyncIndex => "SyncIndex",
        yapstack_schema::MigrationKind::CreateSyncTable { .. } => "CreateSyncTable",
        yapstack_schema::MigrationKind::SyncTrigger => "SyncTrigger",
    };
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(format!(
            "{kind} migration v{} ({}): {why}. Refusing to apply.",
            m.version, m.description
        )),
    )
}

/// The non-empty, trimmed `;`-separated statements of `sql`. Only a split: callers that
/// check statement by statement refuse what could hide one first ([`checked_statements`]).
fn sql_statements(sql: &str) -> impl Iterator<Item = &str> {
    sql.split(';').map(str::trim).filter(|s| !s.is_empty())
}

/// The statements of a migration that is checked statement by statement. SQL comments
/// are refused outright, so no statement can hide from the check, and so is a `;` inside
/// quotes, which the split would cut a statement at.
fn checked_statements(m: &yapstack_schema::Migration) -> rusqlite::Result<Vec<&'static str>> {
    if m.sql.contains("--") || m.sql.contains("/*") {
        return Err(migration_refusal(m, "SQL comments are not allowed"));
    }
    let mut close: Option<char> = None;
    for c in m.sql.chars() {
        match close {
            Some(q) if c == q => close = None,
            Some(_) if c == ';' => {
                return Err(migration_refusal(
                    m,
                    "a `;` inside quotes (statements are split on `;`)",
                ));
            }
            Some(_) => {}
            None => {
                close = match c {
                    '\'' | '"' | '`' => Some(c),
                    '[' => Some(']'),
                    _ => None,
                }
            }
        }
    }
    Ok(sql_statements(m.sql).collect())
}

/// Check a [`yapstack_schema::MigrationKind::SyncIndex`] migration before it runs (ADR
/// 0006 §1). It restricts rather than parses. Each statement must be one of:
///   * `CREATE INDEX IF NOT EXISTS <name> ON <table>(…) [WHERE …]`;
///   * `DROP INDEX IF EXISTS <name>`, only when a later statement of the same
///     migration re-creates `<name>` (the way to replace an index whose shape
///     changed, since `IF NOT EXISTS` matches on the name alone).
///
/// `<table>` is a bare sync-table name; the rest is [`validate_index_statements`].
fn validate_sync_index_migration(
    conn: &Connection,
    m: &yapstack_schema::Migration,
) -> rusqlite::Result<()> {
    let stmts = checked_statements(m)?;
    validate_index_statements(conn, m, &stmts, |table| {
        if names_sync_table(table) {
            Ok(())
        } else {
            Err(format!("`{table}` is not a sync table"))
        }
    })
}

/// Check a [`yapstack_schema::MigrationKind::CreateSyncTable`] migration of `table` before it
/// runs (ADR 0006 §1), returning its statements. Like [`validate_sync_index_migration`]
/// it restricts rather than parses:
///   * `table` is a sync table added after cutover ([`creatable_sync_table`]);
///   * the first statement is `CREATE TABLE IF NOT EXISTS <table>(…)` with `<table>`
///     bare (no quotes, no schema prefix), so it creates exactly that table;
///   * it has no `UNIQUE`: the CRR rebuild strips every non-PK UNIQUE, so a never-synced
///     DB would enforce what a synced one doesn't, and uniqueness on a synced table is
///     app-layer (`uniqueness`). A string that merely contains the word is refused too;
///   * every later statement is a `CREATE INDEX IF NOT EXISTS … ON <table>(…)` (or a
///     re-created `DROP INDEX`), checked as [`validate_index_statements`] does.
fn validate_create_sync_table_migration(
    conn: &Connection,
    m: &yapstack_schema::Migration,
    table: &str,
) -> rusqlite::Result<Vec<&'static str>> {
    if !creatable_sync_table(table) {
        return Err(migration_refusal(
            m,
            &format!("`{table}` is not a sync table added after cutover"),
        ));
    }
    let stmts = checked_statements(m)?;
    let Some((create, rest)) = stmts.split_first() else {
        return Err(migration_refusal(m, "no CREATE TABLE statement"));
    };
    let head: Vec<&str> = create
        .find('(')
        .map(|open| create[..open].split_whitespace().collect())
        .unwrap_or_default();
    let keywords = ["CREATE", "TABLE", "IF", "NOT", "EXISTS"];
    let creates_table = head.len() == keywords.len() + 1
        && head
            .iter()
            .zip(keywords)
            .all(|(w, k)| w.eq_ignore_ascii_case(k))
        && head[keywords.len()] == table
        && is_bare_ident(table);
    if !creates_table {
        return Err(migration_refusal(
            m,
            &format!(
                "the first statement is not `CREATE TABLE IF NOT EXISTS {table}(…)`: {}",
                sql_preview(create)
            ),
        ));
    }
    let unique = stmts.iter().any(|s| {
        s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|w| w.eq_ignore_ascii_case("UNIQUE"))
    });
    if unique {
        return Err(migration_refusal(
            m,
            &format!(
                "UNIQUE in a synced table: the CRR rebuild drops it, so `{table}` would \
                 enforce it only until cutover (enforce it in the app layer)"
            ),
        ));
    }
    validate_index_statements(conn, m, rest, |t| {
        if t == table {
            Ok(())
        } else {
            Err(format!("an index on `{t}`, not on `{table}`"))
        }
    })?;
    Ok(stmts)
}

/// Check guarded index statements (see [`validate_sync_index_migration`]) whose
/// `CREATE`s name a table `on_table` accepts.
///
/// `<name>` is a bare `idx_[a-z0-9_]+` identifier, never a cr-sqlite internal
/// (`__crsql`), and `<table>` is bare too. No quotes, no schema prefix, so what is
/// checked is exactly what SQLite resolves. A DROP target must be absent or a declared,
/// non-UNIQUE index on the same table its re-create names, so a DROP can never remove a
/// constraint's autoindex, a UNIQUE index or another table's index. A CREATE's name must
/// be absent or already an index on the table it names, so `IF NOT EXISTS` can't turn it
/// into a no-op because another table holds the name.
///
/// Every declared UNIQUE index is refused, even one over exactly the PK: the
/// vendored cr-sqlite rejects any unique index whose origin isn't `pk`
/// (`vendor/cr-sqlite/core/rs/core/src/tableinfo.rs`), which would break later
/// wrapped ALTERs and trigger heal, and cutover drops UNIQUE indexes anyway.
/// Uniqueness on a synced table is app-layer (`uniqueness`).
fn validate_index_statements(
    conn: &Connection,
    m: &yapstack_schema::Migration,
    statements: &[&str],
    on_table: impl Fn(&str) -> Result<(), String>,
) -> rusqlite::Result<()> {
    let refuse = |why: String| migration_refusal(m, &why);
    let mut stmts = Vec::new();
    for stmt in statements {
        let parsed = parse_index_stmt(stmt).ok_or_else(|| {
            refuse(format!(
                "not a `CREATE INDEX IF NOT EXISTS idx_… ON <sync_table>(…)` or a re-created \
                 `DROP INDEX IF EXISTS idx_…` statement: {}",
                sql_preview(stmt)
            ))
        })?;
        match &parsed {
            IndexStmt::Create {
                unique: true,
                table,
                ..
            } => {
                return Err(refuse(format!(
                    "UNIQUE index on `{table}`: cr-sqlite refuses any UNIQUE index a \
                     CRR table doesn't get from its PRIMARY KEY (enforce it in the app layer)"
                )));
            }
            IndexStmt::Create { table, .. } => on_table(table).map_err(refuse)?,
            IndexStmt::Drop { .. } => {}
        }
        stmts.push(parsed);
    }
    for (i, st) in stmts.iter().enumerate() {
        let IndexStmt::Drop { name } = st else {
            continue;
        };
        let Some(table) = stmts[i + 1..].iter().find_map(|later| match later {
            IndexStmt::Create { name: n, table, .. } if n == name => Some(table),
            _ => None,
        }) else {
            return Err(refuse(format!(
                "`DROP INDEX IF EXISTS {name}` is not followed by a CREATE of the same index"
            )));
        };
        let target: Option<(String, String, bool, i64)> = conn
            .query_row(
                "SELECT m.type, m.tbl_name, m.sql IS NOT NULL, \
                        coalesce((SELECT il.\"unique\" FROM pragma_index_list(m.tbl_name) il \
                                  WHERE il.name = m.name), 1) \
                 FROM sqlite_master m WHERE m.name = ?1",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        if let Some((ty, tbl, declared, unique)) = target {
            if ty != "index" || tbl != *table || !declared || unique != 0 {
                return Err(refuse(format!(
                    "`DROP INDEX IF EXISTS {name}` targets a {} on `{tbl}`; only a declared, \
                     non-UNIQUE index on `{table}` (the table its re-create names) may be dropped",
                    if ty != "index" {
                        ty.as_str()
                    } else if !declared {
                        "constraint's autoindex"
                    } else if unique != 0 {
                        "UNIQUE index"
                    } else {
                        "index"
                    }
                )));
            }
        }
    }
    // After the DROP checks, so a re-created index's DROP is judged first. `IF NOT
    // EXISTS` matches on the name alone, so a same-named object on another table would
    // make a CREATE a silent no-op.
    for st in &stmts {
        let IndexStmt::Create { name, table, .. } = st else {
            continue;
        };
        let owner: Option<(String, String)> = conn
            .query_row(
                "SELECT type, tbl_name FROM sqlite_master WHERE name = ?1",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        if let Some((ty, tbl)) = owner.filter(|(ty, tbl)| ty != "index" || tbl != table) {
            return Err(refuse(format!(
                "`{name}` already names a {ty} on `{tbl}`, so `CREATE INDEX IF NOT EXISTS \
                 {name} ON {table}` would create nothing"
            )));
        }
    }
    Ok(())
}

/// Whether `table` is a CRR sync table. A build without sync can't tell, and has no
/// CRR tables for the distinction to protect, so it accepts any bare table name.
fn names_sync_table(table: &str) -> bool {
    #[cfg(feature = "sync")]
    return yapstack_sync::schema::SYNC_TABLES.contains(&table);
    #[cfg(not(feature = "sync"))]
    {
        let _ = table;
        true
    }
}

/// Whether a `CreateSyncTable` migration may create `table`: a `SYNC_TABLES` entry after
/// the cutover set, so it is gated at a level above 0. A build without sync can't tell and
/// accepts any name, as [`names_sync_table`] does. Tests may also create `shares`: no table
/// has been added since cutover, so they drop that leaf table and re-create it instead.
fn creatable_sync_table(table: &str) -> bool {
    #[cfg(all(feature = "sync", test))]
    if table == "shares" {
        return true;
    }
    #[cfg(feature = "sync")]
    return yapstack_sync::schema::SYNC_TABLES[yapstack_sync::schema::CUTOVER_SYNC_TABLE_COUNT..]
        .contains(&table);
    #[cfg(not(feature = "sync"))]
    {
        let _ = table;
        true
    }
}

/// One guarded index statement (see [`validate_index_statements`]), borrowing its names
/// from the statement.
enum IndexStmt<'a> {
    Create {
        unique: bool,
        name: &'a str,
        table: &'a str,
    },
    Drop {
        name: &'a str,
    },
}

/// A bare lower-case identifier (`[a-z_][a-z0-9_]*`): no quotes, no schema prefix.
fn is_bare_ident(t: &str) -> bool {
    t.bytes()
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b == b'_')
        && t.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A name a SyncIndex migration may create or drop: bare `idx_[a-z0-9_]+`, never a
/// cr-sqlite internal.
fn is_sync_index_name(t: &str) -> bool {
    t.len() > 4 && t.starts_with("idx_") && is_bare_ident(t) && !t.contains("__crsql")
}

/// Parse a `CREATE [UNIQUE] INDEX IF NOT EXISTS <name> ON <table>(…) [WHERE …]` or a
/// `DROP INDEX IF EXISTS <name>` statement with bare names (see
/// [`validate_index_statements`]), or `None` for anything else (including a
/// guard-less `CREATE INDEX`, which fails on a DB that already has the index).
fn parse_index_stmt(stmt: &str) -> Option<IndexStmt<'_>> {
    let words: Vec<&str> = stmt.split_whitespace().collect();
    let is = |ws: &[&str], i: usize, w: &str| ws.get(i).is_some_and(|t| t.eq_ignore_ascii_case(w));
    if is(&words, 0, "DROP") {
        let ok = words.len() == 5
            && is(&words, 1, "INDEX")
            && is(&words, 2, "IF")
            && is(&words, 3, "EXISTS")
            && is_sync_index_name(words[4]);
        return ok.then(|| IndexStmt::Drop { name: words[4] });
    }
    let open = stmt.find('(')?;
    let head: Vec<&str> = stmt[..open].split_whitespace().collect();
    let unique = is(&head, 1, "UNIQUE");
    let o = usize::from(unique);
    if !(is(&head, 0, "CREATE")
        && is(&head, 1 + o, "INDEX")
        && is(&head, 2 + o, "IF")
        && is(&head, 3 + o, "NOT")
        && is(&head, 4 + o, "EXISTS")
        && is(&head, 6 + o, "ON")
        && head.len() == 8 + o)
    {
        return None;
    }
    let (name, table) = (head[5 + o], head[7 + o]);
    if !is_sync_index_name(name) || !is_bare_ident(table) {
        return None;
    }
    // The key list ends at the paren matching `open`; after it only a partial-index
    // WHERE clause may follow.
    let mut depth = 0usize;
    let close = stmt
        .char_indices()
        .skip_while(|(i, _)| *i < open)
        .find_map(|(i, c)| {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
            None
        })?;
    let rest = stmt[close + 1..].trim_start();
    let where_ok = rest.is_empty()
        || rest
            .split_whitespace()
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("WHERE"));
    if !where_ok || close == open + 1 {
        return None;
    }
    Some(IndexStmt::Create {
        unique,
        name,
        table,
    })
}

/// If `sql` references any CRR sync table as a whole identifier token, return the
/// first such table. Conservative word-boundary scan (F3): the SQL is tokenized on
/// non-identifier characters, so `sessions` matches but `my_sessions_backup` does
/// not. A comment or string literal that merely mentions a table name is a tolerable
/// false positive (it fails a migration loudly); silent clock corruption is not.
#[cfg(feature = "sync")]
fn mentions_sync_table(sql: &str) -> Option<String> {
    let tokens: std::collections::HashSet<String> = sql
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_lowercase())
        .collect();
    yapstack_sync::schema::SYNC_TABLES
        .iter()
        .find(|t| tokens.contains(&t.to_ascii_lowercase()))
        .map(|t| (*t).to_string())
}

/// The loud error for an unsafe sync-table migration on a CRR DB (F3): names the
/// offending migration, the table, and the one-ALTER-per-version rule.
#[cfg(feature = "sync")]
fn crr_unsafe_migration_err(m: &yapstack_schema::Migration, table: &str) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(format!(
            "migration v{} ({}) references CRR sync table `{table}` on a cr-sqlite database \
             but is not a single wrapped `ALTER TABLE {table} …` statement. Applying it \
             plainly would desync cr-sqlite's clock/pks shadow tables and corrupt sync. Rule: \
             a sync-table schema change must be exactly ONE `ALTER TABLE <sync_table> …` per \
             migration version (auto-routed through crsql_begin_alter/commit_alter); split \
             multi-step changes across versions. Refusing to apply.",
            m.version, m.description
        )),
    )
}

/// Extract the table name from a single `ALTER TABLE <name> …` statement, or
/// `None` if `sql` is not exactly one ALTER TABLE statement.
#[cfg(feature = "sync")]
fn parse_single_alter_table(sql: &str) -> Option<String> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.contains(';') {
        return None; // multi-statement batch: apply plainly
    }
    let mut it = trimmed.split_whitespace();
    if !it.next()?.eq_ignore_ascii_case("ALTER") {
        return None;
    }
    if !it.next()?.eq_ignore_ascii_case("TABLE") {
        return None;
    }
    let name = it
        .next()?
        .trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']' || c == '\'');
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Convert a `yapstack_sync::SyncError` into a `rusqlite::Error` so the CRR-wrapped
/// migration path fits the runner's `rusqlite::Result`.
#[cfg(feature = "sync")]
fn sync_to_rusqlite(e: yapstack_sync::SyncError) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(e.to_string()),
    )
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

/// How many characters of statement text a failure log line carries.
/// Enough for the verb + target table (`UPDATE segments SET deleted_at = …`),
/// which is all a bug hunt needs to identify the failing call site.
const SQL_LOG_PREVIEW_CHARS: usize = 40;

/// Whitespace-collapsed leading slice of a statement, for failure logs.
///
/// **SQL TEXT ONLY.** Bound parameter values are NEVER logged: they carry user
/// content (transcript text, note titles, folder names) and the subscriber's PII
/// contract forbids it (see `logging.rs`). Every statement this backend serves is
/// a literal in `db.ts` with `$N` placeholders, so the text itself is static.
fn sql_preview(sql: &str) -> String {
    // Collapse runs of whitespace, stopping one word PAST the budget so the
    // truncation marker below is only added when there really was more. Bounded
    // by the budget, so this stays O(budget) rather than O(statement).
    let mut collapsed = String::with_capacity(SQL_LOG_PREVIEW_CHARS + 8);
    for word in sql.split_whitespace() {
        if collapsed.chars().count() > SQL_LOG_PREVIEW_CHARS {
            break;
        }
        if !collapsed.is_empty() {
            collapsed.push(' ');
        }
        collapsed.push_str(word);
    }
    if let Some((cut, _)) = collapsed.char_indices().nth(SQL_LOG_PREVIEW_CHARS) {
        collapsed.truncate(cut);
        collapsed.push('…');
    }
    collapsed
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

    /// Every migration version in list order. Read from the list rather than
    /// hardcoded so adding a migration needs no test edit.
    fn all_versions() -> Vec<i64> {
        yapstack_schema::migrations()
            .iter()
            .map(|m| m.version)
            .collect()
    }

    /// What a pre-v31 DB applies on upgrade: every later migration, with v31
    /// recorded instead of applied when the column is already there.
    fn versions_from_31(column_present: bool) -> Vec<i64> {
        all_versions()
            .into_iter()
            .filter(|&v| v > 31 || (v == 31 && !column_present))
            .collect()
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
    fn migrations_apply_all_on_fresh_db() {
        let (_dir, path) = temp_db();
        let conn = Connection::open(&path).unwrap();
        let applied = run_migrations(&conn).unwrap();
        assert_eq!(applied, all_versions());
        // Bookkeeping recorded.
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM _sqlx_migrations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, all_versions().len() as i64);
        // Core tables exist.
        for t in ["sessions", "segments", "notes", "chat_messages", "tags"] {
            let exists: bool = conn
                .query_row(
                    "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?",
                    [t],
                    |_| Ok(()),
                )
                .is_ok();
            assert!(exists, "table {t} should exist after migration");
        }
    }

    #[test]
    fn migrations_are_idempotent_second_run_is_noop() {
        let (_dir, path) = temp_db();
        let conn = Connection::open(&path).unwrap();
        run_migrations(&conn).unwrap();
        let applied2 = run_migrations(&conn).unwrap();
        assert!(applied2.is_empty(), "second run must apply nothing");
    }

    #[test]
    fn migrations_respect_existing_sqlx_bookkeeping() {
        // Simulate a DB migrated by the OLD tauri-plugin-sql path: the sqlx
        // bookkeeping table records every version as applied, but we do NOT
        // create the actual tables. The runner must SKIP all of them (respecting
        // recorded state), proving a user's DB never re-runs old migrations.
        let (_dir, path) = temp_db();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE _sqlx_migrations (
                version BIGINT PRIMARY KEY,
                description TEXT NOT NULL,
                installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                success BOOLEAN NOT NULL,
                checksum BLOB NOT NULL,
                execution_time BIGINT NOT NULL
            );",
        )
        .unwrap();
        for v in all_versions() {
            conn.execute(
                "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 VALUES (?, 'preexisting', 1, x'', 0)",
                [v],
            )
            .unwrap();
        }
        let applied = run_migrations(&conn).unwrap();
        assert!(applied.is_empty(), "recorded versions must not re-run");
        // Proof it truly skipped: sessions table was never created.
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='sessions'",
                [],
                |_| Ok(()),
            )
            .is_ok();
        assert!(!exists, "skipped migrations must not have created tables");
    }

    #[test]
    fn migrations_apply_only_missing_versions() {
        let (_dir, path) = temp_db();
        let conn = Connection::open(&path).unwrap();
        // First run applies everything.
        run_migrations(&conn).unwrap();
        // Delete the record for v15 to simulate a partially-migrated DB; the
        // table stays (v15 is idempotent) so re-applying is safe.
        conn.execute("DELETE FROM _sqlx_migrations WHERE version = 15", [])
            .unwrap();
        let applied = run_migrations(&conn).unwrap();
        assert_eq!(applied, vec![15], "only the missing version re-runs");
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

    /// A3 migration ownership: on a CRR-prepared DB, a single `ALTER TABLE
    /// <sync_table>` migration is routed through cr-sqlite's begin/commit_alter, so
    /// the alter succeeds, is recorded, AND the CRR clock shadow table survives (a
    /// bare ALTER would desync it). A non-sync-table migration is applied plainly.
    #[cfg(feature = "sync")]
    #[test]
    fn crr_prepared_alter_on_sync_table_routes_through_crsql_alter() {
        let (_dir, path) = temp_db();
        // Fresh CRR-capable connection; apply the real schema, then CRRify it.
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        run_migrations(conn).unwrap();
        // Mirror the frontend db.ts out-of-band ALTERs (the columns rebuild_body
        // expects), skipping any already present in the migrated schema.
        for (table, col, coldef) in yapstack_sync::schema::OUT_OF_BAND_ALTERS {
            if !yapstack_sync::schema::column_exists(conn, table, col).unwrap() {
                conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {coldef};"))
                    .unwrap();
            }
        }
        yapstack_sync::schema::crr_migrate(conn).unwrap();
        assert!(yapstack_sync::schema::is_crr(conn, "segments").unwrap());

        // A synthetic v900 migration: a single ALTER on a synced table.
        let alter = yapstack_schema::Migration {
            version: 900,
            description: "test: add column to a CRR sync table",
            sql: "ALTER TABLE segments ADD COLUMN a3_test_col TEXT",
            kind: yapstack_schema::MigrationKind::Plain,
            schema_effects: &[],
        };
        // A synthetic v901 migration: touches a NON-sync table (applied plainly).
        let plain = yapstack_schema::Migration {
            version: 901,
            description: "test: create a local (non-sync) table",
            sql: "CREATE TABLE a3_local (id TEXT PRIMARY KEY)",
            kind: yapstack_schema::MigrationKind::Plain,
            schema_effects: &[],
        };
        let applied = run_migrations_list(conn, &[alter, plain]).unwrap();
        assert_eq!(applied, vec![900, 901]);

        // The column landed and the CRR clock shadow table still exists (proof the
        // ALTER went through crsql_alter, not a bare ALTER that would drop the clock).
        assert!(yapstack_sync::schema::column_exists(conn, "segments", "a3_test_col").unwrap());
        assert!(
            yapstack_sync::schema::is_crr(conn, "segments").unwrap(),
            "CRR clock must survive the wrapped ALTER"
        );
        // A write to the altered CRR table still captures to crsql_changes.
        conn.execute(
            "INSERT INTO segments (id, session_id, a3_test_col) VALUES ('x', 's', 'v')",
            [],
        )
        .unwrap();
        let changes: i64 = conn
            .query_row("SELECT count(*) FROM crsql_changes", [], |r| r.get(0))
            .unwrap();
        assert!(changes > 0, "CRR clock must record the post-alter write");
        // The plain migration created the local table.
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='a3_local'",
                [],
                |_| Ok(()),
            )
            .is_ok();
        assert!(exists);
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

    /// F3 enforcement: a multi-statement migration that touches a sync table on a
    /// CRR-prepared DB must FAIL LOUDLY (not be applied plainly, which would desync
    /// the cr-sqlite clock). Nothing from the migration lands.
    #[cfg(feature = "sync")]
    #[test]
    fn crr_multi_statement_sync_table_migration_fails_loudly_and_applies_nothing() {
        let (_dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        run_migrations(conn).unwrap();
        for (table, col, coldef) in yapstack_sync::schema::OUT_OF_BAND_ALTERS {
            if !yapstack_sync::schema::column_exists(conn, table, col).unwrap() {
                conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {coldef};"))
                    .unwrap();
            }
        }
        yapstack_sync::schema::crr_migrate(conn).unwrap();
        assert!(yapstack_sync::schema::is_crr(conn, "sessions").unwrap());

        // A multi-statement migration that touches a sync table: unsafe on a CRR DB.
        let bad = yapstack_schema::Migration {
            version: 950,
            description: "test: unsafe multi-statement sync-table change",
            sql: "ALTER TABLE sessions ADD COLUMN f3_bad TEXT; CREATE INDEX ix_f3 ON sessions(f3_bad)",
            kind: yapstack_schema::MigrationKind::Plain,
            schema_effects: &[],
        };
        // apply_migration surfaces the loud, named error.
        let err = apply_migration(conn, &bad).expect_err("must refuse");
        let msg = err.to_string();
        assert!(msg.contains("v950"), "names the migration: {msg}");
        assert!(msg.contains("sessions"), "names the table: {msg}");
        assert!(msg.contains("Refusing to apply"), "loud refusal: {msg}");

        // run_migrations_list swallows the failure (skip-and-log) but applies NOTHING:
        // no column, no bookkeeping row.
        let applied = run_migrations_list(conn, &[bad]).unwrap();
        assert!(applied.is_empty(), "nothing applied");
        assert!(
            !yapstack_sync::schema::column_exists(conn, "sessions", "f3_bad").unwrap(),
            "the unsafe column must not exist"
        );
        let recorded: bool = conn
            .query_row(
                "SELECT 1 FROM _sqlx_migrations WHERE version = 950",
                [],
                |_| Ok(()),
            )
            .is_ok();
        assert!(!recorded, "no bookkeeping row for the refused migration");
        // CRR clock intact (nothing corrupted it).
        assert!(yapstack_sync::schema::is_crr(conn, "sessions").unwrap());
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

    /// The failure-log preview keeps the leading verb + target table, collapses the
    /// multi-line formatting `db.ts` writes its statements in, and truncates.
    #[test]
    fn sql_preview_keeps_verb_and_target_and_truncates() {
        let sql = "UPDATE segments\n     SET original_text = CASE WHEN original_text IS NULL \
                   THEN text ELSE original_text END,\n         text = $1\n     WHERE id = $2";
        let preview = sql_preview(sql);
        assert!(
            preview.starts_with("UPDATE segments SET original_text"),
            "verb + target must survive: {preview}"
        );
        assert!(
            preview.ends_with('…'),
            "long statement must be marked truncated"
        );
        assert_eq!(
            preview.chars().count(),
            SQL_LOG_PREVIEW_CHARS + 1,
            "budget + the ellipsis marker"
        );
    }

    /// A short statement is logged whole, with no truncation marker.
    #[test]
    fn sql_preview_passes_short_statements_through() {
        assert_eq!(sql_preview("SELECT 1"), "SELECT 1");
        assert_eq!(sql_preview("  DELETE FROM   tags\n"), "DELETE FROM tags");
        assert_eq!(sql_preview(""), "");
    }

    /// PII guard: the preview is derived from statement TEXT only. Bound values are
    /// never passed to it, and a `$N` placeholder is all that ever reaches the log —
    /// this pins the property that user content cannot leak through this seam.
    #[test]
    fn sql_preview_carries_placeholders_not_values() {
        let preview = sql_preview("UPDATE segments SET text = $1 WHERE id = $2");
        assert!(preview.contains("$1"), "placeholder is kept: {preview}");
        assert!(
            !preview.contains("secret"),
            "nothing but the statement text is in scope"
        );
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

    // ── ADR 0006 §2: synced-table indexes survive cutover (I-NT2) ──────────────

    /// Tables whose index set I-NT2 covers. Hardcoded (not `SYNC_TABLES`) so the
    /// non-sync build runs the same assertions.
    const SYNCED: &[&str] = &[
        "sessions",
        "segments",
        "notes",
        "note_versions",
        "folders",
        "session_folders",
        "chat_messages",
        "dictation_history",
        "tags",
        "session_tags",
        "session_audio_parts",
        "shares",
    ];

    /// Declared indexes on synced tables as `name|table|unique|partial|col:desc:coll,…`,
    /// sorted. Shape, not SQL text, so `IF NOT EXISTS` spellings compare equal.
    fn synced_index_set(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare(
                "SELECT m.name, m.tbl_name, il.\"unique\", il.partial, \
                        (SELECT group_concat(x.name || ':' || x.\"desc\" || ':' || x.coll, ',') FROM \
                           (SELECT * FROM pragma_index_xinfo(m.name) WHERE key = 1 \
                            ORDER BY seqno) x) \
                 FROM sqlite_master m \
                 JOIN pragma_index_list(m.tbl_name) il ON il.name = m.name \
                 WHERE m.type = 'index' AND m.sql IS NOT NULL ORDER BY m.name",
            )
            .unwrap();
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            ))
        })
        .unwrap()
        .map(|x| x.unwrap())
        .filter(|(_, t, ..)| SYNCED.contains(&t.as_str()))
        .map(|(n, t, u, p, c)| format!("{n}|{t}|{u}|{p}|{c}"))
        .collect()
    }

    /// The fresh, never-synced reference: the whole migration chain on a plain DB.
    fn fresh_index_set() -> Vec<String> {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        synced_index_set(&conn)
    }

    fn migrations_below(v: i64) -> Vec<yapstack_schema::Migration> {
        yapstack_schema::migrations()
            .into_iter()
            .filter(|m| m.version < v)
            .collect()
    }

    fn sync_index(version: i64, sql: &'static str) -> yapstack_schema::Migration {
        yapstack_schema::Migration {
            version,
            description: "test: sync index",
            sql,
            kind: yapstack_schema::MigrationKind::SyncIndex,
            schema_effects: &[],
        }
    }

    /// v18 covers every secondary index the chain declares on a synced table, so
    /// it alone can rebuild the set (and the list can't silently fall behind).
    #[test]
    fn v18_redeclares_every_synced_table_secondary_index() {
        let fresh = fresh_index_set();
        assert_eq!(fresh.len(), 19, "fresh synced-table indexes: {fresh:#?}");
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_list(&conn, &migrations_below(18)).unwrap();
        for name in fresh.iter().map(|r| r.split('|').next().unwrap()) {
            conn.execute_batch(&format!("DROP INDEX {name};")).unwrap();
        }
        assert!(synced_index_set(&conn).is_empty());
        let applied = run_migrations(&conn).unwrap();
        assert!(applied.contains(&18));
        assert_eq!(synced_index_set(&conn), fresh);
    }

    /// Non-CRR DB unchanged: on a DB that never synced v18 is a no-op that records
    /// itself.
    #[test]
    fn v18_is_a_no_op_on_a_non_crr_db() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_list(&conn, &migrations_below(18)).unwrap();
        let before = synced_index_set(&conn);
        let applied = run_migrations(&conn).unwrap();
        assert!(applied.contains(&18), "v18 recorded: {applied:?}");
        assert_eq!(synced_index_set(&conn), before);
    }

    /// Every declared UNIQUE index is refused, even one over exactly the PK: the
    /// vendored cr-sqlite rejects any unique index whose origin isn't `pk`
    /// (`tableinfo.rs`), so it would break later wrapped ALTERs and trigger heal, and
    /// cutover drops UNIQUE indexes anyway. Refused on a plain DB too, so a fresh DB
    /// can never hold an index cutover would drop. The validator also refuses
    /// anything that isn't a guarded index statement.
    #[test]
    fn sync_index_refuses_unique_and_non_index_sql() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let bad = [
            // UNIQUE, in every shape (non-PK, PK, PK-as-expression, PK with COLLATE).
            sync_index(960, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON tags(color)"),
            sync_index(961, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON sessions(id)"),
            sync_index(962, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON sessions(id + 0)"),
            sync_index(963, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON sessions(id COLLATE NOCASE)"),
            sync_index(964, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON session_tags(tag_id, session_id)"),
            sync_index(965, "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON tags(lower(name))"),
            // Missing IF NOT EXISTS.
            sync_index(966, "CREATE INDEX idx_no_guard ON sessions(title)"),
            // A non-index statement.
            sync_index(967, "ALTER TABLE sessions ADD COLUMN nope TEXT"),
            // Multiple statements, one of them not an index.
            sync_index(968, "CREATE INDEX IF NOT EXISTS idx_ok ON sessions(title); DROP TABLE tags"),
            // Comments hiding a second statement.
            sync_index(969, "CREATE INDEX IF NOT EXISTS idx_ok ON sessions(title); /* x */ DROP TABLE tags"),
            sync_index(970, "CREATE INDEX IF NOT EXISTS idx_ok ON sessions(title) -- ; DROP TABLE tags"),
            sync_index(971, "CREATE INDEX IF NOT EXISTS idx_ok ON sessions(title) /* ; */"),
            // Trailing junk after the key list that isn't a WHERE clause.
            sync_index(972, "CREATE INDEX IF NOT EXISTS idx_ok ON sessions(title) junk"),
            // A DROP that the same migration doesn't re-create.
            sync_index(973, "DROP INDEX IF EXISTS idx_sessions_created"),
            sync_index(974, "DROP INDEX idx_sessions_created; CREATE INDEX IF NOT EXISTS idx_sessions_created ON sessions(created_at DESC)"),
            // Names must be bare `idx_*` identifiers: no quotes, no schema prefix, no
            // cr-sqlite internals.
            sync_index(975, "CREATE INDEX IF NOT EXISTS \"idx_q\" ON sessions(title)"),
            sync_index(976, "CREATE INDEX IF NOT EXISTS main.idx_q ON sessions(title)"),
            sync_index(977, "CREATE INDEX IF NOT EXISTS ix_q ON sessions(title)"),
            sync_index(978, "CREATE INDEX IF NOT EXISTS idx_q ON \"sessions\"(title)"),
            sync_index(979, "CREATE INDEX IF NOT EXISTS idx_q ON main.sessions(title)"),
            sync_index(990, "DROP INDEX IF EXISTS main.idx_sessions_created; CREATE INDEX IF NOT EXISTS \"main.idx_sessions_created\" ON sessions(title)"),
            sync_index(991, "DROP INDEX IF EXISTS sessions__crsql_pks_pks; CREATE INDEX IF NOT EXISTS sessions__crsql_pks_pks ON sessions(id)"),
            sync_index(992, "DROP INDEX IF EXISTS idx__crsql_x; CREATE INDEX IF NOT EXISTS idx__crsql_x ON sessions(id)"),
            // A DROP target on another table than its re-create.
            sync_index(993, "DROP INDEX IF EXISTS idx_sessions_created; CREATE INDEX IF NOT EXISTS idx_sessions_created ON segments(created_at)"),
            // A DROP target that is a UNIQUE index (created below).
            sync_index(994, "DROP INDEX IF EXISTS idx_u_existing; CREATE INDEX IF NOT EXISTS idx_u_existing ON tags(color)"),
            // A name another table's index has: `IF NOT EXISTS` would make it a no-op.
            sync_index(995, "CREATE INDEX IF NOT EXISTS idx_sessions_created ON segments(created_at)"),
        ];
        conn.execute_batch("CREATE UNIQUE INDEX idx_u_existing ON tags(color);")
            .unwrap();
        let before = synced_index_set(&conn);
        for m in &bad {
            let err = apply_migration(&conn, m).expect_err("must refuse");
            assert!(
                err.to_string().contains("Refusing to apply"),
                "v{}: {err}",
                m.version
            );
            // The DROP-target cases are refused by the target check itself.
            if [993, 994].contains(&m.version) {
                assert!(
                    err.to_string().contains("may be dropped"),
                    "v{}: {err}",
                    m.version
                );
            }
        }
        assert!(run_migrations_list(&conn, &bad).unwrap().is_empty());
        assert!(table_exists_for_test(&conn, "tags"));
        assert!(!yapstack_column_exists(&conn, "sessions", "nope"));
        assert_eq!(
            synced_index_set(&conn),
            before,
            "nothing refused touched an index"
        );
        let ok = [
            sync_index(980, "CREATE INDEX IF NOT EXISTS idx_q ON sessions (title COLLATE NOCASE, created_at DESC) WHERE status = 'done'"),
            sync_index(981, "DROP INDEX IF EXISTS idx_q; CREATE INDEX IF NOT EXISTS idx_q ON sessions(title)"),
        ];
        assert_eq!(run_migrations_list(&conn, &ok).unwrap(), vec![980, 981]);
        assert!(synced_index_set(&conn).contains(&"idx_q|sessions|0|0|title:0:BINARY".to_string()));
    }

    fn yapstack_column_exists(conn: &Connection, t: &str, c: &str) -> bool {
        conn.query_row(
            "SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2",
            [t, c],
            |_| Ok(()),
        )
        .is_ok()
    }

    /// `IF NOT EXISTS` matches on the name only, so a DB holding an older-shape
    /// `idx_chat_messages_session` (v7's `(session_id, created_at)`) would keep it.
    /// v18 drops and re-creates the two indexes whose shape has history, so both end
    /// in the fresh shape whatever the DB held.
    #[test]
    fn v18_replaces_a_wrong_shape_index_of_the_same_name() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_list(&conn, &migrations_below(18)).unwrap();
        conn.execute_batch(
            "DROP INDEX idx_chat_messages_session; \
             CREATE INDEX idx_chat_messages_session ON chat_messages(session_id, created_at ASC); \
             DROP INDEX idx_tags_name; \
             CREATE INDEX idx_tags_name ON tags(name COLLATE BINARY);",
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(synced_index_set(&conn), fresh_index_set());
    }

    fn table_exists_for_test(conn: &Connection, t: &str) -> bool {
        conn.query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
            [t],
            |_| Ok(()),
        )
        .is_ok()
    }

    /// Prepare a CRR DB the way cutover does: the given migrations, the db.ts
    /// out-of-band columns, then `crr_migrate`.
    #[cfg(feature = "sync")]
    fn cut_over(conn: &Connection, migrations: &[yapstack_schema::Migration]) {
        run_migrations_list(conn, migrations).unwrap();
        for (table, col, coldef) in yapstack_sync::schema::OUT_OF_BAND_ALTERS {
            if !yapstack_sync::schema::column_exists(conn, table, col).unwrap() {
                conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {coldef};"))
                    .unwrap();
            }
        }
        yapstack_sync::schema::crr_migrate(conn).unwrap();
        assert!(yapstack_sync::schema::is_crr(conn, "sessions").unwrap());
    }

    #[cfg(feature = "sync")]
    fn assert_crr_triggers_fresh(conn: &Connection) {
        for t in yapstack_sync::schema::crr_tables(conn).unwrap() {
            assert!(
                !yapstack_sync::schema::crr_triggers_are_stale(conn, &t).unwrap(),
                "{t}: CRR triggers must not go stale"
            );
        }
    }

    /// I-NT2, the owner's case: a DB cut over by a build that dropped the indexes
    /// (simulated by dropping them after cutover) gets the full fresh set back from
    /// v18, through the SyncIndex path, without staling any CRR trigger.
    #[cfg(feature = "sync")]
    #[test]
    fn v18_restores_the_fresh_index_set_on_a_db_cut_over_without_indexes() {
        let (_dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        cut_over(conn, &migrations_below(18));
        let legacy: Vec<String> = synced_index_set(conn)
            .iter()
            .map(|r| r.split('|').next().unwrap().to_string())
            .collect();
        for name in &legacy {
            conn.execute_batch(&format!("DROP INDEX {name};")).unwrap();
        }
        // What the pre-fix cutover left, plus the two db.ts re-creates at boot.
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_chat_messages_send \
               ON chat_messages(context_key, send_id, sequence); \
             CREATE INDEX IF NOT EXISTS idx_audio_parts_session \
               ON session_audio_parts(session_id, part_index);",
        )
        .unwrap();
        assert_eq!(synced_index_set(conn).len(), 2);

        let applied = run_migrations(conn).unwrap();
        assert_eq!(applied.first(), Some(&18), "v18 is pending, and it applies");
        assert!(
            applied[1..].iter().all(|&v| v > 31),
            "v19–v31 apply nothing here; only later migrations follow: {applied:?}"
        );
        assert_eq!(synced_index_set(conn), fresh_index_set());
        assert_crr_triggers_fresh(conn);
        // Writes still capture after the index restore.
        conn.execute(
            "INSERT INTO sessions (id, source) VALUES ('s18', 'Mic')",
            [],
        )
        .unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT count(*) FROM crsql_changes WHERE \"table\" = 'sessions'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(n > 0);
        assert_hot_queries_use_indexes(conn);
    }

    /// The planner uses the restored indexes for the app's hot lookups, including
    /// `getTagByName` (`lib/db.ts`), whose explicit `COLLATE NOCASE` needs a NOCASE
    /// index even after cutover left the `tags.name` column BINARY.
    #[cfg(feature = "sync")]
    fn assert_hot_queries_use_indexes(conn: &Connection) {
        for (q, want) in [
            (
                "SELECT * FROM segments WHERE session_id = 's18'",
                "idx_segments_",
            ),
            (
                "SELECT * FROM sessions ORDER BY created_at DESC",
                "idx_sessions_created",
            ),
            (
                "SELECT * FROM tags WHERE name = 'Work' COLLATE NOCASE LIMIT 1",
                "idx_tags_name",
            ),
        ] {
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {q}")).unwrap();
            let plan: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .map(|x| x.unwrap())
                .collect();
            assert!(
                plan.iter().any(|d| d.contains("INDEX") && d.contains(want)),
                "{q} must use {want}: {plan:?}"
            );
        }
    }

    /// I-NT2, the forward case: every DB cut over from here on (before or after
    /// v18) keeps the fresh index set through cutover itself.
    #[cfg(feature = "sync")]
    #[test]
    fn cutover_keeps_the_fresh_index_set() {
        for upto in [18, i64::MAX] {
            let (_dir, path) = temp_db();
            let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
            let conn = db.conn();
            cut_over(conn, &migrations_below(upto));
            run_migrations(conn).unwrap();
            assert_eq!(
                synced_index_set(conn),
                fresh_index_set(),
                "cut over below v{upto}"
            );
            assert_crr_triggers_fresh(conn);
            assert_hot_queries_use_indexes(conn);
        }
    }

    /// On a CRR DB a SyncIndex migration bypasses the "names a sync table" refusal
    /// (a Plain one with the same SQL is refused), and a UNIQUE index (even over the
    /// PK) is refused before it can reach a CRR table.
    #[cfg(feature = "sync")]
    #[test]
    fn sync_index_on_a_crr_db_applies_plainly_and_refuses_unique() {
        let (_dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        cut_over(conn, &yapstack_schema::migrations());
        let sql = "CREATE INDEX IF NOT EXISTS idx_title ON sessions(title)";
        let plain = yapstack_schema::Migration {
            version: 980,
            description: "test: plain index on a sync table",
            sql,
            kind: yapstack_schema::MigrationKind::Plain,
            schema_effects: &[],
        };
        assert!(
            apply_migration(conn, &plain).is_err(),
            "Plain is refused on a CRR table"
        );
        assert_eq!(
            run_migrations_list(conn, &[sync_index(981, sql)]).unwrap(),
            vec![981]
        );
        assert!(synced_index_set(conn)
            .iter()
            .any(|r| r.starts_with("idx_title|")));
        let unique = sync_index(
            982,
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_u ON notes(session_id)",
        );
        assert!(apply_migration(conn, &unique).is_err());
        let pk_unique = sync_index(
            984,
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_pk ON sessions(id)",
        );
        assert!(
            apply_migration(conn, &pk_unique).is_err(),
            "cr-sqlite rejects a non-pk-origin UNIQUE"
        );
        let local = sync_index(
            983,
            "CREATE INDEX IF NOT EXISTS idx_l ON _sqlx_migrations(description)",
        );
        assert!(
            apply_migration(conn, &local).is_err(),
            "SyncIndex is for sync tables"
        );
        assert_crr_triggers_fresh(conn);
    }

    // ── Bookkeeping for migrations whose schema was put in place out of band ──

    fn recorded_versions(conn: &Connection) -> Vec<i64> {
        let mut stmt = conn
            .prepare("SELECT version FROM _sqlx_migrations ORDER BY version")
            .unwrap();
        stmt.query_map([], |r| r.get::<_, i64>(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect()
    }

    fn forget_versions(conn: &Connection, versions: &[i64]) {
        for v in versions {
            conn.execute("DELETE FROM _sqlx_migrations WHERE version = ?1", [v])
                .unwrap();
        }
    }

    /// A dev DB whose `_sqlx_migrations` history skipped v11–v14 while their schema
    /// landed anyway (the misaligned-history case the pre-v31 renderer patches
    /// covered). None
    /// of the four can re-run cleanly (`tags` exists, `tool_calls` is a duplicate
    /// column…), so each one used to fail and stay unrecorded on every boot. Every
    /// object they create is present, so the runner records them.
    #[test]
    fn migrations_record_failed_versions_whose_schema_is_already_present() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        forget_versions(&conn, &[11, 12, 13, 14]);

        let applied = run_migrations(&conn).unwrap();
        assert!(applied.is_empty(), "nothing was applied: {applied:?}");
        assert_eq!(recorded_versions(&conn), all_versions());
        assert!(run_migrations(&conn).unwrap().is_empty());
    }

    /// A migration that fails while any object it creates is missing stays
    /// unrecorded, so a DB really missing that schema keeps the loud error.
    #[test]
    fn failed_migration_with_missing_schema_stays_unrecorded() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        forget_versions(&conn, &[12]);
        // v12 fails on `segments_fts` (already exists) while `sessions_fts` is gone.
        conn.execute_batch("DROP TABLE sessions_fts;").unwrap();

        run_migrations(&conn).unwrap();
        assert!(!recorded_versions(&conn).contains(&12));
        assert!(!table_exists_for_test(&conn, "sessions_fts"));

        // A failing migration that declares no schema effects is never recorded,
        // even when what it would create exists.
        let undeclared = yapstack_schema::Migration {
            version: 940,
            description: "test: fails, declares nothing",
            sql: "CREATE TABLE tags (id TEXT PRIMARY KEY)",
            kind: yapstack_schema::MigrationKind::Plain,
            schema_effects: &[],
        };
        assert!(run_migrations_list(&conn, &[undeclared])
            .unwrap()
            .is_empty());
        assert!(!recorded_versions(&conn).contains(&940));
    }

    /// A failed migration with any one declared column, index or trigger missing
    /// stays unrecorded.
    #[test]
    fn failed_migration_with_a_missing_object_stays_unrecorded() {
        let cases: &[(i64, &str)] = &[
            (11, "ALTER TABLE tags DROP COLUMN color;"),
            (11, "ALTER TABLE session_tags DROP COLUMN confidence;"),
            (11, "DROP INDEX idx_session_tags_tag;"),
            (12, "DROP TRIGGER notes_au;"),
            (14, "ALTER TABLE chat_messages DROP COLUMN status;"),
            (14, "DROP INDEX idx_chat_messages_send;"),
        ];
        let mut wrongly_recorded = Vec::new();
        for (v, damage) in cases {
            let conn = Connection::open_in_memory().unwrap();
            run_migrations(&conn).unwrap();
            forget_versions(&conn, &[*v]);
            conn.execute_batch(damage).unwrap();
            run_migrations(&conn).unwrap();
            if recorded_versions(&conn).contains(v) {
                wrongly_recorded.push(format!("v{v} after `{damage}`"));
            }
        }
        assert!(wrongly_recorded.is_empty(), "{wrongly_recorded:#?}");
    }

    /// Every object in a sqlite_master/table_info snapshot, keyed the way
    /// [`render_effect`] keys a declaration. FTS shadow tables (and the bookkeeping
    /// table) are left out: they're the virtual table's internals.
    fn schema_snapshot(conn: &Connection) -> std::collections::BTreeSet<String> {
        let rows: Vec<(String, String, Option<String>)> = conn
            .prepare(
                "SELECT type, name, sql FROM sqlite_master \
                 WHERE name NOT LIKE 'sqlite_%' AND name <> '_sqlx_migrations'",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        let is_virtual = |sql: &Option<String>| {
            sql.as_deref()
                .is_some_and(|s| s.starts_with("CREATE VIRTUAL"))
        };
        let virtuals: Vec<&str> = rows
            .iter()
            .filter(|(_, _, sql)| is_virtual(sql))
            .map(|(_, n, _)| n.as_str())
            .collect();
        let mut out = std::collections::BTreeSet::new();
        for (ty, name, sql) in &rows {
            if virtuals.iter().any(|v| name.starts_with(&format!("{v}_"))) {
                continue;
            }
            match ty.as_str() {
                "table" if is_virtual(sql) => {
                    out.insert(format!("virtual:{name}"));
                }
                "table" => {
                    out.insert(format!("table:{name}"));
                    let cols: Vec<String> = conn
                        .prepare("SELECT name FROM pragma_table_info(?1)")
                        .unwrap()
                        .query_map([name], |r| r.get(0))
                        .unwrap()
                        .map(|x| x.unwrap())
                        .collect();
                    for col in cols {
                        out.insert(format!("column:{name}.{col}"));
                    }
                }
                "index" if sql.is_some() => {
                    out.insert(format!("index:{name}"));
                }
                "trigger" => {
                    out.insert(format!("trigger:{name}"));
                }
                _ => {}
            }
        }
        out
    }

    fn render_effect(e: &yapstack_schema::SchemaObject) -> String {
        use yapstack_schema::SchemaObject;
        match *e {
            SchemaObject::Table(t) => format!("table:{t}"),
            SchemaObject::Column(t, c) => format!("column:{t}.{c}"),
            SchemaObject::Index(i) => format!("index:{i}"),
            SchemaObject::Trigger(t) => format!("trigger:{t}"),
            SchemaObject::VirtualTable(t) => format!("virtual:{t}"),
        }
    }

    /// The declared effects are exactly what the migration creates, found
    /// independently of the declaration: snapshot the schema's object names before
    /// and after applying it to a DB at the previous version. The new objects must
    /// equal the declared set, and no existing object may be removed.
    #[test]
    fn declared_schema_effects_equal_what_each_migration_creates() {
        let mut checked = 0;
        for m in yapstack_schema::migrations() {
            if m.schema_effects.is_empty() {
                continue;
            }
            let conn = Connection::open_in_memory().unwrap();
            run_migrations_list(&conn, &migrations_below(m.version)).unwrap();
            let before = schema_snapshot(&conn);
            let v = m.version;
            let declared: std::collections::BTreeSet<String> =
                m.schema_effects.iter().map(render_effect).collect();
            assert_eq!(run_migrations_list(&conn, &[m]).unwrap(), vec![v]);
            let after = schema_snapshot(&conn);
            let removed: Vec<&String> = before.difference(&after).collect();
            assert!(removed.is_empty(), "v{v} removed {removed:?}");
            let created: std::collections::BTreeSet<String> =
                after.difference(&before).cloned().collect();
            assert_eq!(
                created, declared,
                "v{v}: declared effects vs what it creates"
            );
            checked += 1;
        }
        assert!(checked >= 4, "v11–v14 declare effects");
    }

    /// The owner's dev DB: CRR-prepared, `_sqlx_migrations` holds 1–10 and 15–18,
    /// and the runtime patches already gave it everything v11–v14 create (`tags`
    /// and `session_tags` as CRRs, the FTS tables, the chat_messages columns). v11,
    /// v12 and v14 are refused by the CRR guard and v13 hits a duplicate column, on
    /// every boot. They are recorded once, after which a boot has nothing to retry.
    #[cfg(feature = "sync")]
    #[test]
    fn crr_db_records_refused_versions_whose_schema_is_already_present() {
        let (_dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        cut_over(conn, &yapstack_schema::migrations());
        forget_versions(conn, &[11, 12, 13, 14]);
        for v in [11, 12, 14] {
            let m = yapstack_schema::migrations()
                .into_iter()
                .find(|m| m.version == v)
                .unwrap();
            let err = apply_migration(conn, &m).expect_err("refused on a CRR DB");
            assert!(err.to_string().contains("Refusing to apply"), "v{v}: {err}");
        }

        let applied = run_migrations(conn).unwrap();
        assert!(applied.is_empty(), "nothing was applied: {applied:?}");
        assert_eq!(recorded_versions(conn), all_versions());
        assert!(run_migrations(conn).unwrap().is_empty());
        assert_crr_triggers_fresh(conn);
    }

    /// On a CRR DB a refused migration stays unrecorded unless its schema is
    /// present AND its synced tables are CRRs: a plain, never-converted `tags`
    /// doesn't sync, so it doesn't count.
    #[cfg(feature = "sync")]
    #[test]
    fn crr_db_refused_version_with_missing_or_unconverted_schema_stays_unrecorded() {
        let (_dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        cut_over(conn, &migrations_below(11));

        run_migrations(conn).unwrap();
        let recorded = recorded_versions(conn);
        assert!(!recorded.contains(&11), "tags absent: {recorded:?}");
        assert!(!recorded.contains(&12), "FTS tables absent: {recorded:?}");
        assert!(!table_exists_for_test(conn, "tags"));

        // Every v11 object, but as plain tables.
        conn.execute_batch(
            "CREATE TABLE tags (id TEXT PRIMARY KEY, name TEXT NOT NULL, color TEXT, \
               created_at TEXT NOT NULL DEFAULT (datetime('now'))); \
             CREATE INDEX idx_tags_name ON tags(name); \
             CREATE TABLE session_tags (session_id TEXT NOT NULL, tag_id TEXT NOT NULL, \
               source TEXT NOT NULL DEFAULT 'manual', confidence REAL, \
               created_at TEXT NOT NULL DEFAULT (datetime('now')), \
               PRIMARY KEY (session_id, tag_id)); \
             CREATE INDEX idx_session_tags_tag ON session_tags(tag_id); \
             CREATE INDEX idx_session_tags_session ON session_tags(session_id);",
        )
        .unwrap();
        run_migrations(conn).unwrap();
        assert!(!recorded_versions(conn).contains(&11), "tags is not a CRR");
    }

    /// A build that predates the db.ts CRR gate bare-ALTERed the chat_messages
    /// columns onto the CRR table: the columns and the clock table exist, but the
    /// crsql update trigger still has the old column list. v13/v14 stay unrecorded
    /// until the boot heal rebuilds the triggers, then the next run records them.
    #[cfg(feature = "sync")]
    #[test]
    fn crr_db_with_stale_triggers_records_only_after_the_heal() {
        let (_dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        run_migrations_list(conn, &migrations_below(13)).unwrap();
        yapstack_sync::schema::crr_migrate(conn).unwrap();
        conn.execute_batch(
            "ALTER TABLE chat_messages ADD COLUMN tool_calls TEXT; \
             ALTER TABLE chat_messages ADD COLUMN send_id TEXT; \
             ALTER TABLE chat_messages ADD COLUMN sequence INTEGER; \
             ALTER TABLE chat_messages ADD COLUMN tool_call_id TEXT; \
             ALTER TABLE chat_messages ADD COLUMN observation TEXT; \
             ALTER TABLE chat_messages ADD COLUMN status TEXT; \
             CREATE INDEX idx_chat_messages_send ON chat_messages(context_key, send_id, sequence);",
        )
        .unwrap();
        assert!(yapstack_sync::schema::crr_triggers_are_stale(conn, "chat_messages").unwrap());

        run_migrations(conn).unwrap();
        let recorded = recorded_versions(conn);
        assert!(!recorded.contains(&13), "stale triggers: {recorded:?}");
        assert!(!recorded.contains(&14), "stale triggers: {recorded:?}");

        yapstack_sync::schema::heal_stale_crr_triggers(conn).unwrap();
        run_migrations(conn).unwrap();
        let recorded = recorded_versions(conn);
        assert!(
            recorded.contains(&13) && recorded.contains(&14),
            "{recorded:?}"
        );
    }

    // ── v31: the last renderer-owned schema moves into the migration list ──

    /// What the renderer's schema pass changed on a DB at v18 before v31: its
    /// `IF NOT EXISTS` creates were no-ops there, and it added this column.
    const PRE_V31_RENDERER_ALTER: &str = "ALTER TABLE segments ADD COLUMN speaker_id INTEGER;";

    /// Every schema object with its SQL, and every table's columns in order with
    /// their type, nullability, default and key position.
    fn full_schema(conn: &Connection) -> Vec<String> {
        let mut out: Vec<String> = conn
            .prepare(
                "SELECT type || ' ' || name || ': ' || COALESCE(sql, '') FROM sqlite_master \
                 WHERE name <> '_sqlx_migrations' ORDER BY type, name",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        for t in tables {
            let mut stmt = conn
                .prepare(
                    "SELECT cid || ' ' || name || ' ' || type || ' ' || \"notnull\" || ' ' || \
                     COALESCE(dflt_value, '-') || ' ' || pk FROM pragma_table_info(?1)",
                )
                .unwrap();
            let cols = stmt
                .query_map([&t], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|x| format!("{t}.{}", x.unwrap()));
            out.extend(cols);
        }
        out
    }

    fn insert_segment(conn: &Connection, id: &str, text: &str, speaker: i64) {
        conn.execute(
            "INSERT OR IGNORE INTO sessions (id, title, source) VALUES ('s31', 'standup', 'Mic')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO segments \
               (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds, speaker_id) \
             VALUES (?1, 's31', 'Mic', ?2, 0, 1, ?3)",
            rusqlite::params![id, text, speaker],
        )
        .unwrap();
    }

    fn segment_search(conn: &Connection, term: &str) -> Vec<String> {
        conn.prepare(
            "SELECT segment_id FROM segments_fts WHERE segments_fts MATCH ?1 ORDER BY segment_id",
        )
        .unwrap()
        .query_map([term], |r| r.get(0))
        .unwrap()
        .map(|x| x.unwrap())
        .collect()
    }

    /// A fresh install gets `speaker_id` with the type the renderer used to add, and
    /// search indexes a segment written with it.
    #[test]
    fn v31_fresh_install_has_speaker_id_and_search_works() {
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(run_migrations(&conn).unwrap(), all_versions());
        let kind: String = conn
            .query_row(
                "SELECT type FROM pragma_table_info('segments') WHERE name = 'speaker_id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kind, "INTEGER");

        insert_segment(&conn, "g1", "quarterly revenue review", 2);
        assert_eq!(segment_search(&conn, "revenue"), vec!["g1"]);
    }

    /// An install from before v31, whether or not the renderer's patch already
    /// added the column, upgrades to exactly the fresh schema with v31 recorded,
    /// and search keeps finding rows written before and after the upgrade.
    #[test]
    fn v31_upgrades_an_existing_install_to_the_fresh_schema() {
        let fresh = Connection::open_in_memory().unwrap();
        run_migrations(&fresh).unwrap();

        for renderer_patched in [true, false] {
            let conn = Connection::open_in_memory().unwrap();
            run_migrations_list(&conn, &migrations_below(31)).unwrap();
            conn.execute(
                "INSERT INTO sessions (id, title, source) VALUES ('s31', 'standup', 'Mic')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO segments \
                   (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds) \
                 VALUES ('g1', 's31', 'Mic', 'before the upgrade', 0, 1)",
                [],
            )
            .unwrap();
            if renderer_patched {
                conn.execute_batch(PRE_V31_RENDERER_ALTER).unwrap();
            }

            let applied = run_migrations(&conn).unwrap();
            let expected = versions_from_31(renderer_patched);
            assert_eq!(applied, expected, "renderer_patched={renderer_patched}");
            assert_eq!(recorded_versions(&conn), all_versions());
            assert_eq!(full_schema(&conn), full_schema(&fresh));

            insert_segment(&conn, "g2", "after the upgrade", 1);
            conn.execute("UPDATE segments SET speaker_id = 3 WHERE id = 'g1'", [])
                .unwrap();
            assert_eq!(segment_search(&conn, "upgrade"), vec!["g1", "g2"]);
        }
    }

    /// On a synced (CRR) DB from before v31, v31 is recorded when cutover already
    /// gave `segments` the column, and taken through the crsql alter dance when it
    /// didn't. Either way the crsql triggers match the columns, a `speaker_id` edit
    /// is captured for sync, and the FTS triggers still index the rows.
    #[cfg(feature = "sync")]
    #[test]
    fn v31_on_a_crr_db_keeps_crr_triggers_and_search() {
        for renderer_patched in [true, false] {
            let (_dir, path) = temp_db();
            let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
            let conn = db.conn();
            run_migrations_list(conn, &migrations_below(31)).unwrap();
            if renderer_patched {
                conn.execute_batch(PRE_V31_RENDERER_ALTER).unwrap();
            }
            yapstack_sync::schema::crr_migrate(conn).unwrap();

            let applied = run_migrations(conn).unwrap();
            let expected = versions_from_31(renderer_patched);
            assert_eq!(applied, expected, "renderer_patched={renderer_patched}");
            assert_eq!(recorded_versions(conn), all_versions());
            assert_crr_triggers_fresh(conn);

            insert_segment(conn, "g1", "before the edit", 1);
            insert_segment(conn, "g2", "another edit", 2);
            conn.execute("UPDATE segments SET speaker_id = 3 WHERE id = 'g1'", [])
                .unwrap();
            assert_eq!(segment_search(conn, "edit"), vec!["g1", "g2"]);
            let captured: i64 = conn
                .query_row(
                    "SELECT count(*) FROM crsql_changes WHERE \"table\" = 'segments' AND cid = 'speaker_id'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(captured > 0, "the speaker_id edit is captured for sync");
        }
    }

    // ── SyncTrigger (ADR 0015) ──

    fn sync_trigger(sql: &'static str) -> yapstack_schema::Migration {
        yapstack_schema::Migration {
            version: 901,
            description: "test: sync trigger",
            sql,
            kind: yapstack_schema::MigrationKind::SyncTrigger,
            schema_effects: &[],
        }
    }

    #[test]
    fn sync_trigger_that_writes_rows_is_refused_and_rolled_back() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        insert_segment(&conn, "g1", "kept", 1);
        let m = sync_trigger("CREATE TABLE t (x); DELETE FROM segments;");
        assert!(run_migrations_list(&conn, &[m]).unwrap().is_empty());
        assert_eq!(segment_search(&conn, "kept"), vec!["g1"]);
        assert!(!recorded_versions(&conn).contains(&901));
        conn.prepare("SELECT x FROM t").expect_err("rolled back");
    }

    #[test]
    fn the_service_renumbers_an_older_search_index_in_steps() {
        let (_dir, path) = temp_db();
        {
            let conn = open_managed(&path).unwrap();
            run_migrations_list(conn.conn(), &migrations_below(33)).unwrap();
            insert_segment(conn.conn(), "g1", "still found", 1);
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

    /// On a synced DB, v33 replaces the app's triggers and nothing else: no change is
    /// captured for sync, cr-sqlite's triggers stay current, and the index follows local
    /// edits and rows merged from another device, hidden ones excepted.
    #[cfg(feature = "sync")]
    #[test]
    fn v33_on_a_crr_db_indexes_local_and_merged_segments() {
        let open = |below: i64| {
            let (dir, path) = temp_db();
            let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
            cut_over(db.conn(), &migrations_below(below));
            (dir, db)
        };
        let version = |conn: &Connection| -> i64 {
            conn.query_row("SELECT crsql_db_version()", [], |r| r.get(0))
                .unwrap()
        };
        let renumber = |conn: &Connection| {
            while yapstack_schema::search_index::renumber_step(conn, 1).unwrap() {}
        };
        let (_a, a) = open(33);
        let a = a.conn();
        insert_segment(a, "g1", "before the upgrade", 1);
        insert_segment(a, "g2", "hidden before the upgrade", 1);
        a.execute("UPDATE segments SET hidden = 1 WHERE id = 'g2'", [])
            .unwrap();
        let before = version(a);
        assert_eq!(run_migrations(a).unwrap(), vec![33, 34, 35, 36, 37, 38, 39]);
        renumber(a);
        assert_eq!(version(a), before, "nothing to sync");
        assert_crr_triggers_fresh(a);
        assert_eq!(segment_search(a, "upgrade"), vec!["g1"]);
        insert_segment(a, "g3", "after the upgrade", 1);

        let (_b, b) = open(i64::MAX);
        let b = b.conn();
        let pull = || {
            let mut rows = a
                .prepare(
                    "SELECT \"table\", pk, cid, val, col_version, db_version, site_id, cl, seq \
                     FROM crsql_changes ORDER BY db_version, seq",
                )
                .unwrap();
            let mut insert = b
                .prepare(
                    "INSERT INTO crsql_changes (\"table\", pk, cid, val, col_version, \
                     db_version, site_id, cl, seq) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )
                .unwrap();
            let mut rows = rows.query([]).unwrap();
            while let Some(r) = rows.next().unwrap() {
                let values: Vec<SqlValue> = (0..9).map(|i| r.get(i).unwrap()).collect();
                insert.execute(rusqlite::params_from_iter(values)).unwrap();
            }
        };
        pull();
        assert_eq!(segment_search(b, "upgrade"), vec!["g1", "g3"]);
        a.execute_batch(
            "UPDATE segments SET hidden = 1 - hidden WHERE id IN ('g1', 'g2'); \
             DELETE FROM segments WHERE id = 'g3';",
        )
        .unwrap();
        pull();
        assert_eq!(segment_search(b, "upgrade"), vec!["g2"]);
        let blocks: Vec<(String, i64)> = b
            .prepare(
                "SELECT b.session_id, count(f.rowid) FROM segments_fts_blocks b \
                 LEFT JOIN segments_fts f ON f.rowid / 16777216 = b.block GROUP BY 1",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(blocks, vec![("s31".to_string(), 1)]);
    }

    /// Every row of every table, the search index's own included.
    fn every_row(conn: &Connection) -> Vec<String> {
        let tables: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' \
                 AND name NOT IN ('_sqlx_migrations', 'sqlite_sequence') ORDER BY name",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        let mut out = Vec::new();
        for t in tables {
            let mut stmt = conn.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
            let n = stmt.column_count();
            let mut rows = stmt.query([]).unwrap();
            while let Some(r) = rows.next().unwrap() {
                let values: Vec<SqlValue> = (0..n).map(|i| r.get(i).unwrap()).collect();
                out.push(format!("{t} {values:?}"));
            }
        }
        out.sort();
        out
    }

    fn fill_for_v34(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO sessions (id, title, source) VALUES ('s1', 'Budget review', 'Mic');
             INSERT INTO notes (id, session_id, content) VALUES ('n1', 's1', '<p>budget notes</p>');
             INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text,
                 output_action) VALUES ('d1', 'one', 'One', 'um budget', 'Budget.', 'paste');",
        )
        .unwrap();
        insert_segment(conn, "g1", "the budget", 1);
    }

    fn found(conn: &Connection, fts: &str, word: &str) -> Vec<String> {
        conn.prepare(&format!(
            "SELECT * FROM {fts} WHERE {fts} MATCH ?1 ORDER BY 1"
        ))
        .unwrap()
        .query_map([word], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
    }

    fn check_rows_from_before_v38(conn: &Connection) {
        for (table, id) in [("dictation_history", "d1"), ("sessions", "s1")] {
            let known: Option<String> = conn
                .query_row(
                    &format!("SELECT recording_device_type FROM {table} WHERE id = ?1"),
                    [id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(known, None, "{table}: rows from before stay unknown");
        }
        assert_eq!(found(conn, "dictations_fts", "budget"), ["d1"]);
        conn.execute_batch(
            "UPDATE dictation_history SET output_text = 'Penguin.' WHERE id = 'd1';
             UPDATE sessions SET title = 'Penguin' WHERE id = 's1';",
        )
        .unwrap();
        assert_eq!(found(conn, "dictations_fts", "penguin"), ["d1"]);
    }

    #[test]
    fn v38_and_v39_leave_existing_rows_unknown() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations_list(&conn, &migrations_below(38)).unwrap();
        fill_for_v34(&conn);
        assert_eq!(run_migrations(&conn).unwrap(), vec![38, 39]);
        check_rows_from_before_v38(&conn);
    }

    /// On a synced library they go through cr-sqlite and give other devices nothing to download.
    #[cfg(feature = "sync")]
    #[test]
    fn v38_and_v39_on_a_crr_db_capture_nothing() {
        let (_dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        cut_over(conn, &migrations_below(38));
        fill_for_v34(conn);
        let version = || -> i64 {
            conn.query_row("SELECT crsql_db_version()", [], |r| r.get(0))
                .unwrap()
        };
        let before = version();
        assert_eq!(run_migrations(conn).unwrap(), vec![38, 39]);
        assert_eq!(version(), before);
        assert_crr_triggers_fresh(conn);
        check_rows_from_before_v38(conn);
    }

    /// v34 changes no row, captures nothing for sync and leaves cr-sqlite's triggers current,
    /// and the index then follows edits to notes, titles and dictations.
    #[cfg(feature = "sync")]
    #[test]
    fn v34_on_a_crr_db_keeps_every_row_and_indexes_edits() {
        let (_dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        cut_over(conn, &migrations_below(34));
        fill_for_v34(conn);
        let rows = every_row(conn);
        let version = conn
            .query_row("SELECT crsql_db_version()", [], |r| r.get::<_, i64>(0))
            .unwrap();
        assert_eq!(
            run_migrations_list(conn, &migrations_below(35)).unwrap(),
            vec![34]
        );
        assert_eq!(every_row(conn), rows);
        assert_eq!(
            conn.query_row("SELECT crsql_db_version()", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            version
        );
        assert_crr_triggers_fresh(conn);
        conn.execute_batch(
            "UPDATE notes SET content = '<p>penguin</p>' WHERE id = 'n1';
             UPDATE sessions SET title = 'Penguin review' WHERE id = 's1';
             UPDATE dictation_history SET output_text = 'Penguin.' WHERE id = 'd1';",
        )
        .unwrap();
        for fts in ["notes_fts", "sessions_fts", "dictations_fts"] {
            assert_eq!(
                found(conn, fts, "budget").len(),
                usize::from(fts == "dictations_fts")
            );
            assert_eq!(found(conn, fts, "penguin").len(), 1, "{fts}");
        }
    }

    /// v34 commits with its bookkeeping row or not at all: a quit part way through leaves the
    /// v33 triggers, and the next launch applies it.
    #[test]
    fn v34_cut_short_applies_at_the_next_launch() {
        let (_dir, path) = temp_db();
        let v34 = yapstack_schema::migrations()
            .into_iter()
            .find(|m| m.version == 34)
            .unwrap();
        {
            let conn = open_managed(&path).unwrap();
            run_migrations_list(conn.conn(), &migrations_below(34)).unwrap();
            fill_for_v34(conn.conn());
            conn.conn().execute_batch("BEGIN").unwrap();
            conn.conn().execute_batch(v34.sql).unwrap();
        }
        let conn = open_managed(&path).unwrap();
        let conn = conn.conn();
        let index: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'notes_fts_by_id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(index, 0);
        let rows = every_row(conn);
        assert_eq!(
            run_migrations_list(conn, &migrations_below(35)).unwrap(),
            vec![34]
        );
        assert_eq!(every_row(conn), rows);
        conn.execute_batch("UPDATE notes SET content = 'penguin' WHERE id = 'n1'")
            .unwrap();
        assert_eq!(found(conn, "notes_fts", "penguin"), vec!["n1"]);
        assert!(found(conn, "notes_fts", "budget").is_empty());
    }

    #[cfg(feature = "sync")]
    #[test]
    fn sync_trigger_that_touches_a_synced_table_is_refused() {
        let (_dir, path) = temp_db();
        let db = yapstack_sync::CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        cut_over(conn, &yapstack_schema::migrations());
        for sql in [
            "ALTER TABLE segments ADD COLUMN extra TEXT;",
            "DROP TRIGGER segments__crsql_utrig;",
            "CREATE INDEX idx_segments_text ON segments(text);",
            "DROP INDEX idx_segments_session_id;",
            "DROP TABLE tags;",
            "CREATE TRIGGER segments_count AFTER INSERT ON segments BEGIN \
                 UPDATE sessions SET total_segments = total_segments + 1 WHERE id = new.session_id; END;",
            "CREATE TABLE seen (id TEXT); CREATE TRIGGER seen_ai AFTER INSERT ON seen BEGIN \
                 DELETE FROM notes WHERE id = new.id; END;",
        ] {
            let before = full_schema(conn);
            assert!(
                run_migrations_list(conn, &[sync_trigger(sql)])
                    .unwrap()
                    .is_empty(),
                "{sql}"
            );
            assert_eq!(full_schema(conn), before, "{sql}");
        }
    }

    // ── CreateSyncTable (ADR 0006 §1) ──
    //
    // No synced table has been added since cutover, so these drop `shares` (a leaf: nothing
    // references it, and `cascade` tolerates its absence) and re-create it through a
    // test-local migration. `creatable_sync_table` lets tests create it.

    /// `shares` as v6 creates it, with its index, as a CreateSyncTable migration would.
    const SHARES_SQL: &str = "
        CREATE TABLE IF NOT EXISTS shares (
            id TEXT PRIMARY KEY,
            folder_id TEXT NOT NULL,
            shared_with_email TEXT,
            permission TEXT NOT NULL DEFAULT 'viewer',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            expires_at TEXT,
            FOREIGN KEY (folder_id) REFERENCES folders(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_shares_folder ON shares(folder_id);";

    fn create_sync_table(
        version: i64,
        table: &'static str,
        sql: &'static str,
    ) -> yapstack_schema::Migration {
        yapstack_schema::Migration {
            version,
            description: "test: create sync table",
            sql,
            kind: yapstack_schema::MigrationKind::CreateSyncTable { table },
            schema_effects: &[],
        }
    }

    #[cfg(feature = "sync")]
    fn foreign_keys_on(conn: &Connection) -> bool {
        conn.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))
            .unwrap()
            == 1
    }

    #[cfg(feature = "sync")]
    fn changes_for(conn: &Connection, table: &str) -> i64 {
        conn.query_row(
            "SELECT count(*) FROM crsql_changes WHERE \"table\" = ?1",
            [table],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// A CRR DB cut over without `shares`, on a connection opened like the app's writer
    /// (`foreign_keys` on).
    #[cfg(feature = "sync")]
    fn crr_db_without_shares() -> (tempfile::TempDir, ManagedConn) {
        let (dir, path) = temp_db();
        let conn = open_managed(&path).unwrap();
        run_migrations(conn.conn()).unwrap();
        conn.conn().execute_batch("DROP TABLE shares;").unwrap();
        cut_over(conn.conn(), &yapstack_schema::migrations());
        assert!(!table_exists_for_test(conn.conn(), "shares"));
        assert!(foreign_keys_on(conn.conn()));
        (dir, conn)
    }

    /// What every `CreateSyncTable` must do on a CRR DB cut over just before it: apply,
    /// convert its table with current triggers, record, report nothing and leave
    /// `foreign_keys` as it was.
    #[cfg(feature = "sync")]
    fn assert_creates_a_crr(conn: &Connection, m: yapstack_schema::Migration) {
        let yapstack_schema::MigrationKind::CreateSyncTable { table } = m.kind else {
            panic!("v{} is not a CreateSyncTable", m.version);
        };
        let v = m.version;
        let fk = foreign_keys_on(conn);
        let failures = SyncTableSetupFailures::new();
        assert_eq!(
            run_migrations_list_with(conn, &[m], &failures).unwrap(),
            vec![v]
        );
        assert!(yapstack_sync::schema::is_crr(conn, table).unwrap(), "v{v}");
        assert_crr_triggers_fresh(conn);
        assert!(recorded_versions(conn).contains(&v));
        assert!(failures.tables().is_empty());
        assert_eq!(foreign_keys_on(conn), fk, "v{v} restored foreign_keys");
    }

    /// Every real `CreateSyncTable` creates a table the CRR rebuild accepts (a UUID TEXT
    /// primary key, ADR 0006 §1) and names a table added after cutover. None exists yet.
    #[cfg(feature = "sync")]
    #[test]
    fn every_create_sync_table_migration_is_crr_compatible() {
        for m in yapstack_schema::migrations() {
            let yapstack_schema::MigrationKind::CreateSyncTable { table } = m.kind else {
                continue;
            };
            assert!(
                yapstack_sync::schema::SYNC_TABLES
                    [yapstack_sync::schema::CUTOVER_SYNC_TABLE_COUNT..]
                    .contains(&table),
                "v{}: `{table}` must be a SYNC_TABLES entry after the cutover set",
                m.version
            );
            assert!(m.schema_effects.is_empty(), "v{}", m.version);
            let (_dir, path) = temp_db();
            let conn = open_managed(&path).unwrap();
            cut_over(conn.conn(), &migrations_below(m.version));
            assert_creates_a_crr(conn.conn(), m);
        }
    }

    /// (a) On a CRR DB the table is created, converted and indexed, and only then recorded;
    /// `foreign_keys` is on again afterwards, and writes to the table are captured.
    #[cfg(feature = "sync")]
    #[test]
    fn create_sync_table_on_a_crr_db_converts_records_and_keeps_fks_on() {
        let (_dir, conn) = crr_db_without_shares();
        let conn = conn.conn();
        assert_creates_a_crr(conn, create_sync_table(990, "shares", SHARES_SQL));
        assert_eq!(synced_index_set(conn), fresh_index_set());
        conn.execute(
            "INSERT INTO shares (id, folder_id) VALUES ('sh1', 'f1')",
            [],
        )
        .unwrap();
        assert!(changes_for(conn, "shares") > 0);
        assert_hot_queries_use_indexes(conn);
    }

    /// (b) A run cut short after the CREATE committed (or after the conversion, before the
    /// indexes and the bookkeeping) left the migration unrecorded. The next run finishes it,
    /// and rows written in between are captured.
    #[cfg(feature = "sync")]
    #[test]
    fn create_sync_table_rerun_after_a_crash_before_crrify_converts_and_records() {
        let create = SHARES_SQL.split(';').next().unwrap();
        for converted in [false, true] {
            let (_dir, conn) = crr_db_without_shares();
            let conn = conn.conn();
            conn.execute_batch(create).unwrap();
            // The plain table still has its FOREIGN KEY, so the folder must exist.
            conn.execute_batch(
                "INSERT INTO folders (id, name) VALUES ('f1', 'Work'); \
                 INSERT INTO shares (id, folder_id) VALUES ('early', 'f1');",
            )
            .unwrap();
            if converted {
                yapstack_sync::schema::ensure_crr(conn, "shares").unwrap();
            }
            assert!(!recorded_versions(conn).contains(&990));

            assert_creates_a_crr(conn, create_sync_table(990, "shares", SHARES_SQL));
            assert_eq!(
                synced_index_set(conn),
                fresh_index_set(),
                "converted: {converted}"
            );
            assert!(
                changes_for(conn, "shares") > 0,
                "the row written before the conversion is a change"
            );
        }
    }

    /// (d) On a DB that never synced it is applied plainly (no CRR), and cutover converts
    /// the table later because it is a `SYNC_TABLES` member, keeping its index.
    #[cfg(feature = "sync")]
    #[test]
    fn create_sync_table_on_a_non_crr_db_applies_plainly_then_cutover_converts_it() {
        let (_dir, path) = temp_db();
        let conn = open_managed(&path).unwrap();
        let conn = conn.conn();
        run_migrations(conn).unwrap();
        conn.execute_batch("DROP TABLE shares;").unwrap();
        let failures = SyncTableSetupFailures::new();
        let m = create_sync_table(990, "shares", SHARES_SQL);
        assert_eq!(
            run_migrations_list_with(conn, &[m], &failures).unwrap(),
            vec![990]
        );
        assert!(failures.tables().is_empty());
        assert!(table_exists_for_test(conn, "shares"));
        assert!(!yapstack_sync::schema::is_crr(conn, "sessions").unwrap());
        assert!(!yapstack_sync::schema::is_crr(conn, "shares").unwrap());
        assert_eq!(synced_index_set(conn), fresh_index_set());

        cut_over(conn, &yapstack_schema::migrations());
        assert!(yapstack_sync::schema::is_crr(conn, "shares").unwrap());
        assert_crr_triggers_fresh(conn);
        assert_eq!(synced_index_set(conn), fresh_index_set());
    }

    /// (e) Refused before any DDL, on a never-synced DB and on a CRR DB alike: a table that
    /// isn't a post-cutover sync table, and SQL that isn't exactly one guarded CREATE TABLE
    /// of that table followed by guarded, non-UNIQUE indexes on it.
    #[cfg(feature = "sync")]
    #[test]
    fn create_sync_table_refuses_a_non_sync_table_and_non_conforming_sql() {
        let bad = [
            // Not a sync table, and a cutover table.
            create_sync_table(990, "t_new", "CREATE TABLE IF NOT EXISTS t_new (id TEXT PRIMARY KEY)"),
            create_sync_table(990, "sessions", "CREATE TABLE IF NOT EXISTS sessions (id TEXT PRIMARY KEY)"),
            // The CREATE TABLE itself.
            create_sync_table(990, "shares", "CREATE TABLE shares (id TEXT PRIMARY KEY)"),
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS tags_copy (id TEXT PRIMARY KEY)"),
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS \"shares\" (id TEXT PRIMARY KEY)"),
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS main.shares (id TEXT PRIMARY KEY)"),
            create_sync_table(990, "shares", "CREATE TEMP TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY)"),
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares AS SELECT * FROM tags"),
            create_sync_table(990, "shares", "CREATE INDEX IF NOT EXISTS idx_shares_folder ON shares(folder_id)"),
            create_sync_table(990, "shares", ""),
            // UNIQUE, as a column constraint and a table constraint.
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, folder_id TEXT UNIQUE)"),
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, folder_id TEXT, UNIQUE (folder_id))"),
            // Comments, and a `;` inside quotes (the statements are split on `;`).
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY) -- ; DROP TABLE tags"),
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY) /* x */"),
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, v TEXT DEFAULT 'a;b')"),
            // Split on `;`, this reads as two indexes; SQLite creates one.
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, v TEXT); CREATE INDEX IF NOT EXISTS idx_a ON shares(v) WHERE v <> ';CREATE INDEX IF NOT EXISTS idx_b ON shares(v) WHERE v = '"),
            // What may follow: only guarded, non-UNIQUE indexes on the same table.
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY); DROP TABLE tags"),
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, folder_id TEXT); CREATE INDEX IF NOT EXISTS idx_x ON tags(name)"),
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, folder_id TEXT); CREATE UNIQUE INDEX IF NOT EXISTS idx_x ON shares(folder_id)"),
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY, folder_id TEXT); CREATE INDEX idx_x ON shares(folder_id)"),
            create_sync_table(990, "shares", "CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY); CREATE TABLE IF NOT EXISTS shares (id TEXT PRIMARY KEY)"),
        ];
        let plain = {
            let (dir, path) = temp_db();
            let conn = open_managed(&path).unwrap();
            run_migrations(conn.conn()).unwrap();
            conn.conn().execute_batch("DROP TABLE shares;").unwrap();
            (dir, conn)
        };
        let crr = crr_db_without_shares();
        for (_dir, conn) in [&plain, &crr] {
            let conn = conn.conn();
            let before = schema_snapshot(conn);
            for m in &bad {
                let err = apply_migration(conn, m).expect_err(m.sql);
                assert!(
                    err.to_string().contains("Refusing to apply"),
                    "{}: {err}",
                    m.sql
                );
                assert_eq!(
                    schema_snapshot(conn),
                    before,
                    "{} changed the schema",
                    m.sql
                );
            }
            // The guarded forms of the same statements are accepted.
            let ok = create_sync_table(
                991,
                "shares",
                "create table if not exists shares(id TEXT PRIMARY KEY, folder_id TEXT, v TEXT DEFAULT 'a b'); \
                 CREATE INDEX IF NOT EXISTS idx_x ON shares (folder_id) WHERE v IS NOT NULL",
            );
            apply_migration(conn, &ok).expect(ok.sql);
        }
    }

    /// A never-synced DB and a CRR DB without `shares`, each opened like the app's writer.
    #[cfg(feature = "sync")]
    fn plain_and_crr_dbs_without_shares() -> [(tempfile::TempDir, ManagedConn); 2] {
        let (dir, path) = temp_db();
        let plain = open_managed(&path).unwrap();
        run_migrations(plain.conn()).unwrap();
        plain.conn().execute_batch("DROP TABLE shares;").unwrap();
        [(dir, plain), crr_db_without_shares()]
    }

    /// `IF NOT EXISTS` matches on the name alone: an index of the same name on another table
    /// would turn the migration's CREATE INDEX into a no-op and leave its table without the
    /// index, recorded as done. The name is refused instead, before any DDL.
    #[cfg(feature = "sync")]
    #[test]
    fn create_sync_table_refuses_an_index_name_another_table_has() {
        for (_dir, conn) in &plain_and_crr_dbs_without_shares() {
            let conn = conn.conn();
            conn.execute_batch("CREATE INDEX idx_shares_folder ON folders(name);")
                .unwrap();
            let failures = SyncTableSetupFailures::new();
            let m = create_sync_table(990, "shares", SHARES_SQL);
            let err = apply_migration(conn, &m).expect_err("a name another table has");
            assert!(err.to_string().contains("Refusing to apply"), "{err}");
            assert!(
                !table_exists_for_test(conn, "shares"),
                "refused before any DDL"
            );
            assert!(run_migrations_list_with(conn, &[m], &failures)
                .unwrap()
                .is_empty());
            assert!(!recorded_versions(conn).contains(&990));
            assert_eq!(failures.tables(), vec!["shares"]);
        }
    }

    /// A run that can't finish a `CreateSyncTable` (here the rebuild refuses a non-TEXT
    /// primary key) reports its table for lane status and leaves it unrecorded, so the next
    /// launch tries again; the presence check doesn't record it, since the table isn't a CRR.
    #[cfg(feature = "sync")]
    #[test]
    fn a_failed_create_sync_table_is_reported_in_lane_status_and_not_recorded() {
        let (_dir, conn) = crr_db_without_shares();
        let conn = conn.conn();
        let m = || {
            create_sync_table(
                990,
                "shares",
                "CREATE TABLE IF NOT EXISTS shares (id INTEGER PRIMARY KEY, folder_id TEXT)",
            )
        };
        let failures = SyncTableSetupFailures::new();
        for _ in 0..2 {
            assert!(run_migrations_list_with(conn, &[m()], &failures)
                .unwrap()
                .is_empty());
            assert_eq!(failures.tables(), vec!["shares"]);
            assert!(!recorded_versions(conn).contains(&990));
            assert!(table_exists_for_test(conn, "shares"));
            assert!(!yapstack_sync::schema::is_crr(conn, "shares").unwrap());
            assert!(foreign_keys_on(conn));
        }
        // A later run that has nothing left to finish reports nothing.
        assert!(run_migrations_list_with(conn, &[], &failures)
            .unwrap()
            .is_empty());
        assert!(failures.tables().is_empty());
    }

    /// #133's presence check for a failed `CreateSyncTable`: its table and every index its
    /// SQL declares, and on a CRR DB the table must be a CRR with
    /// current triggers. Anything less keeps it pending.
    #[cfg(feature = "sync")]
    #[test]
    fn a_failed_create_sync_table_counts_as_landed_only_as_a_crr_with_its_indexes() {
        let present = |conn: &Connection| {
            let m = create_sync_table(990, "shares", SHARES_SQL);
            let ok = record_if_schema_present(conn, &m);
            forget_versions(conn, &[990]);
            ok
        };
        let (create, index) = SHARES_SQL.split_once(';').unwrap();

        let (_dir, conn) = crr_db_without_shares();
        let conn = conn.conn();
        assert!(!present(conn), "absent");
        conn.execute_batch(create).unwrap();
        conn.execute_batch(index).unwrap();
        assert!(!present(conn), "a plain table on a CRR DB doesn't sync");
        conn.execute_batch("DROP INDEX idx_shares_folder;").unwrap();
        yapstack_sync::schema::ensure_crr(conn, "shares").unwrap();
        assert!(!present(conn), "its index is missing");
        conn.execute_batch(index).unwrap();
        assert!(present(conn), "a CRR with its index");
        conn.execute_batch("ALTER TABLE shares ADD COLUMN extra TEXT;")
            .unwrap();
        assert!(!present(conn), "a bare ALTER leaves its triggers stale");

        // On a DB that never synced, the plain table with its index is what it creates.
        let (_dir, path) = temp_db();
        let plain = open_managed(&path).unwrap();
        let plain = plain.conn();
        run_migrations(plain).unwrap();
        assert!(present(plain));
        plain
            .execute_batch("DROP INDEX idx_shares_folder;")
            .unwrap();
        assert!(!present(plain), "its index is missing");
    }

    /// The objects that decide whether a failed `CreateSyncTable` landed are exactly what
    /// it creates: its table and its indexes.
    #[test]
    fn create_sync_table_effects_are_its_table_and_indexes() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch("DROP TABLE shares;").unwrap();
        let before = schema_snapshot(&conn);
        let m = create_sync_table(990, "shares", SHARES_SQL);
        apply_migration(&conn, &m).unwrap();
        let created: std::collections::BTreeSet<String> = schema_snapshot(&conn)
            .into_iter()
            .filter(|k| !before.contains(k) && !k.starts_with("column:"))
            .collect();
        let effects: std::collections::BTreeSet<String> =
            recordable_effects(&m).iter().map(render_effect).collect();
        assert_eq!(effects, created);
    }
}
