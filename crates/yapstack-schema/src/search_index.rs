// SPDX-License-Identifier: AGPL-3.0-only
//! How `segments_fts` is numbered (ADR 0015), and the background step that
//! moves the rows a library had before v33 onto that numbering.
//!
//! Each session owns a block of [`BLOCK_SIZE`] rowids, so a matching rowid names
//! its session without a lookup. Block 0 holds the rows not moved yet. Triggers
//! on `segments` keep every other block to the session's visible segments.

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::VISIBLE_SEGMENT;

/// Rowids per session. v33's triggers spell the same number out.
pub const BLOCK_SIZE: i64 = 1 << 24;

/// Whether rows from before v33 are still waiting in block 0.
pub fn needs_renumber(conn: &Connection) -> rusqlite::Result<bool> {
    conn.prepare_cached("SELECT 1 FROM segments_fts WHERE rowid < ?1 LIMIT 1")?
        .exists([BLOCK_SIZE])
}

/// Index pages one compaction step merges, about 2 MB.
const MERGE_PAGES: i64 = 500;

/// Moves up to `limit` rows out of block 0 in one transaction, and returns
/// whether there is more to do. Call it until it returns false. Each step
/// commits on its own, so a run cut short loses nothing and the next one
/// carries on.
///
/// Moving a row leaves a delete marker beside its old postings, which doubles
/// the index until they merge. So the last batch waits in block 0 while steps
/// merge instead of move: a run cut short then still has rows to come back for.
pub fn renumber_step(conn: &Connection, limit: usize) -> rusqlite::Result<bool> {
    if !needs_renumber(conn)? {
        return Ok(false);
    }
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let last_batch = !tx
        .prepare_cached("SELECT 1 FROM segments_fts WHERE rowid < ?1 LIMIT 1 OFFSET ?2")?
        .exists(params![BLOCK_SIZE, limit as i64])?;
    if last_batch && merge(&tx)? {
        tx.commit()?;
        return Ok(true);
    }

    // The segment, not the index, is the truth: a row whose segment is gone,
    // deleted or hidden is dropped instead of moved.
    let old: Vec<(i64, Option<[String; 3]>)> = tx
        .prepare_cached(&format!(
            "SELECT f.rowid, seg.id, seg.session_id, seg.text FROM segments_fts f \
             LEFT JOIN segments seg ON seg.id = f.segment_id AND {VISIBLE_SEGMENT} \
             WHERE f.rowid < ?1 ORDER BY f.rowid LIMIT ?2",
        ))?
        .query_map(params![BLOCK_SIZE, limit as i64], |r| {
            let id: Option<String> = r.get(1)?;
            let row = match id {
                Some(id) => Some([id, r.get(2)?, r.get(3)?]),
                None => None,
            };
            Ok((r.get(0)?, row))
        })?
        .collect::<rusqlite::Result<_>>()?;

    // FTS5 flushes its write buffer whenever a rowid goes backwards, so delete
    // everything first and insert in block order.
    let mut delete = tx.prepare_cached("DELETE FROM segments_fts WHERE rowid = ?1")?;
    for (rowid, _) in &old {
        delete.execute([rowid])?;
    }
    drop(delete);
    let mut rows = Vec::with_capacity(old.len());
    for [id, session, text] in old.into_iter().filter_map(|(_, row)| row) {
        rows.push((take_rowid(&tx, &session)?, id, session, text));
    }
    rows.sort_unstable_by_key(|r| r.0);
    let mut insert = tx.prepare_cached(
        "INSERT INTO segments_fts (rowid, segment_id, session_id, text) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for (rowid, id, session, text) in &rows {
        insert.execute(params![rowid, id, session, text])?;
    }
    drop(insert);
    let more = needs_renumber(&tx)?;
    tx.commit()?;
    Ok(more)
}

