//! Turns the library into a synced database when asked (`docs/SYNC_SPEC.md` §6.1). The work
//! happens on a copy; the last step puts the finished copy in the library's place with one
//! rename. An app stopped at any moment therefore has its old library or the finished one.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::{Connection, OpenFlags};
use yapstack_sync::conversion::{
    convert_library, copy_library, remove_db_files, row_hashes, RowHashes,
};

use crate::library::{LibraryDatabase, LibraryError};
use crate::writer::{create_sync_tables, is_synced};

/// How often to start over when the app saves something while the copy is being made.
const ATTEMPTS: usize = 3;

#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ConversionOutcome {
    /// The library is a synced database, from now or from before.
    Converted,
    /// The library kept changing. Try again when nothing is being saved.
    Busy,
    /// Stopped as asked.
    Stopped,
    /// The phone needs this much free space first.
    NeedsSpace { bytes: u64 },
}

/// Asks a running conversion to stop, for example when the app is about to be suspended.
#[derive(Default, uniffi::Object)]
pub struct ConversionStop(AtomicBool);

#[uniffi::export]
impl ConversionStop {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Default::default()
    }

    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[uniffi::export]
impl LibraryDatabase {
    /// Opens the library as [`LibraryDatabase::open`] does, for a library that syncs or will.
    /// `device_id` is an id that never leaves this phone, not even in a backup; a synced
    /// library last opened under another id becomes a new device. Pass nothing if the id
    /// can't be read right now, never a new one.
    #[uniffi::constructor]
    pub fn open_on_device(
        path: String,
        device_id: Option<String>,
    ) -> Result<Arc<Self>, LibraryError> {
        Self::open_with(path, device_id)
    }

    /// Turns the library into a synced database, keeping an untouched copy of it beside the
    /// new one. `free_bytes` is the space the phone has left. The app can go on reading and
    /// saving meanwhile.
    ///
    /// Two rules for the caller:
    /// - Never call this on the main thread. It takes seconds.
    /// - Never call this, or save, from a callback that runs while writes are held. The turn to
    ///   write isn't given twice, so it would wait forever.
    ///
    /// `Converted` stands even if the library couldn't be opened again just afterwards. The next
    /// read or save opens it, or says why it can't.
    pub fn convert_for_sync(
        &self,
        free_bytes: u64,
        stop: Arc<ConversionStop>,
    ) -> Result<ConversionOutcome, LibraryError> {
        self.convert(free_bytes, &stop, &|_| {})
    }
}

/// Where a test can step in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Copied,
    Converted,
    CopyKept,
}

impl LibraryDatabase {
    fn convert(
        &self,
        free_bytes: u64,
        stop: &ConversionStop,
        at: &dyn Fn(Step),
    ) -> Result<ConversionOutcome, LibraryError> {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _only = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);

