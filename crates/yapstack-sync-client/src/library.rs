// SPDX-License-Identifier: AGPL-3.0-only
//! The library file, and the app that has it open.

use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};
use std::time::Duration;

use rusqlite::Connection;

/// The app's own connections to its library, which have to let go of the file while turning on
/// sync replaces it.
///
/// Everything the app writes to the library has to take
/// `yapstack_common::write_turnstile::WriteTurnstile::process()` first. That turn is what keeps
/// writes out while the file is replaced.
pub trait LibraryHost {
    /// Folds the `-wal` into the file and closes every connection. If that can't be done
    /// completely, it must be an `Err`, and the library stays open: after `Ok` the caller deletes
    /// the `-wal`, and any write still in it is lost. Until [`Self::reopen`], reads fail in a way
    /// the app tries again; writes wait, because the caller holds the write turn.
    fn close_for_swap(&self) -> rusqlite::Result<()>;
    /// Opens whatever file is at the library's path now. The library may still be open. The
    /// caller holds the write turn and the guard of [`Self::pause_renumbering`], so this must take
    /// neither: the turn can't be taken twice, and waiting for it here would never end.
    fn reopen(&self) -> rusqlite::Result<()>;
    /// Closes every connection without saving the `-wal`: the file is about to be thrown away.
    fn discard_pool(&self);
    /// Holds off anything that changes row counts in the background, until the guard drops.
    fn pause_renumbering(&self) -> MutexGuard<'_, ()>;
}

impl<T: LibraryHost> LibraryHost for Arc<T> {
    fn close_for_swap(&self) -> rusqlite::Result<()> {
        T::close_for_swap(self)
    }
    fn reopen(&self) -> rusqlite::Result<()> {
        T::reopen(self)
    }
    fn discard_pool(&self) {
        T::discard_pool(self)
    }
    fn pause_renumbering(&self) -> MutexGuard<'_, ()> {
        T::pause_renumbering(self)
    }
}

/// `busy_timeout` for every AD-HOC sqlite connection this module opens (short-lived command
/// connections and the read-only inspection connections). Matches the engine's own
/// [`yapstack_sync`] pragma (`crsqlite::BUSY_TIMEOUT`, 10s) so EVERY connection to the live
/// DB waits out contention with the same patience — a boot-time burst must not fail on the
/// one connection that happened to be stingier. Applied to the read-only connections too:
/// they take no write lock, but a WAL checkpoint or a schema write can still make a read
/// return `SQLITE_BUSY`, and a zero timeout turns that into an instant failure.
pub const AD_HOC_BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// Keep-until-clear fetch cache dir (this device's dir, D2 — never the source device's path).
pub fn fetch_cache_dir(db_path: &Path) -> PathBuf {
    db_path.with_file_name("audio-fetch-cache")
}

/// A short-lived PLAIN connection to the live DB for a command that only touches local,
/// non-CRR tables (the audio queue). Deliberately NOT `CrsqlDb::open`: a command whose writes
/// must merge as changesets needs the CRR engine registered on its own connection and opens it
/// itself. The busy timeout is best-effort — a failure to set it only costs retries.
pub fn ad_hoc_conn(db: &Path) -> Result<rusqlite::Connection, String> {
    // No CREATE: an empty file here would hide a library that boot recovery can still restore.
    let conn = Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(|e| e.to_string())?;
    let _ = conn.busy_timeout(AD_HOC_BUSY_TIMEOUT);
    Ok(conn)
}

/// Plain names for the rows too big to push. Shown to the user, never logged.
pub fn too_big_to_sync(conn: &Connection) -> Vec<String> {
    let held = yapstack_sync::held::held_rows(conn).unwrap_or_else(|e| {
        tracing::warn!("sync: couldn't read what is too big to sync: {e}");
        Vec::new()
    });
    held.iter()
        .map(|(table, id)| {
            let (sql, prefix, unnamed) = match table.as_str() {
                "sessions" => ("SELECT title FROM sessions WHERE id=?1", "", "A note"),
                "notes" => (
                    "SELECT s.title FROM notes x JOIN sessions s ON s.id=x.session_id WHERE x.id=?1",
                    "",
                    "A note",
                ),
                "note_versions" => (
                    "SELECT s.title FROM note_versions x JOIN notes n ON n.id=x.note_id \
                     JOIN sessions s ON s.id=n.session_id WHERE x.id=?1",
                    "An earlier version of ",
                    "An earlier version of a note",
                ),
                "segments" => (
                    "SELECT s.title FROM segments x JOIN sessions s ON s.id=x.session_id WHERE x.id=?1",
                    "The transcript of ",
                    "A transcript",
                ),
                "chat_messages" => (
                    "SELECT s.title FROM chat_messages x JOIN sessions s ON s.id=x.session_id \
                     WHERE x.id=?1",
                    "A chat message in ",
                    "A chat message",
                ),
                "dictation_history" => return "A dictation".to_string(),
                _ => return "Something in your library".to_string(),
            };
            let title = conn
                .query_row(sql, [id], |r| r.get::<_, String>(0))
                .unwrap_or_default();
            // The title can be the part that is too big.
            match title.trim().chars().take(60).collect::<String>() {
                t if t.is_empty() => unnamed.to_string(),
                t => format!("{prefix}“{t}”"),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::library;
    use uuid::Uuid;
    use yapstack_sync::conversion::convert_library;
    use yapstack_sync::crypto::ChangesetCipher;
    use yapstack_sync::{outbox, CrsqlDb, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};

    #[test]
    fn what_is_too_big_to_sync_is_named() {
        let (_dir, path) = library();
        let db = CrsqlDb::open(&path).unwrap();
        let conn = db.conn();
        convert_library(conn).unwrap();
        conn.execute_batch(
            "INSERT INTO notes (id, session_id, content) VALUES ('n2', 's2', ''); \
             INSERT INTO note_versions (id, note_id, content) VALUES ('v2', 'n2', ''); \
             INSERT INTO sessions (id, title, source) VALUES ('s3', '', 'Mic'); \
             UPDATE notes SET content = hex(zeroblob(3000000)) WHERE id = 'n2'; \
             UPDATE note_versions SET content = hex(zeroblob(3000000)) WHERE id = 'v2'; \
             INSERT INTO notes (id, session_id, content) \
             VALUES ('n3', 's3', hex(zeroblob(3000000)));",
        )
        .unwrap();
        let cipher = ChangesetCipher::new(
            [7u8; 32],
            1,
            Uuid::nil(),
            SYNC_SCHEMA_VERSION,
            CRSQLITE_ENGINE_VERSION,
        );
        outbox::enqueue_local(conn, &cipher, Uuid::nil(), 1, 1).unwrap();
        assert_eq!(
            too_big_to_sync(conn),
            ["An earlier version of “Second”", "“Second”", "A note"]
        );
    }
}
