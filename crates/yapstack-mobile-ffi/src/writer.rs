//! The one way the phone writes its library. A library turned into a synced database
//! (`docs/SYNC_SPEC.md` §4) is written through cr-sqlite, which notes each change for the
//! other devices; without it SQLite refuses the write. Any other library is plain SQLite and
//! never meets cr-sqlite, which adds its own tables to every database it opens.

use std::ops::Deref;
use std::path::Path;
#[cfg(feature = "sync")]
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::library::LibraryError;

pub(crate) struct Writer {
    conn: Mutex<WriterConnection>,
    #[cfg(feature = "sync")]
    path: PathBuf,
    #[cfg(feature = "sync")]
    device_id: Option<String>,
}

pub(crate) enum WriterConnection {
    Plain(Connection),
    #[cfg(feature = "sync")]
    Synced(yapstack_sync::CrsqlDb),
    /// The library's file is closed, to be replaced. This is an empty database in memory.
    #[cfg(feature = "sync")]
    Closed(Connection),
}

impl Deref for WriterConnection {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        match self {
            WriterConnection::Plain(conn) => conn,
            #[cfg(feature = "sync")]
            WriterConnection::Synced(db) => db.conn(),
            #[cfg(feature = "sync")]
            WriterConnection::Closed(conn) => conn,
        }
    }
}

impl WriterConnection {
    fn open(
        path: &Path,
        #[cfg(feature = "sync")] device_id: Option<&str>,
    ) -> Result<Self, LibraryError> {
        let conn = Connection::open(path)?;
        #[cfg(feature = "sync")]
        if is_synced(&conn)? {
            drop(conn);
            let db = yapstack_sync::device::open_on_device(path, device_id)?;
            yapstack_schema::apply_pragmas(db.conn())?;
            return Ok(WriterConnection::Synced(db));
        }
        yapstack_schema::apply_pragmas(&conn)?;
        Ok(WriterConnection::Plain(conn))
    }

    /// Closes the library's file. The next [`Writer::lock`] opens it again.
    #[cfg(feature = "sync")]
    pub(crate) fn close(&mut self) -> Result<(), LibraryError> {
        *self = WriterConnection::Closed(Connection::open_in_memory()?);
        Ok(())
    }
}

impl Writer {
    /// `device_id` is an id that stays on this phone, or nothing when it can't be read.
    pub(crate) fn open(
        path: &Path,
        #[cfg(feature = "sync")] device_id: Option<String>,
    ) -> Result<Self, LibraryError> {
        let conn = WriterConnection::open(
            path,
            #[cfg(feature = "sync")]
            device_id.as_deref(),
        )?;
        Ok(Writer {
            conn: Mutex::new(conn),
            #[cfg(feature = "sync")]
            path: path.to_path_buf(),
            #[cfg(feature = "sync")]
            device_id,
        })
    }

    /// The writer's connection, for reading and for work done before the library is in use.
    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, WriterConnection>, LibraryError> {
        #[cfg_attr(not(feature = "sync"), allow(unused_mut))]
        let mut conn = self.conn.lock().map_err(|_| {
            LibraryError::new("The library database is unavailable after an earlier failure.")
        })?;
        #[cfg(feature = "sync")]
        if matches!(*conn, WriterConnection::Closed(_)) {
            *conn = WriterConnection::open(&self.path, self.device_id())?;
        }
        Ok(conn)
    }

    /// Runs `work` with this process's turn to write, for work with transactions of its own.
    /// Everything else uses [`Writer::write`].
    pub(crate) fn in_turn<T>(
        &self,
        work: impl FnOnce(&Connection) -> Result<T, LibraryError>,
    ) -> Result<T, LibraryError> {
        // Before the lock: sync's own connection takes turns with this one.
        #[cfg(feature = "sync")]
        let _turn = yapstack_common::write_turnstile::WriteTurnstile::process().acquire();
        work(&*self.lock()?)
    }

    /// Runs `work` in one transaction, saved only if it succeeds.
    pub(crate) fn write<T>(
        &self,
        work: impl FnOnce(&Transaction) -> Result<T, LibraryError>,
    ) -> Result<T, LibraryError> {
        self.in_turn(|conn| {
            let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
            let done = work(&tx)?;
            tx.commit()?;
            Ok(done)
        })
    }
}

#[cfg(feature = "sync")]
impl Writer {
    pub(crate) fn device_id(&self) -> Option<&str> {
        self.device_id.as_deref()
    }

    /// Runs `work` while nothing else can write. If it closes the library to replace the file,
    /// the library is opened again afterwards. Should that fail, the next use tries again, and
    /// the result here is still that of `work`.
    pub(crate) fn while_held<T>(
        &self,
        work: impl FnOnce(&mut WriterConnection) -> Result<T, LibraryError>,
    ) -> Result<T, LibraryError> {
        let _turn = yapstack_common::write_turnstile::WriteTurnstile::process().acquire();
        let done = work(&mut *self.lock()?);
        drop(self.lock());
        done
    }
}

