//! The phone's writes to the library, in the desktop's row shapes. Nothing
//! device-specific (audio paths, device ids) goes into these synced tables: a
//! recording's audio stays a device-local file named by its session id.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};
use yapstack_library::markdown::markdown_to_note_html;

use crate::library::{LibraryDatabase, LibraryError};

/// A finished recording and its transcript.
#[derive(Debug, uniffi::Record)]
pub struct RecordedSession {
    pub id: String,
    pub title: String,
    /// Seconds since 1970.
    pub started_at: i64,
    pub duration_seconds: f64,
    pub pinned: bool,
    pub segments: Vec<TranscriptSegment>,
}

#[derive(Debug, uniffi::Record)]
pub struct TranscriptSegment {
    pub id: String,
    pub text: String,
    pub offset_seconds: f64,
    pub duration_seconds: f64,
}

#[uniffi::export]
impl LibraryDatabase {
    /// Saves a finished recording with its segments in one transaction. Does
    /// nothing and returns false when the session is already saved, so a save
    /// interrupted after its commit can simply run again.
    pub fn insert_recorded_session(&self, session: RecordedSession) -> Result<bool, LibraryError> {
        self.writer.write(|tx| {
            let inserted = tx.execute(
                "INSERT INTO sessions (id, title, created_at, updated_at, source, status, \
             duration_seconds, total_segments, is_pinned, pinned_at, session_type) \
             VALUES (?1, ?2, datetime(?3, 'unixepoch'), datetime(?3, 'unixepoch'), 'MicOnly', \
             'completed', ?4, ?5, ?6, CASE WHEN ?6 THEN datetime('now') END, 'transcription') \
             ON CONFLICT(id) DO NOTHING",
                params![
                    session.id,
                    session.title,
                    session.started_at,
                    session.duration_seconds,
                    session.segments.len() as i64,
                    session.pinned,
                ],
            )?;
            if inserted == 0 {
                return Ok(false);
            }
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
                 chunk_duration_seconds, confidence, chunk_index) \
                 VALUES (?1, ?2, 'Mic', ?3, ?4, ?5, 1.0, ?6)",
                )?;
                for (index, segment) in session.segments.iter().enumerate() {
                    stmt.execute(params![
                        segment.id,
                        session.id,
                        segment.text,
                        segment.offset_seconds,
                        segment.duration_seconds,
                        index as i64,
                    ])?;
                }
            }
            Ok(true)
        })
    }

    /// Creates a typed note: a session with no recording, as the desktop's
    /// New note does. Returns its id.
    pub fn create_typed_note(&self, title: String) -> Result<String, LibraryError> {
        let id = uuid::Uuid::new_v4().to_string();
        self.writer.write(|tx| {
            tx.execute(
                "INSERT INTO sessions (id, title, source, status, session_type) \
             VALUES (?1, ?2, 'MicOnly', 'completed', 'manual')",
                params![id, title],
            )?;
            Ok(id)
        })
    }

    /// Renames the session, as the desktop's title edit does.
    pub fn rename_session(&self, session_id: String, title: String) -> Result<(), LibraryError> {
        self.writer.write(|tx| {
            tx.execute(
                "UPDATE sessions SET title = ?1, updated_at = datetime('now') WHERE id = ?2",
                params![title, session_id],
            )?;
            Ok(())
        })
    }

    /// Converts `markdown` to the desktop editor's HTML, resolving `[seg:ID]`
    /// references against the session's segments, and saves it as the note.
    /// Writes nothing and returns false when the stored note already holds
    /// that HTML. With `keep_previous_version`, the note it replaces is kept
    /// in `note_versions` first, as the desktop does before an AI rewrite.
    pub fn save_note_markdown(
        &self,
        session_id: String,
        markdown: String,
        keep_previous_version: bool,
    ) -> Result<bool, LibraryError> {
        self.writer.write(|tx| {
            require_session(tx, &session_id)?;
            let offsets: HashMap<String, f64> = {
                let mut stmt = tx.prepare(
                    "SELECT id, audio_offset_seconds FROM segments WHERE session_id = ?1",
                )?;
                let rows = stmt.query_map([&session_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            let html = markdown_to_note_html(&markdown, &|id| offsets.get(id).copied());
            let existing: Option<(String, String)> = tx
                .query_row(
                    "SELECT id, content FROM notes WHERE session_id = ?1",
                    [&session_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match existing {
                Some((_, content)) if content == html => return Ok(false),
                Some((note_id, content)) => {
                    if keep_previous_version && !content.is_empty() {
                        tx.execute(
                            "INSERT INTO note_versions (id, note_id, content) VALUES (?1, ?2, ?3)",
                            params![uuid::Uuid::new_v4().to_string(), note_id, content],
                        )?;
                    }
                    tx.execute(
                        "UPDATE notes SET content = ?1, updated_at = datetime('now') WHERE id = ?2",
                        params![html, note_id],
                    )?;
                }
                None => {
                    tx.execute(
                        "INSERT INTO notes (id, session_id, content) VALUES (?1, ?2, ?3)",
                        params![uuid::Uuid::new_v4().to_string(), session_id, html],
                    )?;
                }
            }
            Ok(true)
        })
    }

    /// Pins or unpins the session, as the desktop's pin toggle does.
    pub fn set_pinned(&self, session_id: String, pinned: bool) -> Result<(), LibraryError> {
        self.writer.write(|tx| {
            tx.execute(
                "UPDATE sessions SET is_pinned = ?1, \
                 pinned_at = CASE WHEN ?1 THEN datetime('now') END, \
                 updated_at = datetime('now') WHERE id = ?2",
                params![pinned, session_id],
            )?;
            Ok(())
        })
    }

    /// Deletes the session with everything that belongs to it. False when there was
    /// no such session. The rows are deleted one table at a time because a synced
    /// library has no foreign keys to do it, and each delete must reach other devices.
    pub fn delete_session(&self, session_id: String) -> Result<bool, LibraryError> {
        self.writer.write(|tx| {
            tx.execute(
                "DELETE FROM note_versions \
                 WHERE note_id IN (SELECT id FROM notes WHERE session_id = ?1)",
                [&session_id],
            )?;
            for table in SESSION_CHILDREN {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE session_id = ?1"),
                    [&session_id],
                )?;
            }
            Ok(tx.execute("DELETE FROM sessions WHERE id = ?1", [&session_id])? > 0)
        })
    }
}

/// Refuses what is about to be saved for a session that is gone, which would otherwise look
/// saved and then disappear. A synced library has no foreign key to do it.
pub(crate) fn require_session(conn: &Connection, id: &str) -> Result<(), LibraryError> {
    conn.query_row("SELECT 1 FROM sessions WHERE id = ?1", [id], |_| Ok(()))
        .optional()?
        .ok_or_else(session_missing)
}

pub(crate) fn session_missing() -> LibraryError {
    LibraryError::new("This session isn't in the library.")
}

/// The tables whose rows belong to one session.
pub(crate) const SESSION_CHILDREN: [&str; 6] = [
    "segments",
    "notes",
    "chat_messages",
    "session_folders",
    "session_tags",
    "session_audio_parts",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::open_temp;

    fn recording(id: &str, title: &str, started_at: i64, text: &str) -> RecordedSession {
        RecordedSession {
            id: id.into(),
            title: title.into(),
            started_at,
            duration_seconds: 42.5,
            pinned: false,
            segments: vec![TranscriptSegment {
                id: format!("{id}-seg"),
                text: text.into(),
                offset_seconds: 0.0,
                duration_seconds: 42.5,
            }],
        }
    }

    const DEC_4_2026_14H: i64 = 1_796_392_800;

    #[test]
    fn a_saved_recording_reads_back_through_the_library() {
        let (_dir, db) = open_temp();
        let mut session = recording(
            "a",
            "Budget review",
            DEC_4_2026_14H,
            "We agreed on the export format.",
        );
        session.pinned = true;
        assert!(db.insert_recorded_session(session).unwrap());

        let rows = db.sessions().unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(
            (row.id.as_str(), row.title.as_str(), row.started_at),
            ("a", "Budget review", DEC_4_2026_14H)
        );
        assert_eq!(row.duration_seconds, Some(42.5));
        assert!(row.pinned);
        assert!(!row.note_only);
        assert_eq!(
            row.preview.as_deref(),
            Some("We agreed on the export format.")
        );

        let turns = db.transcript("a".into()).unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].text, "We agreed on the export format.");
        assert_eq!(turns[0].at, "0:00");
    }

    #[test]
    fn the_desktop_row_shape_is_kept() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(recording("a", "T", DEC_4_2026_14H, "words"))
            .unwrap();
        let conn = db.writer.lock().unwrap();
        let row: (String, String, String, String, String, Option<String>, i64) = conn
            .query_row(
                "SELECT created_at, source, status, session_type, updated_at, wav_file_path, \
                 total_segments FROM sessions WHERE id = 'a'",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "2026-12-04 14:00:00".into(),
                "MicOnly".into(),
                "completed".into(),
                "transcription".into(),
                "2026-12-04 14:00:00".into(),
                None,
                1
            )
        );
        let source: String = conn
            .query_row("SELECT source FROM segments WHERE id = 'a-seg'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(source, "Mic");
    }

    #[test]
    fn saving_the_same_session_again_changes_nothing() {
        let (_dir, db) = open_temp();
        assert!(db
            .insert_recorded_session(recording("a", "First", DEC_4_2026_14H, "one"))
            .unwrap());
        assert!(!db
            .insert_recorded_session(recording("a", "Second", DEC_4_2026_14H, "two"))
            .unwrap());
        let rows = db.sessions().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "First");
        assert_eq!(db.transcript("a".into()).unwrap()[0].text, "one");
    }

    #[test]
    fn search_finds_transcripts_titles_and_notes_once_per_session() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(recording(
            "a",
            "Budget review",
            DEC_4_2026_14H,
            "The budget moves to March.",
        ))
        .unwrap();
        db.insert_recorded_session(recording(
            "b",
            "Standup",
            DEC_4_2026_14H + 60,
            "Nothing about money.",
        ))
        .unwrap();
        desktop_note(&db, "b", "<p>Ask about the <strong>budget</strong></p>");

        let hits = db.search("budget".into()).unwrap();
        let mut ids: Vec<&str> = hits.iter().map(|h| h.session_id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["a", "b"]);
        assert!(hits
            .iter()
            .all(|h| h.snippet.to_lowercase().contains("budget")));

        assert!(db.search("march".into()).unwrap()[0].session_id == "a");
        assert!(db.search("  -- ".into()).unwrap().is_empty());
        assert!(db.search("zebra".into()).unwrap().is_empty());
    }

    #[test]
    fn a_desktop_note_reads_back_as_markdown() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(recording("a", "T", DEC_4_2026_14H, "words"))
            .unwrap();
        assert_eq!(db.note_markdown("a".into()).unwrap(), None);
        desktop_note(
            &db,
            "a",
            "<h2>Plan</h2><ul><li><p>Ship Monday</p></li></ul>",
        );
        assert_eq!(
            db.note_markdown("a".into()).unwrap().as_deref(),
            Some("## Plan\n\n- Ship Monday")
        );
    }

    #[test]
    fn pin_and_unpin() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(recording("a", "T", DEC_4_2026_14H, "words"))
            .unwrap();
        db.set_pinned("a".into(), true).unwrap();
        assert!(db.sessions().unwrap()[0].pinned);
        db.set_pinned("a".into(), false).unwrap();
        assert!(!db.sessions().unwrap()[0].pinned);
        let pinned_at: Option<String> = db
            .writer
            .lock()
            .unwrap()
            .query_row("SELECT pinned_at FROM sessions WHERE id = 'a'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(pinned_at, None);
    }

    #[test]
    fn delete_takes_segments_notes_and_search_with_it() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(recording("a", "Budget", DEC_4_2026_14H, "budget words"))
            .unwrap();
        desktop_note(&db, "a", "<p>budget note</p>");
        assert!(db.delete_session("a".into()).unwrap());
        assert!(!db.delete_session("a".into()).unwrap());
        assert!(db.sessions().unwrap().is_empty());
        assert!(db.search("budget".into()).unwrap().is_empty());
        let conn = db.writer.lock().unwrap();
        for table in ["segments", "notes", "segments_fts", "notes_fts"] {
            let n: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "{table}");
        }
    }

    #[test]
    fn a_failed_save_leaves_nothing_behind() {
        let (_dir, db) = open_temp();
        let mut session = recording("a", "T", DEC_4_2026_14H, "one");
        // A duplicate segment id fails the second insert, inside the transaction.
        session.segments.push(TranscriptSegment {
            id: "a-seg".into(),
            text: "two".into(),
            offset_seconds: 1.0,
            duration_seconds: 1.0,
        });
        assert!(db.insert_recorded_session(session).is_err());
        assert!(db.sessions().unwrap().is_empty());
        assert!(db
            .insert_recorded_session(recording("a", "T", DEC_4_2026_14H, "one"))
            .unwrap());
    }

    /// A note as the desktop's editor writes it: its HTML, straight into `notes`.
    fn desktop_note(db: &LibraryDatabase, session: &str, html: &str) {
        db.writer
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO notes (id, session_id, content) VALUES (?1, ?2, ?3)",
                params![uuid::Uuid::new_v4().to_string(), session, html],
            )
            .unwrap();
    }

    fn note_row(db: &LibraryDatabase, session: &str) -> (String, i64) {
        let conn = db.writer.lock().unwrap();
        let content: String = conn
            .query_row(
                "SELECT content FROM notes WHERE session_id = ?1",
                [session],
                |r| r.get(0),
            )
            .unwrap();
        let versions: i64 = conn
            .query_row("SELECT COUNT(*) FROM note_versions", [], |r| r.get(0))
            .unwrap();
        (content, versions)
    }

    #[test]
    fn a_typed_note_is_a_manual_session() {
        let (_dir, db) = open_temp();
        let id = db.create_typed_note("Untitled Note".into()).unwrap();
        assert!(uuid::Uuid::parse_str(&id).is_ok());
        let rows = db.sessions().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Untitled Note");
        assert!(rows[0].note_only);
        let (source, status): (String, String) = db
            .writer
            .lock()
            .unwrap()
            .query_row(
                "SELECT source, status FROM sessions WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((source.as_str(), status.as_str()), ("MicOnly", "completed"));

        db.rename_session(id.clone(), "Groceries".into()).unwrap();
        assert_eq!(db.sessions().unwrap()[0].title, "Groceries");
    }

    #[test]
    fn markdown_notes_save_as_desktop_html_and_read_back() {
        let (_dir, db) = open_temp();
        let id = db.create_typed_note("Plan".into()).unwrap();
        let md = "## Plan\n\n- [x] Ship **Friday**\n- [ ] Tell [Sam](mailto:sam@example.com)";
        assert!(db.save_note_markdown(id.clone(), md.into(), true).unwrap());
        let (html, versions) = note_row(&db, &id);
        assert!(
            html.starts_with("<h2>Plan</h2><ul data-type=\"taskList\">"),
            "{html}"
        );
        // A new note has nothing to keep.
        assert_eq!(versions, 0);
        assert_eq!(db.note_markdown(id.clone()).unwrap().as_deref(), Some(md));
        assert_eq!(db.search("friday".into()).unwrap()[0].session_id, id);
    }

    #[test]
    fn unchanged_markdown_writes_nothing() {
        let (_dir, db) = open_temp();
        let id = db.create_typed_note("T".into()).unwrap();
        assert!(db
            .save_note_markdown(id.clone(), "One *two*".into(), false)
            .unwrap());
        let stamp = |db: &LibraryDatabase| -> String {
            db.writer
                .lock()
                .unwrap()
                .query_row("SELECT updated_at FROM notes", [], |r| r.get(0))
                .unwrap()
        };
        db.writer
            .lock()
            .unwrap()
            .execute("UPDATE notes SET updated_at = '2000-01-01 00:00:00'", [])
            .unwrap();
        assert!(!db
            .save_note_markdown(id.clone(), "One *two*".into(), true)
            .unwrap());
        assert_eq!(stamp(&db), "2000-01-01 00:00:00");
        assert_eq!(note_row(&db, &id).1, 0);
    }

    #[test]
    fn the_replaced_note_is_kept_as_a_version_when_asked() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(recording("a", "T", DEC_4_2026_14H, "words"))
            .unwrap();
        let desktop = "<p>From the <u>desktop</u></p>";
        desktop_note(&db, "a", desktop);
        assert!(db
            .save_note_markdown("a".into(), "From the phone".into(), true)
            .unwrap());
        assert!(db
            .save_note_markdown("a".into(), "From the phone, again".into(), false)
            .unwrap());
        let (html, versions) = note_row(&db, "a");
        assert_eq!(html, "<p>From the phone, again</p>");
        assert_eq!(versions, 1);
        let kept: String = db
            .writer
            .lock()
            .unwrap()
            .query_row("SELECT content FROM note_versions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, desktop);
    }

    #[test]
    fn references_resolve_against_the_sessions_segments() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(recording("a", "T", DEC_4_2026_14H, "words"))
            .unwrap();
        db.save_note_markdown(
            "a".into(),
            "See [seg:a-seg] and [seg:elsewhere]".into(),
            false,
        )
        .unwrap();
        let (html, _) = note_row(&db, "a");
        assert!(
            html.contains("data-segment-id=\"a-seg\" data-timestamp=\"0:00\""),
            "{html}"
        );
        assert!(
            html.contains("data-segment-id=\"elsewhere\" data-timestamp=\"\""),
            "{html}"
        );
        assert_eq!(
            db.note_markdown("a".into()).unwrap().as_deref(),
            Some("See [seg:a-seg] and [seg:elsewhere]")
        );
    }
}