        let live = self.reader().db_path().to_path_buf();
        if is_synced(&*self.writer.lock()?)? {
            return Ok(ConversionOutcome::Converted);
        }
        // Without it, a copy of the library on another phone would pass for this one.
        let Some(device_id) = self.writer.device_id() else {
            return Err(LibraryError::new(
                "This phone's id can't be read right now.",
            ));
        };
        let bytes = space_needed(&live);
        if free_bytes < bytes {
            return Ok(ConversionOutcome::NeedsSpace { bytes });
        }
        let staging = Staging::new(&live);
        for _ in 0..ATTEMPTS {
            staging.clear();
            // Its data version changes when any other connection saves.
            let watch = Connection::open_with_flags(&live, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let before = data_version(&watch)?;
            let stopped = || stop.0.load(Ordering::Relaxed);

            if stopped() {
                return Ok(ConversionOutcome::Stopped);
            }
            let copied = copy_library(&live, &staging.0)
                .map_err(|e| explain(LibraryError::new(e), staging.room(), room_to_copy(&live)))?;
            at(Step::Copied);
            if stopped() {
                return Ok(ConversionOutcome::Stopped);
            }
            if data_version(&watch)? != before {
                continue;
            }
            let matches = convert_copy(&staging.0, copied, device_id)
                .map_err(|e| explain(e, staging.room(), room_to_convert(&live)))?;
            if !matches {
                return Err(LibraryError::new(MISMATCH));
            }
            // Closing the copy moved its last changes into the file itself.
            if sidecar(&staging.0, "-wal").exists() {
                return Err(LibraryError::new("The converted library is still in use."));
            }
            at(Step::Converted);

            let swapped = self.writer.while_held(|writer| {
                if stopped() {
                    return Ok(Some(ConversionOutcome::Stopped));
                }
                if data_version(&watch)? != before {
                    return Ok(None);
                }
                // The last connection to close folds the -wal into the file.
                let _no_readers = self.keep_readers_out();
                drop(watch);
                writer.close()?;
                if sidecar(&live, "-wal").exists() {
                    return Err(LibraryError::new("The library is still in use."));
                }
                let kept = kept_copy(&live);
                remove_db_files(&kept);
                std::fs::copy(&live, &kept)
                    .and_then(|_| {
                        at(Step::CopyKept);
                        std::fs::rename(&staging.0, &live)
                    })
                    .map_err(|e| {
                        remove_db_files(&kept); // the library itself is still there
                        explain(LibraryError::new(e), None, 0)
                    })?;
                sync_folder(&live);
                Ok(Some(ConversionOutcome::Converted))
            })?;
            if let Some(outcome) = swapped {
                return Ok(outcome);
            }
        }
        Ok(ConversionOutcome::Busy)
    }
}

const MISMATCH: &str = "The converted library doesn't match the original, which is unchanged.";

/// Converts the copy at `staging` and closes it. False if its rows are no longer those `copied`.
fn convert_copy(staging: &Path, copied: RowHashes, device_id: &str) -> Result<bool, LibraryError> {
    let copy = yapstack_sync::CrsqlDb::open(staging)?;
    convert_library(copy.conn()).map_err(LibraryError::new)?;
    if contents(row_hashes(copy.conn(), "main")?) != contents(copied) {
        return Ok(false);
    }
    yapstack_sync::device::record(copy.conn(), device_id)?;
    create_sync_tables(copy.conn())?;
    // Now, while nothing else has it open, as the change waits for no one.
    yapstack_schema::apply_pragmas(copy.conn())?;
    drop(copy);
    File::open(staging)
        .and_then(|file| file.sync_all())
        .map_err(LibraryError::new)?;
    Ok(true)
}

/// The rows of each table without SQLite's own row numbers, which the conversion gives out
/// anew when deleted rows have left gaps. A row's hash covers its key and every other value.
fn contents(tables: RowHashes) -> BTreeMap<String, Vec<u64>> {
    tables
        .into_iter()
        .map(|(table, rows)| {
            let mut rows: Vec<_> = rows.into_values().collect();
            rows.sort_unstable();
            (table, rows)
        })
        .collect()
}

/// Free space for the conversion at its fullest: the converted copy with its journal, the
/// untouched copy, and the live file taking in its log. The shorter a library's items, the more
/// it grows: 2.5 times with ordinary recordings, 4.2 times with only dictations.
fn space_needed(live: &Path) -> u64 {
    6 * size(live) + size(&sidecar(live, "-wal")) + EMPTY_LIBRARY
}

/// What making the plain copy takes, with some room to spare.
fn room_to_copy(live: &Path) -> u64 {
    size(live) + EMPTY_LIBRARY
}

/// What the copy and its journal can grow to while it is converted.
fn room_to_convert(live: &Path) -> u64 {
    5 * size(live) + EMPTY_LIBRARY
}

