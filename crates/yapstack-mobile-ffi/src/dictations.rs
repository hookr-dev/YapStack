//! Dictations from the keyboard, in the desktop's `dictation_history` rows.

use rusqlite::params;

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
}

const LIST_LIMIT: i64 = 500;

#[uniffi::export]
impl LibraryDatabase {
    /// Saves a dictation. Does nothing and returns false when its id is
    /// already saved, so the app can hand over the same dictation again.
    pub fn insert_dictation(&self, entry: DictationEntry) -> Result<bool, LibraryError> {
        let conn = self.writer.lock().map_err(poisoned)?;
        let inserted = conn.execute(
            "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, \
             ai_enabled, ai_prompt, output_action, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'paste', datetime(?8, 'unixepoch')) \
             ON CONFLICT(id) DO NOTHING",
            params![
                entry.id,
                entry.slot_id,
                entry.slot_name,
                entry.input_text,
                entry.output_text,
                entry.ai_enabled,
                entry.ai_prompt,
                entry.created_at,
            ],
        )?;
        Ok(inserted > 0)
    }

    /// The latest dictations, newest first.
    pub fn dictations(&self) -> Result<Vec<DictationEntry>, LibraryError> {
        let conn = self.writer.lock().map_err(poisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, slot_id, slot_name, input_text, output_text, ai_enabled, ai_prompt, \
             CAST(strftime('%s', created_at) AS INTEGER) FROM dictation_history \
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
