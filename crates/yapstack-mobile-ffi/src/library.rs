//! The iPhone's library: the desktop's `yapstack.db` schema, opened and
//! migrated here, read through `yapstack-library`. Writes live in `write.rs`.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};

use rusqlite::Connection;
use yapstack_library::{
    HitKind, Library, NotesQuery, SearchQuery, SessionQuery, SessionType, TranscriptQuery, View,
};

use crate::writer::Writer;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum LibraryError {
    #[error("{message}")]
    Failed { message: String },
}

impl LibraryError {
    pub(crate) fn new(message: impl ToString) -> Self {
        LibraryError::Failed {
            message: message.to_string(),
        }
    }
}

impl From<rusqlite::Error> for LibraryError {
    fn from(e: rusqlite::Error) -> Self {
        LibraryError::new(format!("The library database failed: {e}"))
    }
}

impl From<yapstack_library::Error> for LibraryError {
    fn from(e: yapstack_library::Error) -> Self {
        LibraryError::new(e)
    }
}

/// One session in the list.
#[derive(Debug, PartialEq, uniffi::Record)]
pub struct SessionRow {
    pub id: String,
    pub title: String,
    /// Seconds since 1970.
    pub started_at: i64,
    pub duration_seconds: Option<f64>,
    pub pinned: bool,
    /// Typed on the desktop rather than recorded.
    pub note_only: bool,
    pub preview: Option<String>,
}

/// The best match in one session, best session first.
#[derive(Debug, PartialEq, uniffi::Record)]
pub struct SearchMatch {
    pub session_id: String,
    pub snippet: String,
}

#[derive(Debug, PartialEq, uniffi::Record)]
pub struct TranscriptTurn {
    /// `m:ss` into the recording.
    pub at: String,
    pub speaker: String,
    pub text: String,
}

/// The library at one path. Most reads open their own read-only connection; every
/// write goes through the one [`Writer`], which also ran the migrations.
#[derive(uniffi::Object)]
pub struct LibraryDatabase {
    /// Held for writing only while the file is replaced.
    reader: RwLock<Library>,
    pub(crate) writer: Writer,
}

/// Search reaches sessions only. Dictations join the list with dictation history.
const SEARCH_KINDS: [HitKind; 3] = [HitKind::Transcript, HitKind::Note, HitKind::Title];
const SEARCH_LIMIT: u32 = 100;
const LIST_PAGE: u32 = 100;

#[uniffi::export]
impl LibraryDatabase {
    /// Opens the database at `path`, creating it and its folder if needed, and
    /// applies every migration it doesn't have yet. A library from before v33
    /// has its search index renumbered on a background thread afterwards.
    #[uniffi::constructor]
    pub fn open(path: String) -> Result<Arc<Self>, LibraryError> {
        Self::open_with(
            path,
            #[cfg(feature = "sync")]
            None,
        )
    }

    /// Every session, newest first.
    pub fn sessions(&self) -> Result<Vec<SessionRow>, LibraryError> {
        let reader = self.reader();
        let mut rows = Vec::new();
        let mut cursor = None;
        loop {
            let page = reader.list_sessions(
                &View::default(),
                &SessionQuery {
                    limit: Some(LIST_PAGE),
                    cursor,
                    ..Default::default()
                },
            )?;
            for card in page.items {
                rows.push(SessionRow {
                    started_at: unix_seconds(&card.start)?,
                    id: card.id,
                    title: card.title,
                    duration_seconds: card.duration_seconds,
                    pinned: card.pinned,
                    note_only: card.session_type == SessionType::NoteOnly,
                    preview: card.preview,
                });
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(rows),
            }
        }
    }

    /// Full-text search over transcripts, notes and titles, one match per
    /// session. Empty when the query has no searchable words.
    pub fn search(&self, query: String) -> Result<Vec<SearchMatch>, LibraryError> {
        let reader = self.reader();
        let page = match reader.search(
            &View::default(),
            &SearchQuery {
                query,
                kinds: SEARCH_KINDS.to_vec(),
                limit: Some(SEARCH_LIMIT),
                ..Default::default()
            },
        ) {
            Ok(page) => page,
            // Nothing to look for (only punctuation), as the desktop treats it.
            Err(yapstack_library::Error::Invalid(_)) => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut seen = HashSet::new();
        Ok(page
            .items
            .into_iter()
            .filter_map(|hit| {
                let id = hit.session_id?;
                seen.insert(id.clone()).then_some(SearchMatch {
                    session_id: id,
                    snippet: hit.snippet,
                })
            })
            .collect())
    }

    /// The whole transcript, as consecutive turns.
    pub fn transcript(&self, session_id: String) -> Result<Vec<TranscriptTurn>, LibraryError> {
        let reader = self.reader();
        let mut turns = Vec::new();
        let mut cursor = None;
        loop {
            let page = reader.transcript(
                &View::default(),
                &TranscriptQuery {
                    session_id: session_id.clone(),
                    cursor,
                    ..Default::default()
                },
            )?;
            turns.extend(page.turns.into_iter().map(|t| TranscriptTurn {
                at: t.at,
                speaker: t.speaker,
                text: t.text,
            }));
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(turns),
            }
        }
    }

