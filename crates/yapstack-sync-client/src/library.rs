// SPDX-License-Identifier: AGPL-3.0-only
//! The library file, and the app that has it open.

use std::sync::{Arc, MutexGuard};

/// The app's own connections to its library, which have to let go of the file while turning on
/// sync replaces it.
pub trait LibraryHost {
    /// Folds the `-wal` into the file and closes every connection. If that can't be done
    /// completely, it is an `Err` and the library stays open. Until [`Self::reopen`], reads fail
    /// in a way the app tries again; writes wait, because the caller holds the write turn.
    fn close_for_swap(&self) -> rusqlite::Result<()>;
    /// Opens whatever file is at the library's path now.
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