/// Says so when a step failed for want of space. SQLite and the system have their own words for
/// that. Often the failure arrives as something vaguer, which counts only if the step had less
/// `room` than it `needed`. Any other error stays as it is.
fn explain(error: LibraryError, room: Option<u64>, needed: u64) -> LibraryError {
    let text = error.to_string();
    let says = |words: &[&str]| words.iter().any(|words| text.contains(words));
    let short = room.is_some_and(|room| room < needed);
    if says(&["database or disk is full", "No space left on device"])
        || short
            && says(&[
                "SQL logic error",
                "unable to open database",
                "disk I/O error",
                "sqlite3_crsqlite_init failed",
            ])
    {
        return LibraryError::new(format!(
            "There is no space left to convert the library: {text}"
        ));
    }
    error
}

/// The space left for this app on the volume `folder` is on.
fn free_space(folder: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
        let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: `folder` ends in a NUL, and `stats` is read only if the call filled it.
        let stats = unsafe {
            if libc::statvfs(folder.as_ptr(), stats.as_mut_ptr()) != 0 {
                return None;
            }
            stats.assume_init()
        };
        // The fields' widths differ between systems.
        #[allow(clippy::unnecessary_cast)]
        Some((stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64))
    }
    #[cfg(not(unix))]
    {
        let _ = folder;
        None
    }
}

fn size(file: &Path) -> u64 {
    std::fs::metadata(file).map(|m| m.len()).unwrap_or(0)
}

/// Room for the tables and indexes that sync adds even to an empty library.
const EMPTY_LIBRARY: u64 = 10_000_000;

/// The copy being converted. Dropped, it leaves no files behind, only their folder.
struct Staging(PathBuf);

impl Staging {
    fn new(live: &Path) -> Self {
        let staging = staging_path(live);
        if let Some(folder) = staging.parent() {
            let _ = std::fs::create_dir(folder); // usually there; if it can't be made, the copy fails
        }
        Staging(staging)
    }

    fn clear(&self) {
        remove_db_files(&self.0);
        let _ = std::fs::remove_file(sidecar(&self.0, "-journal"));
    }

    /// The space there is for the conversion, with what the copy takes up now.
    fn room(&self) -> Option<u64> {
        let used = ["", "-wal", "-journal"].map(|suffix| size(&sidecar(&self.0, suffix)));
        // Asked of the library's folder, as a full disk may have no room for the copy's.
        let library = self.0.parent()?.parent()?;
        Some(free_space(library)? + used.iter().sum::<u64>())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        self.clear();
    }
}

/// In a folder of its own, which the app keeps out of backups. Marking the copy itself would
/// leave the library marked once the copy takes its place.
fn staging_path(live: &Path) -> PathBuf {
    sidecar(live, ".converting").join("yapstack.db")
}

/// Removes what a conversion left behind when the app was stopped.
pub(crate) fn clear_unfinished(live: &Path) {
    let folder = sidecar(live, ".converting");
    if folder.exists() {
        drop(Staging::new(live));
        let _ = std::fs::remove_dir(folder);
    }
}

/// The library as it was before it was converted.
fn kept_copy(live: &Path) -> PathBuf {
    sidecar(live, ".before-sync")
}