/// Merges some of the index, and returns whether there was anything to merge.
/// FTS5 reports that only as a change count of 2 or more.
fn merge(conn: &Connection) -> rusqlite::Result<bool> {
    let before = conn.total_changes();
    conn.prepare_cached("INSERT INTO segments_fts (segments_fts, rank) VALUES ('merge', ?1)")?
        .execute([-MERGE_PAGES])?;
    Ok(conn.total_changes() - before >= 2)
}

/// The next free rowid in `session`'s block, which is created if missing.
fn take_rowid(conn: &Connection, session: &str) -> rusqlite::Result<i64> {
    let mut take = conn.prepare_cached(
        "UPDATE segments_fts_blocks SET next_slot = next_slot + 1 WHERE session_id = ?1 \
         RETURNING block * ?2 + next_slot - 1",
    )?;
    let params = params![session, BLOCK_SIZE];
    if let Some(rowid) = take.query_row(params, |r| r.get(0)).optional()? {
        return Ok(rowid);
    }
    conn.prepare_cached("INSERT INTO segments_fts_blocks (session_id) VALUES (?1)")?
        .execute([session])?;
    take.query_row(params, |r| r.get(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: i64 = 33;

    fn library(below: i64) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        migrate(&conn, 0, below);
        conn.execute_batch("INSERT INTO sessions (id, title) VALUES ('a', 'A'), ('b', 'B');")
            .unwrap();
        conn
    }

    fn migrate(conn: &Connection, from: i64, below: i64) {
        for m in crate::migrations() {
            if (from..below).contains(&m.version) {
                conn.execute_batch(m.sql)
                    .unwrap_or_else(|e| panic!("v{}: {e}", m.version));
            }
        }
    }

    fn segment(conn: &Connection, session: &str, id: &str, text: &str) {
        conn.execute(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
             chunk_duration_seconds) VALUES (?1, ?2, 'Mic', ?3, 0, 5)",
            [id, session, text],
        )
        .unwrap();
    }

    /// Every indexed segment with the session whose block it is in, and nothing
    /// in the wrong place: `(segment, session, text)`.
    fn indexed(conn: &Connection) -> Vec<(String, String, String)> {
        conn.execute_batch("INSERT INTO segments_fts (segments_fts) VALUES ('integrity-check');")
            .unwrap();
        conn.prepare(
            "SELECT f.segment_id, b.session_id, f.text, f.session_id FROM segments_fts f \
             LEFT JOIN segments_fts_blocks b ON b.block = f.rowid / 16777216 ORDER BY 1",
        )
        .unwrap()
        .query_map([], |r| {
            let session: String = r.get(1)?;
            assert_eq!(session, r.get::<_, String>(3)?);
            Ok((r.get(0)?, session, r.get(2)?))
        })
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
    }

    fn ids(conn: &Connection) -> Vec<String> {
        indexed(conn).into_iter().map(|r| r.0).collect()
    }

    fn blocks(conn: &Connection) -> Vec<String> {
        conn.prepare("SELECT session_id FROM segments_fts_blocks ORDER BY 1")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    #[test]
    fn the_index_follows_every_change_to_a_segment() {
        let conn = library(i64::MAX);
        segment(&conn, "a", "1", "one");
        segment(&conn, "b", "2", "two");
        segment(&conn, "a", "3", "three");
        assert_eq!(ids(&conn), ["1", "2", "3"]);

        let run = |sql: &str| conn.execute_batch(sql).unwrap();
        run("UPDATE segments SET text = 'uno' WHERE id = '1'");
        assert_eq!(indexed(&conn)[0], ("1".into(), "a".into(), "uno".into()));
        run("UPDATE segments SET hidden = 1 WHERE id = '1'");
        assert_eq!(ids(&conn), ["2", "3"]);
        run("UPDATE segments SET text = 'still hidden' WHERE id = '1'");
        assert_eq!(ids(&conn), ["2", "3"]);
        run("UPDATE segments SET hidden = 0 WHERE id = '1'");
        assert_eq!(ids(&conn), ["1", "2", "3"]);
        // Hidden by the app, undone, hidden again and shown by the user.
        run("UPDATE segments SET auto_hidden_by = 'duplicate:x' WHERE id = '1'");
        assert_eq!(ids(&conn), ["2", "3"]);
        run("UPDATE segments SET auto_hidden_by = NULL WHERE id = '1'");
        assert_eq!(ids(&conn), ["1", "2", "3"]);
        run("UPDATE segments SET auto_hidden_by = 'duplicate:y' WHERE id = '1'");
        run("UPDATE segments SET keep_visible = 1 WHERE id = '1'");
        assert_eq!(ids(&conn), ["1", "2", "3"]);
        run("UPDATE segments SET deleted_at = datetime('now') WHERE id IN ('1', '2')");
        assert_eq!(
            (ids(&conn), blocks(&conn)),
            (vec!["3".into()], vec!["a".into()])
        );
        run("UPDATE segments SET deleted_at = NULL WHERE id = '2'");
        assert_eq!(ids(&conn), ["2", "3"]);
        // A merge can write a row before it has its session.
        run("UPDATE segments SET session_id = 'b' WHERE id = '3'");
        assert_eq!(indexed(&conn)[1], ("3".into(), "b".into(), "three".into()));
        assert_eq!(blocks(&conn), ["b"]);

        run("DELETE FROM sessions WHERE id = 'b'");
        assert!(ids(&conn).is_empty() && blocks(&conn).is_empty());
    }

    /// As sync can deliver one, or a backup restore.
    #[test]
    fn a_segment_that_arrives_hidden_or_deleted_is_not_indexed() {
        let conn = library(i64::MAX);
        conn.execute_batch(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
             chunk_duration_seconds, hidden, deleted_at) VALUES \
             ('1', 'a', 'Mic', 'hidden', 0, 5, 1, NULL), \
             ('2', 'a', 'Mic', 'deleted', 5, 5, 0, datetime('now'));",
        )
        .unwrap();
        assert!(ids(&conn).is_empty());
    }

    #[test]
    fn other_edits_leave_the_index_alone() {
        let conn = library(i64::MAX);
        segment(&conn, "a", "1", "one");
        let rowid = || -> i64 {
            conn.query_row("SELECT rowid FROM segments_fts", [], |r| r.get(0))
                .unwrap()
        };
        let before = rowid();
        conn.execute_batch("UPDATE segments SET speaker_id = 2, text = text")
            .unwrap();
        assert_eq!(rowid(), before);
    }

    #[test]
    fn an_upgraded_library_is_renumbered_in_resumable_steps() {
        let conn = library(BEFORE);
        for i in 0..25 {
            let session = if i % 2 == 0 { "a" } else { "b" };
            segment(&conn, session, &format!("{i:02}"), "words to find");
        }
        conn.execute_batch(
            "UPDATE segments SET hidden = 1 WHERE id = '04'; \
             UPDATE segments SET deleted_at = datetime('now') WHERE id = '05';",
        )
        .unwrap();
        migrate(&conn, BEFORE, i64::MAX);
        assert!(needs_renumber(&conn).unwrap());

        assert!(renumber_step(&conn, 4).unwrap());
        // Between steps, the app goes on as usual with moved and unmoved rows.
        conn.execute_batch(
            "UPDATE segments SET text = 'edited' WHERE id IN ('00', '20'); \
             UPDATE segments SET hidden = 1 WHERE id IN ('01', '21'); \
             DELETE FROM segments WHERE id IN ('02', '22');",
        )
        .unwrap();
        segment(&conn, "a", "99", "new");
        let mut steps = 0;
        while renumber_step(&conn, 4).unwrap() {
            steps += 1;
            assert!(steps < 50);
        }
        assert!(!needs_renumber(&conn).unwrap());
        let gone = ["01", "02", "04", "05", "21", "22"];
        let expected: Vec<String> = (0..25)
            .map(|i| format!("{i:02}"))
            .filter(|id| !gone.contains(&id.as_str()))
            .chain(["99".into()])
            .collect();
        assert_eq!(ids(&conn), expected);
        assert_eq!(indexed(&conn)[0].2, "edited");
        assert!(!renumber_step(&conn, 4).unwrap());
    }
}
