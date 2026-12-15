//! A library on disk built from the real migrations (FTS tables and triggers
//! included), plus terse row writers for tests. Timestamps are the app's
//! `YYYY-MM-DD HH:MM:SS` UTC text.

use std::path::PathBuf;

use rusqlite::{params, Connection};
use tempfile::TempDir;

use crate::Library;

pub struct Fixture {
    dir: TempDir,
    conn: Connection,
}

impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}

impl Fixture {
    /// An empty library with every migration applied and recorded, as the app
    /// leaves it.
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let conn = Connection::open(dir.path().join("yapstack.db")).expect("open fixture");
        yapstack_schema::apply_pragmas(&conn).expect("pragmas");
        conn.execute_batch(yapstack_schema::SQLX_MIGRATIONS_DDL)
            .expect("bookkeeping table");
        for m in yapstack_schema::migrations() {
            conn.execute_batch(m.sql)
                .unwrap_or_else(|e| panic!("migration v{} failed: {e}", m.version));
            conn.execute(
                "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
                 VALUES (?1, ?2, 1, x'', 0)",
                params![m.version, m.description],
            )
            .expect("record migration");
        }
        Fixture { dir, conn }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.path().join("yapstack.db")
    }

    pub fn library(&self) -> Library {
        Library::new(self.path())
    }

    /// The writable connection that seeds the fixture.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn exec(&self, sql: &str) {
        self.conn.execute_batch(sql).expect(sql);
    }

    /// Puts every transcript back in the search index the way v12 to v32 kept
    /// it: numbered in writing order, hidden segments included.
    pub fn as_before_v33(&self) {
        self.exec(
            "DELETE FROM segments_fts; DELETE FROM segments_fts_blocks; \
             INSERT INTO segments_fts (segment_id, session_id, text) \
             SELECT id, session_id, text FROM segments WHERE deleted_at IS NULL;",
        );
    }

    /// A finished recording that started at `start` and ran `duration` seconds.
    pub fn recorded(&self, id: &str, title: &str, start: &str, duration: f64) {
        self.conn
            .execute(
                "INSERT INTO sessions (id, title, created_at, updated_at, source, status, \
                 session_type, duration_seconds) \
                 VALUES (?1, ?2, ?3, ?3, 'Mixed', 'completed', 'transcription', ?4)",
                params![id, title, start, duration],
            )
            .expect("insert recorded session");
    }

    pub fn note_only(&self, id: &str, title: &str, start: &str) {
        self.conn
            .execute(
                "INSERT INTO sessions (id, title, created_at, updated_at, source, status, session_type) \
                 VALUES (?1, ?2, ?3, ?3, 'MicOnly', 'completed', 'manual')",
                params![id, title, start],
            )
            .expect("insert note-only session");
    }

    /// `source` is `Mic` or `System`; `speaker` is the diarization cluster.
    pub fn segment(
        &self,
        session: &str,
        id: &str,
        source: &str,
        speaker: Option<i64>,
        offset: f64,
        text: &str,
    ) {
        self.conn
            .execute(
                "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
                 chunk_duration_seconds, speaker_id) VALUES (?1, ?2, ?3, ?4, ?5, 5.0, ?6)",
                params![id, session, source, text, offset, speaker],
            )
            .expect("insert segment");
    }

    /// The note is stamped with its session's `updated_at`, so tests never
    /// depend on the day they run. The session must exist.
    pub fn note(&self, session: &str, html: &str) {
        self.conn
            .execute(
                "INSERT INTO notes (id, session_id, content, updated_at) \
                 SELECT 'note-' || ?1, ?1, ?2, updated_at FROM sessions WHERE id = ?1",
                params![session, html],
            )
            .expect("insert note");
    }

    pub fn folder(&self, id: &str, name: &str, parent: Option<&str>) {
        self.conn
            .execute(
                "INSERT INTO folders (id, name, parent_id) VALUES (?1, ?2, ?3)",
                params![id, name, parent],
            )
            .expect("insert folder");
    }

    pub fn file(&self, session: &str, folder: &str) {
        self.conn
            .execute(
                "INSERT INTO session_folders (session_id, folder_id) VALUES (?1, ?2)",
                params![session, folder],
            )
            .expect("file session");
    }

    pub fn tag(&self, session: &str, name: &str) {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO tags (id, name) VALUES ('tag-' || lower(?1), ?1)",
                params![name],
            )
            .expect("insert tag");
        self.conn
            .execute(
                "INSERT INTO session_tags (session_id, tag_id) VALUES (?1, 'tag-' || lower(?2))",
                params![session, name],
            )
            .expect("tag session");
    }

    /// `action` is `paste`, `clipboard` or `new-note`. The slot is `Quick`.
    pub fn dictation(&self, id: &str, action: &str, at: &str, output: &str, heard: &str) {
        self.conn
            .execute(
                "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, \
                 output_action, created_at) VALUES (?1, 'slot-quick', 'Quick', ?2, ?3, ?4, ?5)",
                params![id, heard, output, action, at],
            )
            .expect("insert dictation");
    }
}

