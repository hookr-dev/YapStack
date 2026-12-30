// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in and the device's identity, read once and then kept in memory.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use crate::identity::{load_identity_or_none_if_damaged, store_identity_to_store, DeviceIdentity};
use crate::secrets::SessionStore;
use crate::session_file::session_store_lock;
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

/// Shown when the store that holds the sign-in and the device's key gave no answer.
pub const STORAGE_UNREADABLE: &str = "Couldn't read this device's password storage. Try again.";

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

/// Populate the cache from the backing store ONCE. Subsequent calls are a cheap flag check
/// and never touch the store (hence never the keychain). Safe to call from any thread. The
/// first call of the boot (whichever path reaches it) emits the once-per-boot session trace.
pub fn ensure_cache_loaded(store: &impl SessionStore) {
    if cred_cache()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .loaded
    {
        // Cache already warm (e.g. a sign-in write beat the boot read). Still guarantee the
        // once-per-boot trace fires — it is idempotent and reads the current cache state.
        store.log_session_boot_trace(false);
        return;
    }
    // R10 fix 3: distinguish a genuine signed-out (`Ok(None)` → cache it) from a store READ
    // FAILURE (`Err` → do NOT mark loaded, so a later poll-driven access retries). Previously
    // `.ok().flatten()` collapsed both into a cached signed-out for the whole process lifetime,
    // so one transient read wedged the session as signed-out until the next launch (stopping
    // the drain — the incomplete-pull driver).
    let (session, identity, loaded_ok) = resolve_cache_from_reads(
        store.load_session_from_store(),
        load_identity_or_none_if_damaged(store),
    );
    {
        let mut g = cred_cache().write().unwrap_or_else(|e| e.into_inner());
        if !g.loaded {
            g.session = session;
            g.identity = identity;
            // Only mark the cache loaded when BOTH reads succeeded. On a read error we leave
            // `loaded = false`; the next access (polled ~5s, no hot loop) retries. This is
            // deliberately bounded — accesses are poll-driven, so there is no retry storm.
            g.loaded = loaded_ok;
        }
    }
    // Log AFTER the cache is populated (and the write lock released) so the trace reflects the
    // resolved state, exactly once per boot — reporting a read error distinctly.
    store.log_session_boot_trace(!loaded_ok);
}

/// Signed-in session, served from the in-memory cache (loaded from the store on first use).
/// Reads NEVER hit the keychain after the initial warm-up (T020). `Ok(None)` means nobody is
/// signed in; a store that couldn't be read is [`STORAGE_UNREADABLE`], and the next call reads
/// it again.
pub fn load_session(store: &impl SessionStore) -> Result<Option<Session>, String> {
    ensure_cache_loaded(store);
    let g = cred_cache().read().unwrap_or_else(|e| e.into_inner());
    match &g.session {
        None if !g.loaded => Err(STORAGE_UNREADABLE.to_string()),
        session => Ok(session.clone()),
    }
}

/// Persist the session to the backing store AND refresh the cache in lock-step.
pub fn store_session(store: &impl SessionStore, s: &Session) -> Result<(), String> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    store.store_session_to_store_locked(s)?;
    // Under the same lock, or a later save could be overtaken and its keys forgotten here.
    let mut g = cred_cache().write().unwrap_or_else(|e| e.into_inner());
    g.session = Some(s.clone());
    g.loaded = true;
    Ok(())
}

/// Field-merge update of the CURRENT signed-in session (item 4), the cache-backed sibling of
/// [`crate::session_file::update_session_wrapped`]. Re-reads the persisted session (bypassing the in-memory cache so
/// a token the drain rotated concurrently is observed), applies `f` to merge only the caller-
/// owned fields, writes it back, and refreshes the cache in lock-step. Used by commands that
/// mutate a NARROW field set after a network round-trip (e.g. `sync_approve_device` owns
/// `{roster_counter, roster_fingerprint}`) so they can never clobber the drain-rotated
/// `{bearer, refresh_token}`. Returns the merged session.
pub fn update_session<F: FnOnce(&mut Session)>(
    store: &impl SessionStore,
    f: F,
) -> Result<Session, String> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // Re-read from the BACKING STORE, not the cache: the drain persists a rotated token
    // straight to the store, and the cache copy this command captured at entry is stale.
    let mut merged = store
        .load_session_from_store()?
        .ok_or_else(|| "not signed in".to_string())?;
    f(&mut merged);
    store.store_session_to_store_locked(&merged)?;
    // Under the same lock, as in `store_session`.
    let mut g = cred_cache().write().unwrap_or_else(|e| e.into_inner());
    g.session = Some(merged.clone());
    g.loaded = true;
    Ok(merged)
}

/// Device identity, served from the cache (loaded from the store on first use). `Ok(None)` makes
/// the caller a new device, so it is never taken from the cache, which can hold a sign-in saved
/// after the identity couldn't be read: the store itself has to say that there is none.
pub fn load_identity(store: &impl SessionStore) -> Result<Option<DeviceIdentity>, String> {
    ensure_cache_loaded(store);
    let cached = cred_cache()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .identity
        .clone();
    match cached {
        Some(id) => Ok(Some(id)),
        None => load_identity_or_none_if_damaged(store).map_err(|_| STORAGE_UNREADABLE.to_string()),
    }
}

