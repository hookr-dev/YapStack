// SPDX-License-Identifier: AGPL-3.0-only
//! Making a written file survive a power loss.

use std::path::Path;

/// fsync a file's contents + metadata to stable storage.
///
/// The handle MUST be opened for WRITE. On Windows `sync_all` calls
/// `FlushFileBuffers`, which the kernel only honours on a handle holding
/// `GENERIC_WRITE`; a read-only handle returns `ERROR_ACCESS_DENIED` (os error 5).
/// On unix fsync on a read-only fd is legal, which is why a read-only open passed
/// every macOS test yet broke the live Windows cutover — do NOT "simplify" this back
/// to `File::open`. `write(true)` opens existing content without truncating.
pub fn fsync_file(path: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .sync_all()
}

/// fsync a directory entry so a `rename`/create/remove within it is durable. On unix
/// we open+fsync the directory. On non-unix (Windows) std cannot fsync a directory;
/// this is a documented best-effort no-op — NTFS journals metadata and `MoveFileEx`
/// renames are atomic, and boot recovery re-derives truth from the journal regardless.
pub fn fsync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `fsync_file` MUST open the file for WRITE before `sync_all`. On unix a read-only
    /// open would also pass here, so this test's real job is to PIN the write-access open
    /// (a read-only `File::open` returns ERROR_ACCESS_DENIED / os error 5 on Windows).
    #[test]
    fn fsync_file_succeeds_on_freshly_written_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("durable.bin");
        std::fs::write(&path, b"payload").unwrap();
        // The exact call `write_journal`/`copy_into_live` make: must not error.
        fsync_file(&path).expect("fsync_file must succeed on a write-opened handle");
        // Opening for write must not have truncated the existing content.
        assert_eq!(std::fs::read(&path).unwrap(), b"payload");
    }
}
