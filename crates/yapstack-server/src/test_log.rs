// SPDX-License-Identifier: AGPL-3.0-only
//! What the log says, for unit tests that check a warning.
//!
//! One subscriber for every thread, writing to a buffer for each thread, so a test reads only
//! its own log. A subscriber set for one test only would miss events whose log line another
//! thread had reached first, when nothing was listening.

use std::cell::RefCell;
use std::sync::Once;

thread_local! {
    static THREAD_LOG: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

struct ThreadLog;

impl std::io::Write for ThreadLog {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        THREAD_LOG.with(|l| l.borrow_mut().extend_from_slice(bytes));
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Start reading this thread's log, from empty.
pub fn read_log() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let subscriber = tracing_subscriber::fmt()
            .with_writer(|| ThreadLog)
            .with_ansi(false)
            .finish();
        tracing::subscriber::set_global_default(subscriber).unwrap();
    });
    THREAD_LOG.with(|l| l.borrow_mut().clear());
}

/// The warnings in this thread's log that contain `text`.
pub fn warnings(text: &str) -> usize {
    THREAD_LOG.with(|l| {
        String::from_utf8_lossy(&l.borrow())
            .lines()
            .filter(|l| l.contains("WARN") && l.contains(text))
            .count()
    })
}