#[cfg(feature = "sync")]
pub(crate) fn is_synced(conn: &Connection) -> Result<bool, LibraryError> {
    Ok(yapstack_sync::schema::is_crr(conn, "sessions")?)
}

/// Creates the tables sync keeps for itself, in a synced library only. Done as it opens
/// because a save can fail if the list of tables changes under it.
#[cfg(feature = "sync")]
pub(crate) fn create_sync_tables(conn: &Connection) -> Result<(), LibraryError> {
    if is_synced(conn)? {
        yapstack_sync::schema::ensure_local_tables(conn)?;
    }
    Ok(())
}

#[cfg(feature = "sync")]
impl From<yapstack_sync::SyncError> for LibraryError {
    fn from(e: yapstack_sync::SyncError) -> Self {
        LibraryError::new(format!("The library database failed: {e}"))
    }
}

#[cfg(all(test, feature = "sync"))]
pub(crate) mod tests {
    use super::*;
    use crate::library::tests::open_temp;
    use crate::library::{migrate, LibraryDatabase};
    use crate::write::{RecordedSession, TranscriptSegment};

    /// Turns the library at `path` into a synced database.
    pub(crate) fn convert(path: &Path) {
        let db = yapstack_sync::CrsqlDb::open(path).unwrap();
        yapstack_sync::schema::crr_migrate(db.conn()).unwrap();
    }

    pub(crate) fn recording(id: &str) -> RecordedSession {
        RecordedSession {
            id: id.into(),
            title: "Planning".into(),
            started_at: 1_796_392_800,
            duration_seconds: 60.0,
            pinned: false,
            segments: vec![TranscriptSegment {
                id: format!("{id}-seg"),
                text: "the quarterly budget".into(),
                offset_seconds: 0.0,
                duration_seconds: 60.0,
            }],
        }
    }

