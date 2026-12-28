//! Dictations from the keyboard, in the desktop's `dictation_history` rows.

use rusqlite::params;
use yapstack_schema::DeviceType;

use crate::library::{LibraryDatabase, LibraryError};
use crate::write::poisoned;

/// One dictation as it was inserted.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DictationEntry {
    pub id: String,
    pub slot_id: String,
    pub slot_name: String,
    /// The words as heard.
    pub input_text: String,
    /// What was inserted: polished, and rewritten when the slot's AI ran.
    pub output_text: String,
    pub ai_enabled: bool,
    pub ai_prompt: Option<String>,
    /// Seconds since 1970.
    pub created_at: i64,
    /// How long the captured audio is, silence included, as the desktop saves it.
    /// None when it isn't known.
    pub duration_seconds: Option<f64>,
}

const LIST_LIMIT: i64 = 500;

#[uniffi::export]
impl LibraryDatabase {
    /// Saves a dictation and returns true when it is new. A dictation already
    /// saved under its id takes this version's output and AI fields and keeps
    /// its time, length and device, so a held dictation rewritten later is
    /// still one row.
    pub fn insert_dictation(&self, entry: DictationEntry) -> Result<bool, LibraryError> {
        let conn = self.writer.lock().map_err(poisoned)?;
        let existed: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM dictation_history WHERE id = ?1)",
            [&entry.id],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, \
             ai_enabled, ai_prompt, output_action, created_at, wav_duration_seconds, \
             recording_device_type) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'paste', datetime(?8, 'unixepoch'), ?9, ?10) \
             ON CONFLICT(id) DO UPDATE SET output_text = excluded.output_text, \
             ai_enabled = excluded.ai_enabled, ai_prompt = excluded.ai_prompt",
            params![
                entry.id,
                entry.slot_id,
                entry.slot_name,
                entry.input_text,
                entry.output_text,
                entry.ai_enabled,
                entry.ai_prompt,
                entry.created_at,
                entry.duration_seconds,
                DeviceType::Iphone.as_str(),
            ],
        )?;
        Ok(!existed)
    }

    /// The latest dictations, newest first.
    pub fn dictations(&self) -> Result<Vec<DictationEntry>, LibraryError> {
        let conn = self.writer.lock().map_err(poisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, slot_id, slot_name, input_text, output_text, ai_enabled, ai_prompt, \
             CAST(strftime('%s', created_at) AS INTEGER), wav_duration_seconds FROM dictation_history \
             ORDER BY created_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([LIST_LIMIT], |r| {
            Ok(DictationEntry {
                id: r.get(0)?,
                slot_id: r.get(1)?,
                slot_name: r.get(2)?,
                input_text: r.get(3)?,
                output_text: r.get(4)?,
                ai_enabled: r.get(5)?,
                ai_prompt: r.get(6)?,
                created_at: r.get(7)?,
                duration_seconds: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Deletes a dictation. False when there was no such dictation.
    pub fn delete_dictation(&self, id: String) -> Result<bool, LibraryError> {
        let conn = self.writer.lock().map_err(poisoned)?;
        Ok(conn.execute("DELETE FROM dictation_history WHERE id = ?1", [id])? > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::open_temp;

    fn entry(id: &str, at: i64) -> DictationEntry {
        DictationEntry {
            id: id.into(),
            slot_id: "3".into(),
            slot_name: "Engineer".into(),
            input_text: "um deploy cooper netties".into(),
            output_text: "Deploy Kubernetes.".into(),
            ai_enabled: true,
            ai_prompt: Some("Clean it.".into()),
            created_at: at,
            duration_seconds: Some(6.5),
        }
    }

    #[test]
    fn a_dictation_is_saved_once_and_reads_back_newest_first() {
        let (_dir, db) = open_temp();
        assert!(db.insert_dictation(entry("a", 1_796_392_800)).unwrap());
        assert!(!db.insert_dictation(entry("a", 1_796_392_800)).unwrap());
        assert!(db.insert_dictation(entry("b", 1_796_392_900)).unwrap());

        let rows = db.dictations().unwrap();
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert_eq!(rows[1], entry("a", 1_796_392_800));
    }

    #[test]
    fn a_later_version_updates_the_row_and_keeps_its_time() {
        let (_dir, db) = open_temp();
        let mut held = entry("a", 1_796_392_800);
        held.output_text = "Deploy kubernetes.".into();
        held.ai_enabled = false;
        assert!(db.insert_dictation(held).unwrap());

        let mut rewritten = entry("a", 1_796_399_999);
        rewritten.output_text = "Deploy Kubernetes to staging.".into();
        rewritten.duration_seconds = None;
        assert!(!db.insert_dictation(rewritten).unwrap());

        let rows = db.dictations().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].output_text, "Deploy Kubernetes to staging.");
        assert!(rows[0].ai_enabled);
        assert_eq!(rows[0].created_at, 1_796_392_800);
        assert_eq!(rows[0].duration_seconds, Some(6.5));
        assert_eq!(device_type(&db, "a").as_deref(), Some("iphone"));
    }

    fn device_type(db: &LibraryDatabase, id: &str) -> Option<String> {
        db.writer
            .lock()
            .unwrap()
            .query_row(
                "SELECT recording_device_type FROM dictation_history WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// A library as the version before v38 left it, holding dictation `a`.
    fn library_before_v38(path: &std::path::Path) -> rusqlite::Connection {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(yapstack_schema::SQLX_MIGRATIONS_DDL)
            .unwrap();
        for m in yapstack_schema::migrations() {
            if m.version < 38 {
                conn.execute_batch(m.sql).unwrap();
                conn.execute(
                    "INSERT INTO _sqlx_migrations \
                     (version, description, success, checksum, execution_time) \
                     VALUES (?1, '', 1, x'', 0)",
                    [m.version],
                )
                .unwrap();
            }
        }
        conn.execute_batch(
            "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, \
             output_text, output_action, created_at) \
             VALUES ('a', '3', 'Engineer', 'um hi', 'Hi.', 'paste', '2026-12-04 14:00:00')",
        )
        .unwrap();
        conn
    }

    #[test]
    fn the_update_labels_the_dictations_the_phone_already_has() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        drop(library_before_v38(&path));

        let db = LibraryDatabase::open(path.to_string_lossy().into_owned()).unwrap();
        assert_eq!(device_type(&db, "a").as_deref(), Some("iphone"));
        // Its length was never saved, and a rewrite that arrives now doesn't make one up.
        assert!(!db.insert_dictation(entry("a", 1_796_392_800)).unwrap());
        assert_eq!(db.dictations().unwrap()[0].duration_seconds, None);
    }

    /// Labelling happens with v38 or not at all: when it can't finish, the next open does both.
    #[test]
    fn an_update_that_stops_while_labelling_starts_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        library_before_v38(&path)
            .execute_batch(
                "CREATE TRIGGER stop BEFORE UPDATE ON dictation_history \
                 BEGIN SELECT RAISE(ABORT, 'stopped'); END;",
            )
            .unwrap();
        let open = || LibraryDatabase::open(path.to_string_lossy().into_owned());
        assert!(open().is_err());

        let conn = rusqlite::Connection::open(&path).unwrap();
        let (newest, has_column): (i64, bool) = conn
            .query_row(
                "SELECT (SELECT max(version) FROM _sqlx_migrations), \
                 EXISTS(SELECT 1 FROM pragma_table_info('dictation_history') \
                 WHERE name = 'recording_device_type')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((newest, has_column), (37, false));
        conn.execute_batch("DROP TRIGGER stop").unwrap();
        drop(conn);
        assert_eq!(
            device_type(&open().unwrap(), "a").as_deref(),
            Some("iphone")
        );
    }

    /// The outbox can hold a dictation for days before the app opens.
    #[test]
    fn a_dictation_that_waited_keeps_the_time_it_was_made() {
        let (_dir, db) = open_temp();
        db.insert_dictation(entry("a", 1_796_392_800)).unwrap();
        let stored: String = db
            .writer
            .lock()
            .unwrap()
            .query_row("SELECT created_at FROM dictation_history", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, "2026-12-04 14:00:00");
    }

    #[test]
    fn iphone_dictations_count_toward_pace() {
        let (_dir, db) = open_temp();
        for i in 0..10 {
            let mut e = entry(&format!("d{i}"), 1_796_392_800 + i);
            e.input_text = "word ".repeat(20);
            e.duration_seconds = Some(10.0);
            db.insert_dictation(e).unwrap();
        }
        let now = chrono::DateTime::from_timestamp(1_796_400_000, 0).unwrap();
        let conn = db.writer.lock().unwrap();
        let pace = yapstack_library::stats::stats(&conn, &now).unwrap().pace;
        assert_eq!((pace.words_per_minute, pace.dictations), (Some(120), 10));
    }

    #[test]
    fn saved_dictations_are_searchable_and_deletable() {
        let (_dir, db) = open_temp();
        db.insert_dictation(entry("a", 1_796_392_800)).unwrap();
        let conn = db.writer.lock().unwrap();
        let hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM dictations_fts WHERE dictations_fts MATCH 'Kubernetes'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1);
        drop(conn);
        assert!(db.delete_dictation("a".into()).unwrap());
        assert!(db.dictations().unwrap().is_empty());
    }
}
