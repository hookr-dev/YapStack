//! Which AI apps are connected right now (ADR 0009). While its client is
//! connected, each server process holds an OS lock on its own file in
//! [`CONNECTED_DIR`]. The OS drops the lock however the process ends, so a
//! crashed server never reads as connected.
//!
//! The client id is in the file's name because Windows refuses to read a
//! locked file through another handle.

use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::io::{self, ErrorKind};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::agents::client_key;

const CONNECTED_DIR: &str = "agents-connected";
const EXTENSION: &str = "lock";

/// An unlocked file this young may belong to a server that has created it but
/// not locked it yet.
const STALE_AFTER: Duration = Duration::from_secs(60);

/// This process's entry. The client reads as connected until it is dropped
/// or the process ends.
#[derive(Debug)]
pub struct Connection {
    _lock: File,
}

/// Marks `client` as connected.
pub fn register(app_dir: &Path, client: &str) -> io::Result<Connection> {
    let dir = app_dir.join(CONNECTED_DIR);
    match std::fs::create_dir(&dir) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    claim(&dir.join(format!(
        "{}.{}-{}.{EXTENSION}",
        client_key(client),
        std::process::id(),
        since_epoch.as_nanos(),
    )))
}

/// Waits for the lock, so a probe from [`connected`] can't make it miss.
fn claim(path: &Path) -> io::Result<Connection> {
    let file = File::create_new(path)?;
    file.lock()?;
    Ok(Connection { _lock: file })
}

/// The connected clients, each with its number of server processes. Removes
/// files that ended servers left behind.
pub fn connected(app_dir: &Path) -> io::Result<BTreeMap<&'static str, u32>> {
    let mut clients = BTreeMap::new();
    let entries = match std::fs::read_dir(app_dir.join(CONNECTED_DIR)) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(clients),
        entries => entries?,
    };
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != EXTENSION) {
            continue;
        }
        let Ok(file) = File::open(&path) else {
            continue;
        };
        // Shared, so two readers never take each other for a server.
        match file.try_lock_shared() {
            Err(TryLockError::WouldBlock) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let client = client_key(name.split('.').next().unwrap_or_default());
                *clients.entry(client).or_default() += 1;
            }
            Err(TryLockError::Error(_)) => {}
            Ok(()) => {
                let stale = file
                    .metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > STALE_AFTER));
                drop(file);
                if stale {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }
    Ok(clients)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(app_dir: &Path) -> usize {
        std::fs::read_dir(app_dir.join(CONNECTED_DIR))
            .unwrap()
            .count()
    }

    fn age(path: &Path, by: Duration) {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - by)
            .unwrap();
    }

    #[test]
    fn a_client_is_connected_while_its_entry_is_held() {
        let dir = tempfile::tempdir().unwrap();
        assert!(connected(dir.path()).unwrap().is_empty());

        let first = register(dir.path(), "claude-code").unwrap();
        let second = register(dir.path(), "claude-code").unwrap();
        let cursor = register(dir.path(), "cursor").unwrap();
        assert_eq!(
            connected(dir.path()).unwrap(),
            BTreeMap::from([("claude-code", 2), ("cursor", 1)])
        );

        drop((first, cursor));
        assert_eq!(
            connected(dir.path()).unwrap(),
            BTreeMap::from([("claude-code", 1)])
        );
        drop(second);
        assert!(connected(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn unknown_ids_read_as_other_and_never_reach_the_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let _odd = register(dir.path(), "../../some/new app").unwrap();
        let _empty = register(dir.path(), "").unwrap();
        assert_eq!(
            connected(dir.path()).unwrap(),
            BTreeMap::from([("other", 2)])
        );
        assert_eq!(files(dir.path()), 2);
    }

    #[test]
    fn only_free_files_past_the_grace_period_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let entries = dir.path().join(CONNECTED_DIR);
        std::fs::create_dir(&entries).unwrap();
        let old = STALE_AFTER * 2;

        // Created, not locked yet.
        let fresh = entries.join("cursor.1-1.lock");
        File::create(&fresh).unwrap();
        // Left behind by a server that ended.
        let stale = entries.join("cursor.2-2.lock");
        File::create(&stale).unwrap();
        age(&stale, old);
        // A long session.
        let held = entries.join("codex.3-3.lock");
        let _codex = claim(&held).unwrap();
        age(&held, old);
        // Not ours.
        let foreign = entries.join(".DS_Store");
        File::create(&foreign).unwrap();
        age(&foreign, old);

        assert_eq!(
            connected(dir.path()).unwrap(),
            BTreeMap::from([("codex", 1)])
        );
        assert!(fresh.exists() && held.exists() && foreign.exists());
        assert!(!stale.exists());
    }

    #[test]
    fn a_reader_is_not_a_connection_and_a_server_waits_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let entries = dir.path().join(CONNECTED_DIR);
        std::fs::create_dir(&entries).unwrap();
        let path = entries.join("cursor.1-1.lock");
        let server = File::create_new(&path).unwrap();

        let probe = File::open(&path).unwrap();
        probe.try_lock_shared().unwrap();
        assert!(connected(dir.path()).unwrap().is_empty());
        assert!(matches!(server.try_lock(), Err(TryLockError::WouldBlock)));

        let waiting = std::thread::spawn(move || server.lock().map(|()| server));
        drop(probe);
        let _server = waiting.join().unwrap().unwrap();
        assert_eq!(
            connected(dir.path()).unwrap(),
            BTreeMap::from([("cursor", 1)])
        );
    }

    #[test]
    fn a_missing_data_folder_is_an_error_not_a_new_folder() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nowhere");
        assert!(register(&missing, "cursor").is_err());
        assert!(!missing.exists());
    }
}