fn sidecar(db: &Path, suffix: &str) -> PathBuf {
    let mut path = db.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

fn data_version(conn: &Connection) -> Result<i64, LibraryError> {
    Ok(conn.query_row("PRAGMA data_version", [], |r| r.get(0))?)
}

/// Makes the rename in `file`'s folder last through a power cut.
fn sync_folder(file: &Path) {
    if let Some(folder) = file.parent() {
        let _ = File::open(folder).and_then(|folder| folder.sync_all());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use super::*;
    use crate::writer::tests::{count, recording};

    const ROOM: u64 = u64::MAX;

    fn library(sessions: &[&str]) -> (tempfile::TempDir, PathBuf, Arc<LibraryDatabase>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yapstack.db");
        let db = open(&path);
        for id in sessions {
            db.insert_recorded_session(recording(id)).unwrap();
        }
        (dir, path, db)
    }

    fn open(path: &Path) -> Arc<LibraryDatabase> {
        open_as(path, Some("phone"))
    }

    fn open_as(path: &Path, device_id: Option<&str>) -> Arc<LibraryDatabase> {
        let path = path.to_string_lossy().into_owned();
        LibraryDatabase::open_on_device(path, device_id.map(Into::into)).unwrap()
    }

    fn ids(db: &LibraryDatabase) -> Vec<String> {
        let mut ids: Vec<_> = db.sessions().unwrap().into_iter().map(|s| s.id).collect();
        ids.sort();
        ids
    }

    fn synced(db: &LibraryDatabase) -> bool {
        is_synced(&db.writer.lock().unwrap()).unwrap()
    }

    /// The files in `dir`, and any that a conversion left in its folder.
    fn files(dir: &Path) -> Vec<String> {
        let converting = std::fs::read_dir(dir.join("yapstack.db.converting"));
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .chain(converting.into_iter().flatten())
            .filter(|file| file.as_ref().unwrap().file_type().unwrap().is_file())
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.ends_with("-wal") && !name.ends_with("-shm"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn converts_the_library_and_keeps_an_untouched_copy() {
        let (dir, path, db) = library(&["a", "b"]);
        db.save_note_markdown("a".into(), "One".into(), true)
            .unwrap();
        let rows = |path: &Path| row_hashes(&Connection::open(path).unwrap(), "main").unwrap();
        let before = rows(&path);

        let convert = || db.convert_for_sync(ROOM, ConversionStop::new()).unwrap();
        assert_eq!(convert(), ConversionOutcome::Converted);
        assert!(synced(&db));
        assert!(yapstack_sync::conversion::live_is_crr_prepared(&path).unwrap());
        assert_eq!(rows(&path), before);
        assert_eq!(
            files(dir.path()),
            ["yapstack.db", "yapstack.db.before-sync"]
        );
        assert_eq!(rows(&kept_copy(&path)), before);
        assert!(!is_synced(&Connection::open(kept_copy(&path)).unwrap()).unwrap());
        assert_eq!(
            count(
                &db.writer.lock().unwrap(),
                "SELECT count(*) FROM _yapstack_outbox"
            ),
            0
        );

        // The same open library goes on working, and its changes are noted for sync.
        db.rename_session("a".into(), "Renamed".into()).unwrap();
        db.delete_session("b".into()).unwrap();
        assert_eq!(db.search("budget".into()).unwrap().len(), 1);
        assert_eq!(
            count(
                &db.writer.lock().unwrap(),
                "SELECT count(*) FROM crsql_changes WHERE val = 'Renamed'"
            ),
            1
        );
        assert_eq!(convert(), ConversionOutcome::Converted);
        drop(db);
        let db = open(&path);
        assert_eq!(ids(&db), ["a"]);
        assert_eq!(rows(&kept_copy(&path)), before);
    }

    /// Every row of every table the user's data is in, each value with its column and type.
    /// Read on its own terms, so that a fault in [`row_hashes`] can't hide.
    fn every_value(db: &Path) -> BTreeMap<String, Vec<Vec<String>>> {
        let conn = Connection::open(db).unwrap();
        let names: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let internal = |name: &str| {
            name.starts_with('_')
                || name.starts_with("sqlite_")
                || name.contains("crsql")
                || name.contains("_fts")
        };
        names
            .into_iter()
            .filter(|name| !internal(name))
            .map(|name| {
                let mut stmt = conn.prepare(&format!("SELECT * FROM \"{name}\"")).unwrap();
                let columns: Vec<String> =
                    stmt.column_names().into_iter().map(Into::into).collect();
                let mut rows: Vec<Vec<String>> = stmt
                    .query_map([], |r| {
                        columns
                            .iter()
                            .enumerate()
                            .map(|(i, column)| {
                                Ok(format!(
                                    "{column}: {:?}",
                                    r.get::<_, rusqlite::types::Value>(i)?
                                ))
                            })
                            .collect()
                    })
                    .unwrap()
                    .collect::<rusqlite::Result<_>>()
                    .unwrap();
                rows.sort();
                (name, rows)
            })
            .collect()
    }

    #[test]
    fn every_value_in_every_table_survives() {
        let (_dir, path, db) = library(&[]);
        db.writer
            .write(|tx| Ok(tx.execute_batch(include_str!("every_table.sql"))?))
            .unwrap();
        let before = every_value(&path);
        for table in yapstack_sync::schema::SYNC_TABLES {
            assert!(before.contains_key(*table), "{table} is missing");
        }
        for (table, rows) in &before {
            assert!(!rows.is_empty(), "add rows for {table} to every_table.sql");
        }

        assert_eq!(
            db.convert_for_sync(ROOM, ConversionStop::new()).unwrap(),
            ConversionOutcome::Converted
        );
        assert!(synced(&db));
        for (file, after) in [
            ("library", every_value(&path)),
            ("kept copy", every_value(&kept_copy(&path))),
        ] {
            assert_eq!(
                after.keys().collect::<Vec<_>>(),
                before.keys().collect::<Vec<_>>()
            );
            for (table, rows) in &before {
                assert!(after[table] == *rows, "{table} differs in the {file}");
            }
        }
    }

    /// Copies the files as they are at each step, which is what is left when the app is killed.
    #[test]
    fn an_app_killed_at_any_step_still_has_its_library() {
        for step in [Step::Copied, Step::Converted, Step::CopyKept] {
            let (dir, _, db) = library(&["a", "b"]);
            let left = tempfile::tempdir().unwrap();
            db.convert(ROOM, &ConversionStop::default(), &|at| {
                if at == step {
                    std::fs::create_dir(left.path().join("yapstack.db.converting")).unwrap();
                    for folder in ["", "yapstack.db.converting"] {
                        for file in std::fs::read_dir(dir.path().join(folder)).unwrap() {
                            let file = file.unwrap();
                            if file.file_type().unwrap().is_file() {
                                let to = left.path().join(folder).join(file.file_name());
                                std::fs::copy(file.path(), to).unwrap();
                            }
                        }
                    }
                }
            })
            .unwrap();
            let left_path = left.path().join("yapstack.db");
            assert!(staging_path(&left_path).exists(), "{step:?}");

            let db = open(&left_path);
            assert!(!staging_path(&left_path).parent().unwrap().exists());
            assert!(!synced(&db));
            db.insert_recorded_session(recording("c")).unwrap();
            db.convert_for_sync(ROOM, ConversionStop::new()).unwrap();
            assert_eq!(ids(&db), ["a", "b", "c"], "{step:?}");
            assert_eq!(ids(&open(&kept_copy(&left_path))), ["a", "b", "c"]);
        }
    }

    #[test]
    fn a_copy_that_does_not_match_is_not_used() {
        let (dir, _, db) = library(&["a"]);
        let error = db
            .convert(ROOM, &ConversionStop::default(), &|at| {
                if at == Step::Copied {
                    Connection::open(staging_path(&dir.path().join("yapstack.db")))
                        .and_then(|copy| copy.execute("UPDATE sessions SET title = 'Altered'", []))
                        .unwrap();
                }
            })
            .unwrap_err();
        assert_eq!(error.to_string(), MISMATCH);
        assert!(!synced(&db));
        assert_eq!(db.sessions().unwrap()[0].title, "Planning");
        assert_eq!(files(dir.path()), ["yapstack.db"]);
    }

    #[test]
    fn something_saved_meanwhile_is_kept() {
        for step in [Step::Copied, Step::Converted] {
            let (_dir, _, db) = library(&["a"]);
            let saved = AtomicBool::new(false);
            let outcome = db
                .convert(ROOM, &ConversionStop::default(), &|at| {
                    if at == step && !saved.swap(true, Ordering::Relaxed) {
                        db.insert_recorded_session(recording("b")).unwrap();
                    }
                })
                .unwrap();
            assert_eq!(outcome, ConversionOutcome::Converted);
            assert_eq!(ids(&db), ["a", "b"], "{step:?}");
        }
    }

    #[test]
    fn a_library_that_keeps_changing_is_left_as_it_is() {
        let (dir, _, db) = library(&["a"]);
        let title = std::cell::Cell::new(0);
        let outcome = db
            .convert(ROOM, &ConversionStop::default(), &|at| {
                if at == Step::Converted {
                    title.set(title.get() + 1);
                    db.rename_session("a".into(), title.get().to_string())
                        .unwrap();
                }
            })
            .unwrap();
        assert_eq!(outcome, ConversionOutcome::Busy);
        assert!(!synced(&db));
        assert_eq!(db.sessions().unwrap()[0].title, ATTEMPTS.to_string());
        assert_eq!(files(dir.path()), ["yapstack.db"]);
    }

    #[test]
    fn stopping_leaves_the_library_as_it_is() {
        for step in [None, Some(Step::Copied), Some(Step::Converted)] {
            let (dir, _, db) = library(&["a"]);
            let stop = ConversionStop::new();
            if step.is_none() {
                stop.stop();
            }
            let outcome = db
                .convert(ROOM, &stop, &|at| {
                    if Some(at) == step {
                        stop.stop();
                    }
                })
                .unwrap();
            assert_eq!(outcome, ConversionOutcome::Stopped, "{step:?}");
            assert!(!synced(&db));
            db.rename_session("a".into(), "Still here".into()).unwrap();
            assert_eq!(files(dir.path()), ["yapstack.db"]);
        }
    }

    #[test]
    fn a_copy_on_another_phone_is_another_device() {
        let site = |db: &LibraryDatabase| -> Vec<u8> {
            db.writer
                .lock()
                .unwrap()
                .query_row("SELECT crsql_site_id()", [], |r| r.get(0))
                .unwrap()
        };
        let (_dir, path, db) = library(&["a"]);
        db.convert_for_sync(ROOM, ConversionStop::new()).unwrap();
        let first = site(&db);
        drop(db);
        let elsewhere = tempfile::tempdir().unwrap();
        let copy = elsewhere.path().join("yapstack.db");
        std::fs::copy(&path, &copy).unwrap();

        for id in [Some("phone"), None, Some("phone")] {
            assert_eq!(site(&open_as(&path, id)), first, "{id:?}");
        }
        let db = open_as(&copy, Some("new phone"));
        let second = site(&db);
        assert_ne!(second, first);
        db.rename_session("a".into(), "Renamed there".into())
            .unwrap();
        let authors = |sql: &str| count(&db.writer.lock().unwrap(), sql);
        assert_eq!(
            authors(
                "SELECT count(*) FROM crsql_changes \
                 WHERE val = 'Renamed there' AND site_id = crsql_site_id()"
            ),
            1
        );
        assert_eq!(
            authors(
                "SELECT count(*) FROM crsql_changes \
                 WHERE \"table\" = 'segments' AND site_id = crsql_site_id()"
            ),
            0
        );
        drop(db);
        assert_eq!(site(&open_as(&copy, Some("new phone"))), second);
        assert_eq!(site(&open_as(&path, Some("phone"))), first);
    }

    #[test]
    fn a_phone_that_cannot_read_its_id_does_not_convert() {
        let (dir, path, db) = library(&["a"]);
        drop(db);
        let db = open_as(&path, None);
        assert!(db.convert_for_sync(ROOM, ConversionStop::new()).is_err());
        assert!(!synced(&db));
        assert_eq!(files(dir.path()), ["yapstack.db"]);
    }

    #[test]
    fn a_full_phone_is_told_how_much_space_it_needs() {
        let (dir, _, db) = library(&["a"]);
        let ConversionOutcome::NeedsSpace { bytes } =
            db.convert_for_sync(0, ConversionStop::new()).unwrap()
        else {
            panic!("converted without space");
        };
        assert!(!synced(&db));
        assert_eq!(files(dir.path()), ["yapstack.db"]);
        assert_eq!(
            db.convert_for_sync(bytes, ConversionStop::new()).unwrap(),
            ConversionOutcome::Converted
        );
    }

    #[test]
    fn the_app_reads_and_saves_all_the_way_through() {
        let (_dir, _, db) = library(&["a"]);
        let done = AtomicBool::new(false);
        std::thread::scope(|threads| {
            for _ in 0..2 {
                threads.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        assert_eq!(db.search("budget".into()).unwrap().len(), 1);
                        assert_eq!(db.transcript("a".into()).unwrap().len(), 1);
                    }
                });
            }
            let saves = threads.spawn(|| {
                let mut saves = 0;
                while !done.load(Ordering::Relaxed) {
                    saves += 1;
                    db.rename_session("a".into(), saves.to_string()).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(400));
                }
                saves
            });
            // Set even if the conversion fails, so the threads end.
            let outcome = db.convert_for_sync(ROOM, ConversionStop::new());
            std::thread::sleep(std::time::Duration::from_millis(500));
            done.store(true, Ordering::Relaxed);
            let saves: i32 = saves.join().unwrap();
            outcome.unwrap();
            assert_eq!(db.sessions().unwrap()[0].title, saves.to_string());
        });
    }

    /// A folder where SQLite wants its log keeps the library from opening, as a full disk does.
    #[test]
    fn a_library_that_cannot_reopen_opens_on_its_next_use() {
        for renamed in [true, false] {
            let (dir, path, db) = library(&["a"]);
            let (log, moved) = (sidecar(&path, "-wal"), dir.path().join("moved"));
            let outcome = db.convert(ROOM, &ConversionStop::default(), &|at| {
                if at == Step::CopyKept {
                    std::fs::create_dir(&log).unwrap();
                    if !renamed {
                        std::fs::remove_file(staging_path(&path)).unwrap();
                    }
                }
            });
            match outcome {
                Ok(outcome) => assert_eq!((outcome, renamed), (ConversionOutcome::Converted, true)),
                Err(_) => assert!(!renamed),
            }
            for _ in 0..2 {
                let LibraryError::Failed { message } =
                    db.rename_session("a".into(), "Lost".into()).unwrap_err();
                assert!(message.contains("unable to open"), "{message}");
            }

            std::fs::rename(&log, &moved).unwrap();
            db.insert_recorded_session(recording("b")).unwrap();
            assert_eq!(ids(&db), ["a", "b"]);
            assert_eq!(synced(&db), renamed);
            assert_eq!(kept_copy(&path).exists(), renamed);
            assert_eq!(
                db.convert_for_sync(ROOM, ConversionStop::new()).unwrap(),
                ConversionOutcome::Converted
            );
            assert_eq!(ids(&open(&path)), ["a", "b"]);
        }
    }

    #[test]
    fn only_a_want_of_space_is_called_that() {
        let explained = |text: &str, room| explain(LibraryError::new(text), room, 100).to_string();
        // The app looks for "no space left".
        let no_space =
            |text: &str| format!("There is no space left to convert the library: {text}");
        for sure in [
            "database or disk is full",
            "No space left on device (os error 28)",
        ] {
            for room in [Some(0), Some(100), None] {
                assert_eq!(explained(sure, room), no_space(sure));
            }
        }
        for vague in [
            "SQL logic error",
            "unable to open database file",
            "disk I/O error",
            "sqlite3_crsqlite_init failed (rc=1)",
        ] {
            assert_eq!(explained(vague, Some(99)), no_space(vague));
            assert_eq!(explained(vague, Some(100)), vague);
            assert_eq!(explained(vague, None), vague);
        }
        for other in [MISMATCH, "database is locked", "no such table: notes"] {
            assert_eq!(explained(other, Some(0)), other);
        }

        let (_dir, path, _db) = library(&["a"]);
        let staging = Staging::new(&path);
        let free = staging.room().unwrap();
        assert!(free > 0);
        std::fs::write(&staging.0, vec![7; 50_000_000]).unwrap();
        // The copy counts as space the conversion had. Other programs may use some meanwhile.
        assert!(staging.room().unwrap() + 40_000_000 > free);
        staging.clear();
        std::fs::remove_dir(staging.0.parent().unwrap()).unwrap();
        assert!(staging.room().is_some());
    }

    /// Prints what a conversion costs, and checks that it asks for enough space, on a large
    /// library of ordinary recordings (200 sessions with 90,000 segments) and on the kinds that
    /// grow most. Run in release with `--ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn measure_large_libraries() {
        let sentence = "Then we looked at the plan and agreed to come back to it next week, once \
                        the numbers from the other team are in.";
        for (name, sessions, each, text, dictations) in [
            ("ordinary", 200, 450, sentence, 3_000),
            ("one-word segments", 200, 450, "ok", 0),
            ("one-word recordings", 60_000, 1, "ok", 0),
            ("only dictations", 0, 1, "", 150_000),
        ] {
            println!("{name}");
            measure(sessions, each, text, dictations);
        }
    }

    fn measure(sessions: u32, each: u32, text: &str, dictations: u32) {
        let (_dir, path, db) = library(&[]);
        db.writer
            .write(|tx| {
                tx.execute_batch(&format!(
                    "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT {sessions}) \
                     INSERT INTO sessions (id, title, source, status, session_type) \
                     SELECT 's' || i, 'Session ' || i, 'MicOnly', 'completed', 'transcription' FROM n; \
                     WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT {each}) \
                     INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
                       chunk_duration_seconds, confidence, chunk_index) \
                     SELECT lower(hex(randomblob(16))), sessions.id, 'Mic', '{text} ' || i, \
                       i * 8.0, 8.0, 1.0, i FROM sessions, n; \
                     WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT {dictations}) \
                     INSERT INTO dictation_history (id, slot_id, slot_name, input_text, \
                       output_text, output_action) \
                     SELECT 'd' || i, '1', 'Default', 'hi ' || i, 'Hi ' || i, 'paste' FROM n;"
                ))?;
                Ok(())
            })
            .unwrap();
        let on_disk = || -> u64 {
            [path.parent(), staging_path(&path).parent()]
                .into_iter()
                .filter_map(|folder| std::fs::read_dir(folder?).ok())
                .flatten()
                .filter_map(|file| file.ok()?.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        };
        // Its log counted as part of the library would hide some of the growth.
        db.writer
            .lock()
            .unwrap()
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .unwrap();
        // Everything in the library's folder at its fullest, the kept copy counted in full.
        let (before, peak, done) = (on_disk(), AtomicU64::new(0), AtomicBool::new(false));
        let needed = space_needed(&path);
        let started = std::time::Instant::now();
        let outcome = std::thread::scope(|threads| {
            threads.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    peak.fetch_max(on_disk(), Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            });
            // The kept copy and the converted one are both there only for a moment.
            let outcome = db.convert(ROOM, &ConversionStop::default(), &|_| {
                peak.fetch_max(on_disk(), Ordering::Relaxed);
            });
            done.store(true, Ordering::Relaxed);
            outcome.unwrap()
        });
        let megabytes = |bytes: u64| bytes as f64 / 1e6;
        let extra = peak.into_inner() - before;
        println!(
            "  {:.2?}: {:.1} MB became {:.1} MB, at most {:.1} MB more on disk, asks for {:.1} MB",
            started.elapsed(),
            megabytes(size(&kept_copy(&path))),
            megabytes(size(&path)),
            megabytes(extra),
            megabytes(needed)
        );
        assert_eq!(outcome, ConversionOutcome::Converted);
        // The fixed part is for small libraries and doesn't count here.
        assert!(extra < needed - EMPTY_LIBRARY);
    }
}