    pub(crate) fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// The tables with changes to send since `version`.
    fn changed_tables(conn: &Connection, version: i64) -> Vec<String> {
        conn.prepare(
            "SELECT DISTINCT \"table\" FROM crsql_changes WHERE db_version > ?1 ORDER BY 1",
        )
        .unwrap()
        .query_map([version], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    }

    #[test]
    fn a_library_that_never_synced_stays_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        let open = || LibraryDatabase::open(path.to_string_lossy().into_owned()).unwrap();
        let schema = |db: &LibraryDatabase| -> Vec<String> {
            db.writer
                .lock()
                .unwrap()
                .prepare("SELECT name FROM sqlite_master ORDER BY 1")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let db = open();
        db.insert_recorded_session(recording("a")).unwrap();
        db.delete_session("a".into()).unwrap();
        let before = schema(&db);
        drop(db);
        let db = open();
        assert_eq!(schema(&db), before);
        assert!(before
            .iter()
            .all(|name| !name.contains("crsql") && !name.starts_with("_yapstack")));
    }

    #[test]
    fn a_deleted_session_is_deleted_on_every_device() {
        let (_dir, db) = open_temp();
        let (_other_dir, other) = open_temp();
        db.insert_recorded_session(recording("a")).unwrap();
        db.insert_recorded_session(recording("kept")).unwrap();
        db.save_note_markdown("a".into(), "One".into(), true)
            .unwrap();
        db.save_note_markdown("a".into(), "Two".into(), true)
            .unwrap();
        db.writer
            .write(|tx| {
                tx.execute_batch(
                    "INSERT INTO chat_messages (id, context_key, session_id, role, content) \
                     VALUES ('m', 'a', 'a', 'user', 'Hi'); \
                     INSERT INTO folders (id, name) VALUES ('f', 'Work'); \
                     INSERT INTO session_folders (session_id, folder_id) VALUES ('a', 'f'); \
                     INSERT INTO tags (id, name) VALUES ('t', 'Budget'); \
                     INSERT INTO session_tags (session_id, tag_id) VALUES ('a', 't'); \
                     INSERT INTO session_audio_parts (id, session_id, part_index, file_path, \
                     format, duration_seconds, sample_rate, created_at) \
                     VALUES ('p', 'a', 0, 'a.mp3', 'mp3', 1, 16000, '2026-12-04');",
                )?;
                Ok(())
            })
            .unwrap();
        let of_session = [
            ("sessions", "id = 'a'"),
            ("segments", "session_id = 'a'"),
            ("notes", "session_id = 'a'"),
            ("note_versions", "1"),
            ("chat_messages", "session_id = 'a'"),
            ("session_folders", "session_id = 'a'"),
            ("session_tags", "session_id = 'a'"),
            ("session_audio_parts", "session_id = 'a'"),
        ];
        let left = |db: &LibraryDatabase| -> Vec<&str> {
            let conn = db.writer.lock().unwrap();
            of_session
                .into_iter()
                .filter(|(table, of)| {
                    count(&conn, &format!("SELECT count(*) FROM {table} WHERE {of}")) > 0
                })
                .map(|(table, _)| table)
                .collect()
        };
        send(&db, &other);
        assert_eq!(left(&other), of_session.map(|(table, _)| table));

        assert!(db.delete_session("a".into()).unwrap());
        assert_eq!(left(&db), [""; 0]);
        send(&db, &other);
        assert_eq!(left(&other), [""; 0]);
        assert_eq!(other.sessions().unwrap()[0].id, "kept");
        assert!(other.search("budget".into()).unwrap().len() == 1);
    }

    /// Gives `to` every change `from` has.
    fn send(from: &LibraryDatabase, to: &LibraryDatabase) {
        const COLUMNS: &str = "\"table\", pk, cid, val, col_version, db_version, site_id, cl, seq";
        let from = from.writer.lock().unwrap();
        let mut stmt = from
            .prepare(&format!("SELECT {COLUMNS} FROM crsql_changes"))
            .unwrap();
        let rows: Vec<Vec<rusqlite::types::Value>> = stmt
            .query_map([], |r| (0..9).map(|i| r.get(i)).collect())
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        to.writer
            .write(|tx| {
                for row in rows {
                    tx.execute(
                        &format!(
                            "INSERT INTO crsql_changes ({COLUMNS}) \
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"
                        ),
                        rusqlite::params_from_iter(row),
                    )?;
                }
                Ok(())
            })
            .unwrap();
    }

    /// A conversion removes the foreign keys that cascade, so the delete names each table.
    #[test]
    fn a_delete_names_every_table_that_belongs_to_a_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        let db = LibraryDatabase::open(path.to_string_lossy().into_owned()).unwrap();
        let conn = db.writer.lock().unwrap();
        let mut children: Vec<String> = conn
            .prepare(
                "SELECT DISTINCT m.name FROM sqlite_master m, pragma_foreign_key_list(m.name) f \
                 WHERE m.type = 'table' AND f.\"table\" = 'sessions'",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        children.sort();
        let mut named = crate::write::SESSION_CHILDREN.to_vec();
        named.sort_unstable();
        assert_eq!(children, named);
    }

    #[test]
    fn a_later_migration_keeps_a_synced_library_syncing() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(recording("a")).unwrap();
        let mut migrations = yapstack_schema::migrations();
        let next = yapstack_schema::newest_version() + 1;
        migrations.push(yapstack_schema::Migration {
            version: next,
            description: "test",
            sql: "ALTER TABLE sessions ADD COLUMN mood TEXT;",
            kind: yapstack_schema::MigrationKind::Plain,
            schema_effects: &[yapstack_schema::SchemaObject::Column("sessions", "mood")],
        });
        let conn = db.writer.lock().unwrap();
        migrate(&conn, &migrations).unwrap();
        // The app closed after the column was added and before that was written down.
        conn.execute("DELETE FROM _sqlx_migrations WHERE version = ?1", [next])
            .unwrap();
        migrate(&conn, &migrations).unwrap();
        assert!(yapstack_schema::recorded_versions(&conn)
            .unwrap()
            .contains(&next));
        drop(conn);

        db.rename_session("a".into(), "Renamed".into()).unwrap();
        db.writer
            .write(|tx| Ok(tx.execute("UPDATE sessions SET mood = 'calm'", [])?))
            .unwrap();
        let conn = db.writer.lock().unwrap();
        assert_eq!(
            count(
                &conn,
                "SELECT count(*) FROM crsql_changes WHERE cid = 'mood' AND val = 'calm'"
            ),
            1
        );
    }

    fn message(session_id: &str) -> crate::chat::ChatMessageWrite {
        crate::chat::ChatMessageWrite {
            id: "m".into(),
            context_key: session_id.into(),
            session_id: Some(session_id.into()),
            role: "user".into(),
            content: "Hi".into(),
            action: None,
            send_id: "send".into(),
            sequence: 0,
        }
    }

    fn dictation(output: &str) -> crate::dictations::DictationEntry {
        crate::dictations::DictationEntry {
            id: "d".into(),
            slot_id: "1".into(),
            slot_name: "Default".into(),
            input_text: "um hi".into(),
            output_text: output.into(),
            ai_enabled: false,
            ai_prompt: None,
            created_at: 1_796_392_800,
            duration_seconds: None,
        }
    }