    /// The session's notes as Markdown, or nothing when it has none.
    pub fn note_markdown(&self, session_id: String) -> Result<Option<String>, LibraryError> {
        let reader = self.reader();
        let mut markdown = String::new();
        let mut offset = 0;
        loop {
            let page = reader.notes(
                &View::default(),
                &NotesQuery {
                    session_ids: vec![session_id.clone()],
                    offset,
                    ..Default::default()
                },
            )?;
            let Some(note) = page.notes.into_iter().next() else {
                break;
            };
            markdown.push_str(&note.markdown);
            match note.next_offset {
                Some(next) => offset = next,
                None => break,
            }
        }
        Ok((!markdown.trim().is_empty()).then_some(markdown))
    }
}

impl LibraryDatabase {
    pub(crate) fn open_with(
        path: String,
        #[cfg(feature = "sync")] device_id: Option<String>,
    ) -> Result<Arc<Self>, LibraryError> {
        let path = Path::new(&path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(LibraryError::new)?;
        }
        #[cfg(feature = "sync")]
        crate::convert::clear_unfinished(path);
        let writer = Writer::open(
            path,
            #[cfg(feature = "sync")]
            device_id,
        )?;
        let renumber = {
            let conn = writer.lock()?;
            migrate(&conn, &yapstack_schema::migrations())?;
            #[cfg(feature = "sync")]
            crate::writer::create_sync_tables(&conn)?;
            yapstack_schema::search_index::needs_renumber(&conn)?
        };
        let db = Arc::new(LibraryDatabase {
            reader: RwLock::new(Library::new(path)),
            writer,
        });
        if renumber {
            let weak = Arc::downgrade(&db);
            // Search is complete meanwhile, only slower, so the open doesn't wait.
            let _ = std::thread::Builder::new()
                .name("search-renumber".into())
                .spawn(move || renumber_search(&weak));
        }
        Ok(db)
    }

    /// The library to read from. Hold it for the whole of a read that takes several steps.
    pub(crate) fn reader(&self) -> RwLockReadGuard<'_, Library> {
        self.reader.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for running reads to finish and holds new ones back.
    #[cfg(feature = "sync")]
    pub(crate) fn keep_readers_out(&self) -> std::sync::RwLockWriteGuard<'_, Library> {
        self.reader.write().unwrap_or_else(PoisonError::into_inner)
    }
}

fn unix_seconds(iso: &str) -> Result<i64, LibraryError> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .map(|t| t.timestamp())
        .map_err(|e| LibraryError::new(format!("unreadable session start {iso:?}: {e}")))
}

/// Rows renumbered per step, as the desktop's background renumbering takes.
const SEARCH_RENUMBER_ROWS: usize = 500;
/// The pause between steps, so other writes take the writer in between.
const SEARCH_RENUMBER_PAUSE: std::time::Duration = std::time::Duration::from_millis(30);

/// Moves the search rows a library had before v33 onto the v33 numbering
/// (ADR 0015), one step at a time, each holding the writer only for itself. It
/// stops when the work is done, the database closes, or a step fails; the next
/// open carries on from where it stopped.
fn renumber_search(db: &std::sync::Weak<LibraryDatabase>) {
    loop {
        let Some(db) = db.upgrade() else { return };
        let more = db.writer.in_turn(|conn| {
            Ok(yapstack_schema::search_index::renumber_step(
                conn,
                SEARCH_RENUMBER_ROWS,
            )?)
        });
        drop(db);
        match more {
            Ok(true) => std::thread::sleep(SEARCH_RENUMBER_PAUSE),
            Ok(false) | Err(_) => return,
        }
    }
}

/// The migration that adds `dictation_history.recording_device_type` (ADR 0017).
/// The phone labels the dictations it already has in the same transaction. They
/// are all its own: a library only syncs once every migration has run, so no other
/// device's row can be here yet.
const DEVICE_TYPE_VERSION: i64 = 38;

