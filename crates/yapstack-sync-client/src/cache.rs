// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in and the device's identity, read once and then kept in memory.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use crate::identity::DeviceIdentity;
use crate::types::Session;

// ----- In-memory credential cache (T020) -----
//
// The backing store is read ONCE (at boot, and re-populated on each sign-in) into this
// process-wide cache; every subsequent READ (the polled `sync_status`, the drain's
// `client_id`, roster building) is served from here, NOT from the store. WRITES update the
// store AND this cache in lock-step, so a freshly signed-in / signed-out / enabled state is
// reflected immediately with no staleness. Net effect: the keychain is touched ~once per
// launch / sign-in rather than ~once per status poll (the macOS prompt SPAM this fixes).
//
// A module-global (mirroring `pending_login_cell`) so the boot hook and the free identity
// helpers reach it without threading `State` through every command; the same handle is also
// registered as Tauri managed state in lib.rs setup.

#[derive(Default)]
pub struct CredCacheInner {
    pub loaded: bool,
    pub session: Option<Session>,
    pub identity: Option<DeviceIdentity>,
}

/// Process-wide credential cache handle (also registered as Tauri managed state).
pub type SyncCredCache = Arc<RwLock<CredCacheInner>>;

pub fn cred_cache() -> &'static SyncCredCache {
    static CACHE: OnceLock<SyncCredCache> = OnceLock::new();
    CACHE.get_or_init(|| Arc::new(RwLock::new(CredCacheInner::default())))
}

/// A clone of the shared cache handle, for registration as Tauri managed state in lib.rs.
pub fn cred_cache_handle() -> SyncCredCache {
    cred_cache().clone()
}

/// Decide the cache state from the two backing-store reads (R10 fix 3). A clean `Ok(None)` is
/// a genuine signed-out and IS cached; an `Err` is a transient read failure that must NOT mark
/// the cache loaded (so a later access retries). Returns `(session, identity, loaded_ok)` where
/// `loaded_ok` is false iff either read failed. Pure + logging-only, so the swallow-vs-retry
/// decision is unit-testable without the real keychain.
pub fn resolve_cache_from_reads(
    session_read: Result<Option<Session>, String>,
    identity_read: Result<Option<DeviceIdentity>, String>,
) -> (Option<Session>, Option<DeviceIdentity>, bool) {
    let read_failed = session_read.is_err() || identity_read.is_err();
    let (session, session_err) = match session_read {
        Ok(s) => (s, None),
        Err(e) => (None, Some(e)),
    };
    let (identity, identity_err) = match identity_read {
        Ok(i) => (i, None),
        Err(e) => (None, Some(e)),
    };
    // R10.1 N3: this resolver runs on every ~5s poll while the cache is unloaded, so an
    // UNCONDITIONAL warn on a persistently-failing store grows the log without bound. Gate it to
    // the transition edges only — log the FIRST failure and the recovery, stay silent in between
    // — the same discipline as `fail_surface_step` (R2 drain logging). The tuple result is
    // unchanged, so the swallow-vs-retry decision remains exactly as before.
    let mut prev = SESSION_READ_PREV_FAILED.load(Ordering::Relaxed);
    let edge = read_log_step(&mut prev, read_failed);
    SESSION_READ_PREV_FAILED.store(prev, Ordering::Relaxed);
    match edge {
        ReadLogEdge::Failure => tracing::warn!(
            session_err = session_err.as_deref().unwrap_or("-"),
            identity_err = identity_err.as_deref().unwrap_or("-"),
            "sync boot: credential store read FAILED — leaving cache unloaded so a later access retries (NOT caching signed-out); throttled: silent until it recovers"
        ),
        // R10.1 N2: `session_present` is the honest correction of the `Once`-guarded boot
        // trace's permanent `session_present="error"` verdict — whether a session actually
        // came back, the smoking-gun field for the Windows session-loss investigation. It is
        // the freshly-read value, not the cache, so it cannot report a stale presence.
        ReadLogEdge::Recovery => tracing::info!(
            session_present = session.is_some(),
            "sync boot: credential store read recovered — cache now loads normally (was previously failing)"
        ),
        ReadLogEdge::Silent => {}
    }
    (session, identity, !read_failed)
}