/// A library of `sessions` recorded sessions spread over the last 60 days,
/// ten segments each, plus one session `big` from two days ago with
/// `big_segments` segments. Every other session has a note and a dictation;
/// "budget" is common, "export format" rare.
pub fn seed_large(fx: &Fixture, sessions: usize, big_segments: usize) {
    let tx = fx.conn.unchecked_transaction().expect("begin");
    let mut session = tx
        .prepare(
            "INSERT INTO sessions (id, title, created_at, updated_at, source, status, session_type, \
             duration_seconds) VALUES (?1, ?2, datetime('now', ?3), datetime('now', ?3), 'Mixed', \
             'completed', 'transcription', ?4)",
        )
        .unwrap();
    let mut segment = tx
        .prepare(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
             chunk_duration_seconds, speaker_id) VALUES (?1, ?2, ?3, ?4, ?5, 5.0, ?6)",
        )
        .unwrap();
    let mut note = tx
        .prepare("INSERT INTO notes (id, session_id, content) VALUES ('note-' || ?1, ?1, ?2)")
        .unwrap();
    let mut dictation = tx
        .prepare(
            "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, \
             output_action, created_at) VALUES (?1, 'slot-quick', 'Quick', ?2, ?2, ?3, datetime('now', ?4))",
        )
        .unwrap();
    let line = |i: usize| {
        let topic = if i.is_multiple_of(97) {
            "the export format"
        } else {
            "the budget"
        };
        format!("Segment {i} talks about {topic} and what we ship next quarter.")
    };
    let mut add = |id: &str, ago_minutes: usize, count: usize| {
        let ago = format!("-{ago_minutes} minutes");
        session
            .execute(params![
                id,
                format!("Meeting {id}"),
                ago,
                count as f64 * 5.0
            ])
            .unwrap();
        for i in 0..count {
            let (source, speaker) = match i % 3 {
                0 => ("Mic", None),
                1 => ("System", Some(0)),
                _ => ("System", Some(1)),
            };
            segment
                .execute(params![
                    format!("{id}-{i}"),
                    id,
                    source,
                    line(i),
                    i as f64 * 5.0,
                    speaker
                ])
                .unwrap();
        }
    };
    add("big", 2 * 24 * 60, big_segments);
    for n in 0..sessions {
        let id = format!("s{n:05}");
        let ago = n * 60 * 24 * 60 / sessions.max(1);
        add(&id, ago, 10);
        if n % 2 == 0 {
            note.execute(params![
                id,
                format!("<p>Notes on the <strong>budget</strong> for {id}</p>")
            ])
            .unwrap();
            let action = if n % 4 == 0 { "new-note" } else { "paste" };
            dictation
                .execute(params![
                    format!("d{n:05}"),
                    line(n),
                    action,
                    format!("-{ago} minutes")
                ])
                .unwrap();
        }
    }
    drop((session, segment, note, dictation));
    tx.commit().expect("commit");
}