    type Write<'a> = (&'a str, Box<dyn Fn() + Send + Sync + 'a>, &'a [&'a str]);

    /// Every way the app writes, in an order that gives each something to change, with the
    /// synced tables it changes.
    fn every_write(db: &LibraryDatabase) -> Vec<Write<'_>> {
        let note = |text: &'static str| {
            move || {
                db.save_note_markdown("a".into(), text.into(), true)
                    .unwrap();
            }
        };
        vec![
            (
                "insert_recorded_session",
                Box::new(|| assert!(db.insert_recorded_session(recording("a")).unwrap())),
                &["segments", "sessions"],
            ),
            (
                "create_typed_note",
                Box::new(|| {
                    db.create_typed_note("Note".into()).unwrap();
                }),
                &["sessions"],
            ),
            (
                "rename_session",
                Box::new(|| db.rename_session("a".into(), "T".into()).unwrap()),
                &["sessions"],
            ),
            (
                "set_pinned",
                Box::new(|| db.set_pinned("a".into(), true).unwrap()),
                &["sessions"],
            ),
            ("a first note", Box::new(note("One")), &["notes"]),
            (
                "a changed note",
                Box::new(note("Two")),
                &["note_versions", "notes"],
            ),
            ("an unchanged note", Box::new(note("Two")), &[]),
            (
                "insert_chat_message",
                Box::new(|| db.insert_chat_message(message("a")).unwrap()),
                &["chat_messages"],
            ),
            (
                "clear_chat",
                Box::new(|| assert_eq!(db.clear_chat("a".into()).unwrap(), 1)),
                &["chat_messages"],
            ),
            (
                // Which model a chat uses stays on the device.
                "set_chat_model_ref",
                Box::new(|| {
                    db.set_chat_model_ref("a".into(), Some("{}".into()))
                        .unwrap()
                }),
                &[],
            ),
            (
                "insert_dictation",
                Box::new(|| assert!(db.insert_dictation(dictation("hi")).unwrap())),
                &["dictation_history"],
            ),
            (
                "a rewritten dictation",
                Box::new(|| assert!(!db.insert_dictation(dictation("Hi.")).unwrap())),
                &["dictation_history"],
            ),
            (
                "delete_dictation",
                Box::new(|| assert!(db.delete_dictation("d".into()).unwrap())),
                &["dictation_history"],
            ),
            (
                "delete_session",
                Box::new(|| assert!(db.delete_session("a".into()).unwrap())),
                &["note_versions", "notes", "segments", "sessions"],
            ),
        ]
    }

    #[test]
    fn every_kind_of_write_is_noted_for_sync() {
        let (_dir, db) = open_temp();
        for (name, write, tables) in every_write(&db) {
            let version = count(&db.writer.lock().unwrap(), "SELECT crsql_db_version()");
            write();
            let changed = changed_tables(&db.writer.lock().unwrap(), version);
            assert_eq!(changed, tables, "{name}");
        }
    }

    #[test]
    fn every_kind_of_write_waits_for_its_turn() {
        let (_dir, db) = open_temp();
        for (name, write, _) in every_write(&db) {
            let turn = yapstack_common::write_turnstile::WriteTurnstile::process().acquire();
            std::thread::scope(|threads| {
                let (done, finished) = std::sync::mpsc::channel();
                threads.spawn(move || {
                    write();
                    let _ = done.send(());
                });
                // It can't finish while the turn is held, however long this waits.
                let early = finished.recv_timeout(std::time::Duration::from_millis(100));
                drop(turn);
                assert!(early.is_err(), "{name} didn't wait");
            });
        }
    }

    #[test]
    fn a_synced_library_opens_with_the_tables_sync_keeps() {
        let (_dir, db) = open_temp();
        let conn = db.writer.lock().unwrap();
        let tables = || -> Vec<String> {
            conn.prepare("SELECT name FROM sqlite_master WHERE name LIKE '\\_yapstack%' ESCAPE '\\' ORDER BY 1")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let opened = tables();
        assert!(opened.contains(&"_yapstack_outbox".to_owned()));
        yapstack_sync::schema::ensure_local_tables(&conn).unwrap();
        assert_eq!(opened, tables());
    }

    #[test]
    fn nothing_is_saved_for_a_session_that_is_gone() {
        let (_synced_dir, synced) = open_temp();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        let plain = LibraryDatabase::open(path.to_string_lossy().into_owned()).unwrap();
        for db in [synced, plain] {
            db.insert_recorded_session(recording("a")).unwrap();
            db.delete_session("a".into()).unwrap();
            for refused in [
                db.save_note_markdown("a".into(), "One".into(), true)
                    .map(|_| ()),
                db.insert_chat_message(message("a")),
            ] {
                assert_eq!(
                    refused.unwrap_err().to_string(),
                    "This session isn't in the library."
                );
            }
            let conn = db.writer.lock().unwrap();
            assert_eq!(
                count(
                    &conn,
                    "SELECT (SELECT count(*) FROM notes) + (SELECT count(*) FROM chat_messages)"
                ),
                0
            );
        }
    }
}