/// Transition state for the R10.1 N3 read-failure log throttle: `true` once the last resolve
/// saw a failed store read. Only the OK→FAIL and FAIL→OK edges log; the steady-failing polls in
/// between are silent (the unbounded log growth this fixes).
static SESSION_READ_PREV_FAILED: AtomicBool = AtomicBool::new(false);

/// Which (if any) log line a store-read outcome warrants, given the previous failed-state.
#[derive(Debug, PartialEq, Eq)]
enum ReadLogEdge {
    Silent,
    Failure,
    Recovery,
}

/// Pure edge detector (shared with the tests): log the FIRST failure (OK→FAIL) and the
/// recovery (FAIL→OK), stay silent while the state is unchanged. Advances `prev` in place —
/// the same discipline as `fail_surface_step` for the drain.
fn read_log_step(prev_failed: &mut bool, now_failed: bool) -> ReadLogEdge {
    let edge = match (*prev_failed, now_failed) {
        (false, true) => ReadLogEdge::Failure,
        (true, false) => ReadLogEdge::Recovery,
        _ => ReadLogEdge::Silent,
    };
    *prev_failed = now_failed;
    edge
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::sample_session;

    #[test]
    fn boot_read_error_leaves_cache_unloaded_for_retry() {
        // R10 fix 3: a transient store READ error (Err) must NOT be cached as signed-out —
        // `resolve_cache_from_reads` returns loaded=false so a later poll-driven access
        // retries. A clean Ok(None) IS a genuine signed-out and marks the cache loaded.
        let (s, i, loaded) = resolve_cache_from_reads(Err("boom".into()), Ok(None));
        assert!(s.is_none() && i.is_none());
        assert!(
            !loaded,
            "a read Err must leave the cache UNLOADED (retry), not cache signed-out"
        );

        // A clean signed-out marks the cache loaded (no needless retry).
        let (_, _, loaded_clean) = resolve_cache_from_reads(Ok(None), Ok(None));
        assert!(
            loaded_clean,
            "a clean Ok(None) is a genuine signed-out → cache it"
        );

        // A subsequent SUCCESSFUL read populates the cache.
        let (s3, _, loaded3) = resolve_cache_from_reads(Ok(Some(sample_session())), Ok(None));
        assert!(
            s3.is_some() && loaded3,
            "a later successful read populates the cache"
        );

        // An identity-read error alone also blocks marking loaded.
        let (_, _, loaded4) = resolve_cache_from_reads(Ok(None), Err("id-boom".into()));
        assert!(
            !loaded4,
            "an identity read Err also leaves the cache unloaded"
        );
    }

    #[test]
    fn read_log_step_logs_first_failure_and_recovery_only() {
        // R10.1 N3: transition-gated — the FIRST failure and the recovery log; steady-state
        // failing polls and steady-state healthy polls are silent (bounded log growth).
        let mut prev = false;
        // First failure surfaces.
        assert_eq!(read_log_step(&mut prev, true), ReadLogEdge::Failure);
        // Repeated failures are silent (this is the unbounded-warn fix).
        assert_eq!(read_log_step(&mut prev, true), ReadLogEdge::Silent);
        assert_eq!(read_log_step(&mut prev, true), ReadLogEdge::Silent);
        // Recovery surfaces once.
        assert_eq!(read_log_step(&mut prev, false), ReadLogEdge::Recovery);
        // Steady healthy is silent.
        assert_eq!(read_log_step(&mut prev, false), ReadLogEdge::Silent);
        // A fresh failure edge surfaces again (no permanent suppression).
        assert_eq!(read_log_step(&mut prev, true), ReadLogEdge::Failure);
    }
}
