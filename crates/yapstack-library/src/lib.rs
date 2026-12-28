// SPDX-License-Identifier: AGPL-3.0-only
//! Read-only queries over the local YapStack library (`yapstack.db`).
//!
//! [`Library`] is for processes other than the desktop app (ADR 0009). Every call opens
//! its own read-only connection, applies the caller's [`View`] inside the SQL,
//! returns a bounded result, and drops the connection before returning. The app
//! passes its own connection to [`search`], [`stats`], [`conversation`] and
//! [`copied_lines`].

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::Serialize;

pub mod agents;
pub mod connections;
pub mod conversation;
pub mod copied_lines;
mod dictations;
mod excerpt;
#[cfg(any(test, feature = "fixture"))]
pub mod fixture;
mod fts;
pub mod markdown;
mod notes;
mod search;
mod sessions;
pub mod speakers;
mod sql;
pub mod stats;
mod status;
pub mod time;
mod transcript;
mod view;

pub use yapstack_schema::paths;

pub use agents::{Access, Off};
pub use dictations::{Dictation, DictationAction, DictationQuery};
pub use notes::{Note, NotesPage, NotesQuery};
pub use search::{search, HitKind, Matched, SearchHit, SearchQuery};
pub use sessions::{SessionCard, SessionQuery, SessionStatus, SessionType};
pub use status::Status;
pub use time::{Order, Window};
pub use transcript::{SpeakerFilter, SpeakerTime, TranscriptPage, TranscriptQuery, Turn};
pub use view::View;

/// How long a call waits on a writer's lock before giving up. Shorter than the
/// app's own timeout: an agent call should fail fast rather than stall.
const BUSY_TIMEOUT: Duration = Duration::from_secs(2);

/// The whole call's time budget. A progress handler interrupts any statement
/// still running past it, so a pathological query can't hang the client or
/// hold a read transaction that pins the WAL.
const CALL_BUDGET: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("There is no YapStack library at {0} yet. Open YapStack once to create it.")]
    NoLibrary(PathBuf),
    #[error("YapStack is updating its database. Try again in a minute.")]
    Updating,
    #[error(
        "YapStack's database is older than this reader. Open YapStack once to finish updating."
    )]
    SchemaTooOld,
    #[error("YapStack's database is newer than this reader. Restart your AI app after updating YapStack.")]
    SchemaTooNew,
    #[error("The query took too long. Narrow the time window or the search.")]
    TimedOut,
    /// A bad argument. The message says what is valid.
    #[error("{0}")]
    Invalid(String),
    /// The item doesn't exist or is outside this view; the two read the same.
    #[error("{0}")]
    NotFound(String),
    #[error("Reading the YapStack library failed: {0}")]
    Sqlite(rusqlite::Error),
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::OperationInterrupted) => Error::TimedOut,
            _ => Error::Sqlite(e),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// One page of a list. `next_cursor` is opaque: pass it back unchanged to get
/// the next page.
#[derive(Debug, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl<T> Page<T> {
    /// `items` holds up to `limit + 1` rows; the extra row only proves there is
    /// another page.
    fn from_overfetch(mut items: Vec<T>, limit: u32, cursor_of: impl Fn(&T) -> String) -> Self {
        let more = items.len() > limit as usize;
        items.truncate(limit as usize);
        let next_cursor = if more {
            items.last().map(cursor_of)
        } else {
            None
        };
        Page {
            items,
            more,
            next_cursor,
        }
    }
}

/// A requested page size, checked against the tool's maximum.
fn page_size(requested: Option<u32>, default: u32, max: u32) -> Result<u32> {
    match requested {
        None => Ok(default),
        Some(n) if (1..=max).contains(&n) => Ok(n),
        Some(n) => Err(Error::Invalid(format!(
            "limit {n} is out of range; use 1 to {max}"
        ))),
    }
}

fn bad_cursor() -> Error {
    Error::Invalid("cursor is not one this server issued; pass next_cursor back unchanged".into())
}

/// The library at one database path. Holds no connection: each query opens
/// its own and drops it before returning.
#[derive(Clone, Debug)]
pub struct Library {
    db_path: PathBuf,
}

impl Library {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        Library {
            db_path: db_path.into(),
        }
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn updating(&self) -> bool {
        self.db_path
            .with_file_name(paths::CUTOVER_JOURNAL_FILE)
            .exists()
    }

