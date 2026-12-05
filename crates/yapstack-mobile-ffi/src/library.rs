//! The iPhone's library: the desktop's `yapstack.db` schema, opened and
//! migrated here, read through `yapstack-library`. Writes live in `write.rs`.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use yapstack_library::{
    HitKind, Library, NotesQuery, SearchQuery, SessionQuery, SessionType, TranscriptQuery, View,
};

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

/// The library at one path. Reads open their own read-only connection; writes
/// share the one connection that ran the migrations.
#[derive(uniffi::Object)]
pub struct LibraryDatabase {
    pub(crate) reader: Library,
    pub(crate) writer: Mutex<Connection>,
}

/// Search reaches sessions only. Dictations join the list with dictation history.
const SEARCH_KINDS: [HitKind; 3] = [HitKind::Transcript, HitKind::Note, HitKind::Title];
const SEARCH_LIMIT: u32 = 100;
const LIST_PAGE: u32 = 100;

#[uniffi::export]
impl LibraryDatabase {
    /// Opens the database at `path`, creating it and its folder if needed, and
    /// applies every migration it doesn't have yet.
    #[uniffi::constructor]
    pub fn open(path: String) -> Result<Arc<Self>, LibraryError> {
        let path = Path::new(&path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(LibraryError::new)?;
        }
        let mut conn = Connection::open(path)?;
        yapstack_schema::apply_pragmas(&conn)?;
        migrate(&mut conn)?;
        Ok(Arc::new(LibraryDatabase {
            reader: Library::new(path),
            writer: Mutex::new(conn),
        }))
    }

    /// Every session, newest first.
    pub fn sessions(&self) -> Result<Vec<SessionRow>, LibraryError> {
        let mut rows = Vec::new();
        let mut cursor = None;
        loop {
            let page = self.reader.list_sessions(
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
        if yapstack_library::fts::all_words(&query).is_none() {
            return Ok(Vec::new());
        }
        let page = self.reader.search(
            &View::default(),
            &SearchQuery {
                query,
                kinds: SEARCH_KINDS.to_vec(),
                limit: Some(SEARCH_LIMIT),
                ..Default::default()
            },
        )?;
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
        let mut turns = Vec::new();
        let mut cursor = None;
        loop {
            let page = self.reader.transcript(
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
        let mut markdown = String::new();
        let mut offset = 0;
        loop {
            let page = self.reader.notes(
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

/// The desktop's search rule: free text to the FTS5 `MATCH` expression every
/// word must satisfy. Exported so Swift can check it against the shared vectors.
#[uniffi::export]
pub fn fts_match(query: String) -> Option<String> {
    yapstack_library::fts::all_words(&query)
}

fn unix_seconds(iso: &str) -> Result<i64, LibraryError> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .map(|t| t.timestamp())
        .map_err(|e| LibraryError::new(format!("unreadable session start {iso:?}: {e}")))
}

/// Applies the migrations `conn` hasn't recorded, each in its own transaction
/// with its bookkeeping row, in the table shape the desktop keeps. The phone
/// only ever opens databases this function created, so any failure stops the
/// open rather than being skipped as the desktop's runner does for old dev
/// databases.
fn migrate(conn: &mut Connection) -> Result<(), LibraryError> {
    conn.execute_batch(yapstack_schema::SQLX_MIGRATIONS_DDL)?;
    let applied: HashSet<i64> = {
        let mut stmt = conn.prepare("SELECT version FROM _sqlx_migrations")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let newest = yapstack_schema::newest_version();
    if let Some(found) = applied.iter().copied().max().filter(|v| *v > newest) {
        return Err(LibraryError::new(format!(
            "The library is at schema v{found}, newer than this version of YapStack \
             (v{newest}). Update YapStack to open it."
        )));
    }
    for m in yapstack_schema::migrations() {
        if applied.contains(&m.version) {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(m.sql).map_err(|e| {
            LibraryError::new(format!(
                "migration v{} ({}) failed: {e}",
                m.version, m.description
            ))
        })?;
        tx.execute(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
             VALUES (?1, ?2, 1, x'', 0)",
            rusqlite::params![m.version, m.description],
        )?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn open_temp() -> (tempfile::TempDir, Arc<LibraryDatabase>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Library").join("yapstack.db");
        let db = LibraryDatabase::open(path.to_string_lossy().into_owned()).unwrap();
        (dir, db)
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

    #[test]
    fn fts_match_is_the_library_rule() {
        assert_eq!(
            fts_match("export format".into()).as_deref(),
            Some("\"export\"* \"format\"*")
        );
        assert_eq!(fts_match(" -- ".into()), None);
    }
}