/// Applies the migrations `conn` hasn't recorded, with the runner the desktop uses.
/// The phone only ever opens databases this function created, so any failure
/// stops the open rather than being skipped as the desktop does for old dev
/// databases.
pub(crate) fn migrate(
    conn: &Connection,
    migrations: &[yapstack_schema::Migration],
) -> Result<(), LibraryError> {
    let newest = migrations.last().map_or(0, |m| m.version);
    let found = yapstack_schema::recorded_versions(conn)?.into_iter().max();
    if let Some(found) = found.filter(|v| *v > newest) {
        return Err(LibraryError::new(format!(
            "The library is at schema v{found}, newer than this version of YapStack \
             (v{newest}). Update YapStack to open it."
        )));
    }
    yapstack_schema::run_migrations(conn, migrations, &label_existing_dictations, |m, e| {
        Err(LibraryError::new(format!(
            "migration v{} ({}) failed: {e}",
            m.version, m.description
        )))
    })?;
    Ok(())
}

fn label_existing_dictations(
    conn: &Connection,
    m: &yapstack_schema::Migration,
) -> rusqlite::Result<()> {
    if m.version == DEVICE_TYPE_VERSION {
        conn.execute(
            "UPDATE dictation_history SET recording_device_type = ?1",
            [yapstack_schema::DeviceType::Iphone.as_str()],
        )?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn open_temp() -> (tempfile::TempDir, Arc<LibraryDatabase>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Library").join("yapstack.db");
        let path = path.to_string_lossy().into_owned();
        let db = LibraryDatabase::open(path.clone()).unwrap();
        // With `sync`, every test in this crate that starts here runs on a synced library.
        #[cfg(feature = "sync")]
        let db = {
            drop(db);
            crate::writer::tests::convert(path.as_ref());
            LibraryDatabase::open(path).unwrap()
        };
        (dir, db)
    }

    #[test]
    fn search_rows_from_before_v33_are_renumbered() {
        let (dir, db) = open_temp();
        db.insert_recorded_session(crate::write::RecordedSession {
            id: "a".into(),
            title: "Planning".into(),
            started_at: 1_796_392_800,
            duration_seconds: 60.0,
            pinned: false,
            segments: vec![crate::write::TranscriptSegment {
                id: "s1".into(),
                text: "the quarterly budget".into(),
                offset_seconds: 0.0,
                duration_seconds: 60.0,
            }],
        })
        .unwrap();
        // Put the row back in block 0, where a library from before v33 keeps it.
        db.writer
            .lock()
            .unwrap()
            .execute_batch(
                "DELETE FROM segments_fts WHERE segment_id = 's1'; \
                 INSERT INTO segments_fts (rowid, segment_id, session_id, text) \
                 VALUES (1, 's1', 'a', 'the quarterly budget');",
            )
            .unwrap();
        let path = dir.path().join("Library").join("yapstack.db");
        drop(db);

        // Opening it again renumbers in the background.
        let db = LibraryDatabase::open(path.to_string_lossy().into_owned()).unwrap();
        let needs =
            || yapstack_schema::search_index::needs_renumber(&db.writer.lock().unwrap()).unwrap();
        let started = std::time::Instant::now();
        while needs() {
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(db.search("quarterly".into()).unwrap().len(), 1);
    }

    #[test]
    fn open_creates_every_table_and_records_every_migration() {
        let (_dir, db) = open_temp();
        let conn = db.writer.lock().unwrap();
        let recorded: i64 = conn
            .query_row("SELECT COUNT(*) FROM _sqlx_migrations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(recorded as usize, yapstack_schema::migrations().len());
        for table in [
            "sessions",
            "segments",
            "notes",
            "dictation_history",
            "segments_fts",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "{table}");
        }
    }

    #[test]
    fn reopening_applies_nothing_twice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("yapstack.db")
            .to_string_lossy()
            .into_owned();
        drop(LibraryDatabase::open(path.clone()).unwrap());
        let db = LibraryDatabase::open(path).unwrap();
        assert!(db.sessions().unwrap().is_empty());
    }

    #[test]
    fn a_query_with_no_searchable_words_finds_nothing_quietly() {
        let (_dir, db) = open_temp();
        for query in ["", "   ", "  -- ", "\"\"", "?!", "\u{201C} \u{201D}"] {
            assert!(db.search(query.into()).unwrap().is_empty(), "{query:?}");
        }
    }

    #[test]
    fn a_newer_schema_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("yapstack.db")
            .to_string_lossy()
            .into_owned();
        let db = LibraryDatabase::open(path.clone()).unwrap();
        db.writer
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
                 VALUES (9999, 'future', 1, x'', 0)",
                [],
            )
            .unwrap();
        drop(db);
        let Err(err) = LibraryDatabase::open(path) else {
            panic!("opened a newer schema");
        };
        assert!(err.to_string().contains("v9999"), "{err}");
    }
}