    fn open(&self) -> Result<Connection> {
        // The cutover renames the file away before it renames the new one in,
        // so the journal check comes first.
        if self.updating() {
            return Err(Error::Updating);
        }
        // A cutover can start between that check and the first read. The first
        // read takes the lock the cutover waits on before it swaps the file, so
        // once it is done, a journal that is still missing means this call can
        // finish on the file it has open. Anything that fails while the journal
        // is there failed because of the swap.
        match self.open_unchecked() {
            _ if self.updating() => Err(Error::Updating),
            opened => opened,
        }
    }

    fn open_unchecked(&self) -> Result<Connection> {
        if !self.db_path.is_file() {
            return Err(Error::NoLibrary(self.db_path.clone()));
        }
        let conn = yapstack_schema::open_read_only(&self.db_path).map_err(|e| match e {
            yapstack_schema::OpenError::SchemaTooNew { .. } => Error::SchemaTooNew,
            yapstack_schema::OpenError::Sqlite(e) => Error::from(e),
        })?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        let version: Option<i64> =
            conn.query_row("SELECT MAX(version) FROM _sqlx_migrations", [], |r| {
                r.get(0)
            })?;
        if version.unwrap_or(0) < yapstack_schema::newest_version() {
            return Err(Error::SchemaTooOld);
        }
        let deadline = Instant::now() + CALL_BUDGET;
        conn.progress_handler(10_000, Some(move || Instant::now() > deadline));
        Ok(conn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;

    #[test]
    fn missing_database_reads_as_no_library() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::new(dir.path().join("yapstack.db"));
        assert!(matches!(lib.open(), Err(Error::NoLibrary(_))));
    }

    #[test]
    fn cutover_journal_blocks_the_open() {
        let fx = Fixture::new();
        std::fs::write(fx.path().with_file_name(paths::CUTOVER_JOURNAL_FILE), b"{}").unwrap();
        assert!(matches!(fx.library().open(), Err(Error::Updating)));
        // Mid-swap, the old file is already renamed away.
        let mid_swap = Library::new(fx.path().with_file_name("renamed-away.db"));
        assert!(matches!(mid_swap.open(), Err(Error::Updating)));
    }

    #[test]
    fn older_schema_asks_to_open_the_app() {
        let fx = Fixture::new();
        fx.conn()
            .execute(
                "DELETE FROM _sqlx_migrations WHERE version = ?1",
                [yapstack_schema::newest_version()],
            )
            .unwrap();
        assert!(matches!(fx.library().open(), Err(Error::SchemaTooOld)));
    }

    /// Every query, run against a library whose app is closed.
    fn run_every_query(lib: &Library, view: &View) {
        let window = Window::when("last 7 days", &chrono::Local::now()).unwrap();
        let sessions = lib.list_sessions(view, &SessionQuery::default()).unwrap();
        lib.list_sessions(
            view,
            &SessionQuery {
                window: Some(window.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let first = sessions
            .items
            .first()
            .map(|c| c.id.clone())
            .unwrap_or_default();
        for query in ["export format", "budget", "zzz nothing"] {
            lib.search(
                view,
                &SearchQuery {
                    query: query.into(),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        lib.transcript(
            view,
            &TranscriptQuery {
                session_id: first.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        lib.notes(
            view,
            &NotesQuery {
                session_ids: vec![first],
                ..Default::default()
            },
        )
        .unwrap();
        lib.dictations(
            view,
            &DictationQuery {
                window: Some(window),
                ..Default::default()
            },
        )
        .unwrap();
        lib.status(view).unwrap();
    }

    #[test]
    fn queries_leave_a_closed_library_byte_identical() {
        let fx = Fixture::new();
        crate::fixture::seed_large(&fx, 50, 200);
        fx.exec("PRAGMA wal_checkpoint(TRUNCATE);");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        std::fs::copy(fx.path(), &path).unwrap();
        let wal = path.with_file_name("yapstack.db-wal");
        let before = std::fs::read(&path).unwrap();

        let all = View {
            dictations_sent_elsewhere: true,
            raw_dictation_text: true,
            ..View::default()
        };
        run_every_query(&Library::new(&path), &all);

        assert!(
            std::fs::read(&path).unwrap() == before,
            "yapstack.db changed"
        );
        let wal_len = std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
        assert_eq!(wal_len, 0, "a reader wrote to the WAL");
    }

    #[test]
    fn statements_past_the_budget_are_interrupted() {
        let fx = Fixture::new();
        let conn = fx.library().open().unwrap();
        let start = Instant::now();
        let err = conn
            .query_row(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) \
                 SELECT COUNT(*) FROM n",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_err();
        assert!(matches!(Error::from(err), Error::TimedOut));
        assert!(start.elapsed() < CALL_BUDGET + Duration::from_secs(2));
    }
}