/// Persist the identity to the backing store AND refresh the cache in lock-step.
pub fn store_identity(store: &impl SessionStore, id: &DeviceIdentity) -> Result<(), String> {
    store_identity_to_store(store, id)?;
    let mut g = cred_cache().write().unwrap_or_else(|e| e.into_inner());
    g.identity = Some(id.clone());
    g.loaded = true;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::identity::{load_identity_from_store, load_or_create_device_identity};
    use crate::secrets::{SecretStore, KEYCHAIN_ACCOUNT_IDENTITY};
    use crate::session_file::*;
    use crate::test_support::{sample_session, temp_enc_path, MemoryStore};
    use base64::Engine as _;
    use std::path::PathBuf;
    use std::time::Duration;

    /// An app's store as it should be: the sealed file, with its key in memory.
    struct SealedStore(KeychainSessionKeyStore<MemoryStore>, PathBuf);
    impl SecretStore for SealedStore {
        fn get(&self, account: &str) -> Result<Option<String>, String> {
            self.0 .0.get(account)
        }
        fn set(&self, account: &str, value: &str) -> Result<(), String> {
            self.0 .0.set(account, value)
        }
        fn delete(&self, account: &str, reason: &str) -> Result<(), String> {
            self.0 .0.delete(account, reason)
        }
    }
    impl SessionStore for SealedStore {
        fn load_session_from_store(&self) -> Result<Option<Session>, String> {
            load_session_wrapped(&self.0, &self.1)
        }
        fn store_session_to_store(&self, s: &Session) -> Result<(), String> {
            store_session_wrapped(&self.0, &self.1, s)
        }
        fn store_session_to_store_locked(&self, s: &Session) -> Result<(), String> {
            store_session_wrapped_locked(&self.0, &self.1, s)
        }
        fn clear_session_from_store(&self) -> Result<(), String> {
            clear_session_wrapped(&self.0, &self.1)
        }
        fn log_session_boot_trace(&self, _read_error: bool) {}
    }

    /// Runs `a` and `b` 100 times each, at once. A save that waits for itself fails the test.
    fn at_once(a: impl Fn(i64) + Send + 'static, b: impl Fn(i64) + Send + 'static) {
        let (done, wait) = std::sync::mpsc::channel();
        let jobs: [Box<dyn Fn(i64) + Send>; 2] = [Box::new(a), Box::new(b)];
        for job in jobs {
            let done = done.clone();
            std::thread::spawn(move || {
                (1..=100).for_each(job);
                done.send(()).unwrap();
            });
        }
        for _ in 0..2 {
            wait.recv_timeout(Duration::from_secs(60))
                .expect("both finish");
        }
    }

    #[test]
    fn saves_at_the_same_time_keep_one_whole_sign_in_and_lose_no_change() {
        let _turn = empty_cache();
        let path = temp_enc_path();
        let key = KeychainSessionKeyStore(MemoryStore::default());
        let store = Arc::new(SealedStore(key, path.clone()));
        let saved = |s: &SealedStore| s.load_session_from_store().unwrap().expect("signed in");

        // Two whole sign-ins: the file is one of them, never a mix and never unreadable.
        let save = |email: &str| {
            let (store, mut s) = (store.clone(), sample_session());
            s.email = email.into();
            s.bearer = email.into();
            move |_| store_session(&*store, &s).unwrap()
        };
        at_once(save("a"), save("b"));
        let s = saved(&store);
        assert_eq!(s.email, s.bearer);

        // Two changes to different fields: each is read again under the lock, so both stay.
        let (list, token) = (store.clone(), store.clone());
        at_once(
            move |_| drop(update_session(&*list, |s| s.roster_counter += 1).unwrap()),
            move |n| drop(update_session(&*token, |s| s.bearer = n.to_string()).unwrap()),
        );
        let s = saved(&store);
        assert_eq!(s.roster_counter, sample_session().roster_counter + 100);
        assert_eq!(s.bearer, "100");
        store.clear_session_from_store().unwrap();
        assert!(store.load_session_from_store().unwrap().is_none() && !path.exists());
    }

    /// Everything in memory, with reads that can be made to fail while writes work.
    #[derive(Default)]
    pub(crate) struct Flaky {
        kept: MemoryStore,
        pub(crate) session_fails: AtomicBool,
        pub(crate) secrets_fail: AtomicBool,
        /// Only the secret of this name can't be read.
        pub(crate) fails_for: std::sync::Mutex<Option<String>>,
    }
    impl SecretStore for Flaky {
        fn get(&self, account: &str) -> Result<Option<String>, String> {
            let this_one = self.fails_for.lock().unwrap().as_deref() == Some(account);
            if this_one || self.secrets_fail.load(Ordering::Relaxed) {
                return Err("no answer".into());
            }
            self.kept.get(account)
        }
        fn set(&self, account: &str, value: &str) -> Result<(), String> {
            self.kept.set(account, value)
        }
        fn delete(&self, account: &str, reason: &str) -> Result<(), String> {
            self.kept.delete(account, reason)
        }
    }
    impl SessionStore for Flaky {
        fn load_session_from_store(&self) -> Result<Option<Session>, String> {
            if self.session_fails.load(Ordering::Relaxed) {
                return Err("no answer".into());
            }
            let json = self.kept.get("session")?;
            Ok(json.map(|j| serde_json::from_str(&j).unwrap()))
        }
        fn store_session_to_store(&self, s: &Session) -> Result<(), String> {
            self.store_session_to_store_locked(s)
        }
        fn store_session_to_store_locked(&self, s: &Session) -> Result<(), String> {
            self.kept.set("session", &serde_json::to_string(s).unwrap())
        }
        fn clear_session_from_store(&self) -> Result<(), String> {
            self.kept.delete("session", "test")
        }
        fn log_session_boot_trace(&self, _read_error: bool) {}
    }

    /// The cache is one for the whole process, so tests that go through it take turns, each
    /// starting with an empty one.
    pub(crate) fn empty_cache() -> std::sync::MutexGuard<'static, ()> {
        static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        *cred_cache().write().unwrap_or_else(|e| e.into_inner()) = CredCacheInner::default();
        turn
    }

    pub(crate) fn known_device(store: &Flaky) -> DeviceIdentity {
        let id = DeviceIdentity {
            client_id: uuid::Uuid::from_u128(42),
            device_sk_b64: crate::B64.encode([5u8; 32]),
        };
        store_identity_to_store(store, &id).unwrap();
        id
    }

    #[test]
    fn a_device_whose_storage_cant_be_read_is_never_replaced() {
        let _turn = empty_cache();
        let store = Flaky::default();
        let known = known_device(&store);
        let before = store.kept.get(KEYCHAIN_ACCOUNT_IDENTITY).unwrap();
        for (session_fails, secrets_fail) in [(true, true), (false, true), (true, false)] {
            store.session_fails.store(session_fails, Ordering::Relaxed);
            store.secrets_fail.store(secrets_fail, Ordering::Relaxed);
            let told = load_or_create_device_identity(&store).expect_err("nothing is made");
            assert_eq!(told, STORAGE_UNREADABLE);
            assert_eq!(store.kept.get(KEYCHAIN_ACCOUNT_IDENTITY).unwrap(), before);
        }
        store.session_fails.store(false, Ordering::Relaxed);
        store.secrets_fail.store(false, Ordering::Relaxed);
        let (_, id) = load_or_create_device_identity(&store).unwrap();
        assert_eq!(id, known.client_id, "trying again finds the same device");
    }

    #[test]
    fn saving_a_sign_in_doesnt_hide_a_device_that_wasnt_read() {
        let _turn = empty_cache();
        let store = Flaky::default();
        let known = known_device(&store);
        store.secrets_fail.store(true, Ordering::Relaxed);
        store_session(&store, &sample_session()).unwrap();
        load_or_create_device_identity(&store).expect_err("still not read");
        store.secrets_fail.store(false, Ordering::Relaxed);
        let (_, id) = load_or_create_device_identity(&store).unwrap();
        assert_eq!(id, known.client_id);
    }

    #[test]
    fn a_damaged_device_entry_is_replaced_at_sign_in() {
        let _turn = empty_cache();
        let store = Flaky::default();
        store.set(KEYCHAIN_ACCOUNT_IDENTITY, "{").unwrap();
        let (_, id) = load_or_create_device_identity(&store).unwrap();
        let saved = load_identity_from_store(&store).unwrap().unwrap();
        assert_eq!(saved.client_id, id);
    }

    #[test]
    fn a_failed_read_is_never_nobody_signed_in() {
        let _turn = empty_cache();
        let store = Flaky::default();
        store.store_session_to_store(&sample_session()).unwrap();
        store.session_fails.store(true, Ordering::Relaxed);
        assert_eq!(load_session(&store).err().unwrap(), STORAGE_UNREADABLE);
        // The next call reads it again.
        store.session_fails.store(false, Ordering::Relaxed);
        assert!(load_session(&store).unwrap().is_some());

        // A sign-in that could be read stays usable while the device's entry can't be.
        *cred_cache().write().unwrap() = CredCacheInner::default();
        store.secrets_fail.store(true, Ordering::Relaxed);
        assert!(load_session(&store).unwrap().is_some());
    }

    #[test]
    fn a_change_to_the_sign_in_is_seen_at_once() {
        let _turn = empty_cache();
        let store = Flaky::default();
        store_session(&store, &sample_session()).unwrap();
        update_session(&store, |s| s.bearer = "renewed".into()).unwrap();
        assert_eq!(load_session(&store).unwrap().unwrap().bearer, "renewed");
    }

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
