// SPDX-License-Identifier: AGPL-3.0-only
//! The sync loop on its own thread, the lane that listens for the relay's wake-ups, and the
//! repairs before the first cycle.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::Serialize;
use uuid::Uuid;
use yapstack_sync::conversion::heal_crr_trigger_arity;
use yapstack_sync::transport::{HttpTransport, SyncTransport};
use yapstack_sync::{
    cascade, outbox, schema, state, uniqueness, CrsqlDb, CRSQLITE_ENGINE_VERSION,
    SYNC_SCHEMA_VERSION,
};

use crate::cache::load_session;
use crate::device_watch::ListWatch;
use crate::key_check::*;
use crate::key_stop::note_contradiction;
use crate::library::too_big_to_sync;
use crate::pairing::{self, Background};
use crate::relay::*;
use crate::removed::*;
use crate::renewal::*;
use crate::secrets::SessionStore;
use crate::status::*;
use crate::types::Session;
use crate::version::*;
use crate::wake::*;

/// What the sync loop needs from the app.
///
/// A phone runs this loop too, and there an app is suspended, locked and restarted far more
/// often. What an app has to keep to:
/// - **One process renews the sign-in.** The lock around a renewal and the saved sign-in in memory
///   are one per process. A second process, such as a keyboard, could send the same refresh token
///   again and end the sign-in.
/// - **A locked store is not a sign-out.** While the system's secret store can't be read, the
///   [`SessionStore`] returns an `Err`, never `Ok(None)`.
/// - **Before the first cycle nothing is known.** The published status starts as healthy with
///   nothing pending. "Up to date" is only true once `DrainProgress::last_success` is set.
/// - **Say "catching up" after being suspended.** The loop notices a sleep only by an idle wait
///   that took too long. Suspended in the middle of a cycle, it doesn't
///   ([`DRAIN_IDLE_SINCE_MS`] is 0 then), so the app has to.
/// - **Ask for the device list when the app opens.** A removal isn't saved while the sign-in still
///   works, and the wait of `removed_recheck` counts only the time the device is awake.
/// - **Stop the loop while the app is in the background and not syncing** ([`stop_sync`]). Its
///   thread for local writes wakes up every second, which costs battery.
pub struct DrainHost<S: 'static, F: 'static> {
    pub renewal: &'static RenewalHost<S, F>,
    /// The app's version, which the relay's minimum is compared with.
    pub version: &'static str,
    /// How often a held drain asks again for the device list, or for the account's key:
    /// [`REMOVED_RECHECK`], except in an app's own tests.
    pub removed_recheck: Duration,
    /// What the app does with the sign-in after the loop read and verified the device list, when
    /// sync starts and every 15 minutes. It runs in the background on the loop's thread, and is
    /// dropped when the read and it take longer than a minute. The desktop asks once which
    /// recovery code counts, on a device that is new to the account.
    pub after_list_read: fn(Session) -> Background,
}

// ----- Dedicated single-thread drain runtime (deliverable A) -----

/// Handle to the running drain thread. [`Self::stop`] sets the shutdown flag, the thread exits at
/// the next cycle boundary, and `stop` waits for that. Dropping the handle stops nothing.
pub struct DrainHandle {
    shutdown: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
    /// The independent audio-upload lane thread (S2). Bundled into the same handle so every
    /// existing stop-site (sign-out, re-login re-spawn, enable) tears BOTH lanes down
    /// together — no separate managed state to keep in lock-step.
    audio_shutdown: Arc<AtomicBool>,
    audio_join: Option<std::thread::JoinHandle<()>>,
    /// The SSE wakeup subscriber lane (deliverable 1) + local-write kick debouncer
    /// (deliverable 2). Both only ADD drain wakes; bundled here so they tear down with the
    /// drain. Best-effort: a spawn failure logs and leaves the interval-only drain running.
    sse_shutdown: Option<Arc<AtomicBool>>,
    sse_join: Option<std::thread::JoinHandle<()>>,
    kick_shutdown: Option<Arc<AtomicBool>>,
    kick_join: Option<std::thread::JoinHandle<()>>,
}

impl DrainHandle {
    pub fn stop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.audio_shutdown.store(true, Ordering::SeqCst);
        if let Some(sd) = &self.sse_shutdown {
            sd.store(true, Ordering::SeqCst);
        }
        if let Some(sd) = &self.kick_shutdown {
            sd.store(true, Ordering::SeqCst);
            // Nudge the debouncer off its condvar so it observes the shutdown promptly.
            kick_channel().cv.notify_all();
        }
        // Break the drain's idle wait so it observes the shutdown at once (not after a full
        // interval). Harmless if it is mid-cycle — the loop re-checks `shutdown` at the top.
        drain_wake().notify_one();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        if let Some(join) = self.audio_join.take() {
            let _ = join.join();
        }
        if let Some(join) = self.sse_join.take() {
            let _ = join.join();
        }
        if let Some(join) = self.kick_join.take() {
            let _ = join.join();
        }
    }
}

/// The live drain, and how often sync was told to stop.
#[derive(Default)]
pub struct SyncRuntime {
    pub drain: Option<DrainHandle>,
    pub stops: u64,
}

/// Shared by everything in the app that starts or stops sync. Whoever does so holds the lock until
/// the session says the same, so the two can't cross.
pub type SyncRuntimeState = Arc<Mutex<SyncRuntime>>;

/// Stop every lane, then record it (`record` writes the session) before anything can start
/// again. Blocks while the lanes wind down.
pub fn stop_sync<T>(
    runtime: &SyncRuntimeState,
    record: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let mut rt = runtime.lock().unwrap_or_else(|e| e.into_inner());
    rt.stops += 1;
    if let Some(mut drain) = rt.drain.take() {
        drain.stop();
    }
    record()
}

/// Replace the drain with the one `start` returns, unless sync was stopped since the caller
/// saw `stops_seen`. Turning sync on can take minutes, and stopping it meanwhile must win.
pub fn start_unless_stopped<T>(
    runtime: &SyncRuntimeState,
    stops_seen: u64,
    start: impl FnOnce() -> Result<(DrainHandle, T), String>,
) -> Result<T, String> {
    let mut rt = runtime.lock().unwrap_or_else(|e| e.into_inner());
    if rt.stops != stops_seen {
        return Err(STOPPED_MEANWHILE.to_string());
    }
    if let Some(mut previous) = rt.drain.take() {
        previous.stop();
    }
    let (drain, started) = start()?;
    rt.drain = Some(drain);
    Ok(started)
}

pub const STOPPED_MEANWHILE: &str =
    "Sync stays off: you signed out, switched account or turned it off in the meantime.";

/// Convert every `SYNC_TABLES` table that exists here but isn't a CRR yet (ADR 0006 §3):
/// one a `CreateSyncTable` migration created but didn't convert, when the migration's own
/// rerun at launch didn't finish it either (a backstop: a run can stop or fail between the
/// CREATE and the conversion). Rows
/// written to it in the meantime get clocks and are captured. Then every setup failure
/// whose migration's whole setup is now in place leaves lane status; one still missing an
/// index stays until a restart reruns its migration.
///
/// Takes the write turn: it rebuilds tables on the drain's connection while the app's
/// writer is live. NON-FATAL, like [`heal_crr_trigger_arity`]: a failure is logged and the
/// drain starts anyway, and peers' rows for the table wait in the quarantine.
pub fn heal_unconverted_sync_tables(
    conn: &Connection,
    failures: &yapstack_schema::SyncTableSetupFailures,
) {
    let converted = {
        let _turn = yapstack_common::write_turnstile::WriteTurnstile::process().acquire();
        schema::ensure_sync_tables_crr(conn)
    };
    match converted {
        Ok(tables) if tables.is_empty() => {}
        Ok(tables) => tracing::warn!(
            "sync: converted {} synced table(s) a migration left unconverted: {}",
            tables.len(),
            tables.join(", ")
        ),
        Err(e) => tracing::error!("sync: converting unconverted synced tables failed: {e}"),
    }
    failures.resolve_landed(conn);
}

/// Ready the drain's own connection before its first cycle: the outbox table, then the
/// boot heals in order (unconverted synced tables, out-of-band columns, stale triggers).
/// Only a missing outbox table stops the drain; the heals log and carry on.
pub fn prepare_drain_connection(
    conn: &Connection,
    failures: &yapstack_schema::SyncTableSetupFailures,
) -> Result<(), String> {
    outbox::ensure_outbox_table(conn).map_err(|e| format!("outbox table: {e}"))?;
    // ADR 0006 §3: first finish any synced table a migration created without
    // converting, so the passes below and the first cycle see it as a CRR.
    heal_unconverted_sync_tables(conn, failures);
    // F2 boot-time self-heal: this connection has the crsql extension loaded and
    // the live DB is CRR-prepared by the time any drain starts (start_drain_if_enabled
    // guarantees cutover ran; enable/re-login likewise). A DB that was CRR-prepared by
    // a build PRIOR to the cutover fix above — or that gains new OUT_OF_BAND_ALTERS
    // entries in a future update — is missing those CRR-tracked columns, so every
    // incoming change for them quarantines (is_unknown_column) and never replays. Apply
    // the codified alters here once, on the drain's own connection, BEFORE the loop:
    // idempotent (skips columns that already exist), and the very next replay_pending
    // cycle then recovers all previously quarantined changes automatically. No separate
    // replay trigger is needed.
    // Both repairs change tables, so no save may run meanwhile.
    let _turn = yapstack_common::write_turnstile::WriteTurnstile::process().acquire();
    if let Err(e) = schema::apply_out_of_band_alters(conn) {
        // Non-fatal: a failure here leaves the pre-existing (quarantining) behaviour
        // rather than aborting the drain. Log loudly so it is not silent.
        tracing::error!("sync drain: out-of-band alter self-heal failed: {e}");
    }
    // Boot-time TRIGGER-ARITY self-heal, immediately after the column self-heal
    // above and for the same reason: a device CRR-prepared by an older build can
    // carry a column that was added by a BARE `ALTER TABLE ... ADD COLUMN` (the
    // frontend did that before the db.ts CRR gate landed) instead of through the
    // crsql alter dance. cr-sqlite accepts the bare ALTER but does not regenerate
    // the AFTER UPDATE trigger, so the trigger keeps passing the OLD column list
    // while `crsql_after_update` expects the NEW one — every direct UPDATE then
    // dies with "expected N values, got M" (the owner's segment edit / soft-delete
    // / hide failure). `apply_out_of_band_alters` cannot fix it: it skips columns
    // that already exist. This pass detects the drift and rebuilds the machinery
    // for the CURRENT shape, with no schema change and no sync-state reset.
    heal_crr_trigger_arity(conn);
    Ok(())
}

/// Build the per-lane current-thread runtime (`drain_once` holds `&Connection` across awaits →
/// `!Send`, so every lane owns one). On failure logs `"{lane}: runtime build failed"` and yields
/// None so the caller returns, leaving the lane thread dead rather than half-started.
///
/// Logging-only: a lane with terminal state to settle first (the audio fetch worker, which must
/// `finish` its registry slot and release its permit) keeps its own failure arm instead.
pub fn current_thread_rt(lane: &str) -> Option<tokio::runtime::Runtime> {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => Some(rt),
        Err(e) => {
            tracing::error!("{lane}: runtime build failed: {e}");
            None
        }
    }
}

/// Spawn the long-lived SSE subscriber lane (deliverable 1). Runs on its own thread + runtime
/// (like the audio uploader), subscribes to `GET /sync/stream` with the DRAIN-PERSISTED bearer
/// (reloaded on every (re)connect — never self-refreshed), and on a wake whose seq is beyond
/// the local pull watermark fires a [`drain_wake`]. The stream ending / erroring triggers an
/// exponential backoff reconnect (cap [`SSE_BACKOFF_MAX`]); the polling interval keeps running
/// underneath the whole time, so SSE only ever ADDS wakes. Never touches DrainHealth: a dead
/// stream with a working poll is not "unreachable".
fn spawn_sse_subscriber(
    store: &'static (impl SessionStore + Sync),
    server_url: String,
    bearer: String,
) -> Result<(Arc<AtomicBool>, std::thread::JoinHandle<()>), String> {
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = shutdown.clone();
    let join = std::thread::Builder::new()
        .name("yapstack-sync-sse".into())
        .spawn(move || {
            let Some(rt) = current_thread_rt("sync sse") else {
                return;
            };
            let mut current_bearer = bearer;
            let mut backoff = SSE_BACKOFF_INITIAL;
            // Log only on transitions so a flapping relay does not spam the log (mirrors the
            // drain-health surface discipline). `connected` tracks the last emitted state.
            let mut connected = false;

            loop {
                rt.block_on(hold_while_removed(&stop));
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                // Reload the freshest persisted bearer before each (re)connect: the drain
                // rotates + persists the access token on refresh, and a long-lived stream
                // established under an old token must reconnect under the new one. Never
                // refresh here — that would race the drain's reuse-detection family rotation.
                if let Ok(Some(s)) = load_session(store) {
                    if s.bearer != current_bearer {
                        current_bearer = s.bearer;
                    }
                }

                // Race the (long-lived) stream against the shutdown flag so teardown is prompt:
                // on stop, the select drops the `stream_wakeups` future, which drops the reqwest
                // stream and closes the connection — otherwise `join()` would block until the
                // relay closed a keep-alive stream (possibly never). `None` = shutdown requested, or
                // this device was removed.
                let result = rt.block_on(async {
                    tokio::select! {
                        r = subscribe_wakeups(&server_url, &current_bearer, on_sse_wake) => Some(r),
                        () = async {
                            while !stop.load(Ordering::SeqCst) && !REMOVED.get() {
                                tokio::time::sleep(Duration::from_millis(250)).await;
                            }
                        } => None,
                    }
                });

                let result = match result {
                    Some(r) => r,
                    None => continue,
                };
                if stop.load(Ordering::SeqCst) {
                    break;
                }

                // Observability (throttled, transition-only — never DrainHealth): did this
                // attempt REACH the relay stream at all? Only a connect/timeout failure
                // (`Network`) means unreachable; a clean close, a 401, or a mid-stream error all
                // reached it. A dead stream here is NOT the drain's "unreachable" state — the
                // poll remains the sole drain-health authority.
                let reached = !matches!(result, Err(yapstack_sync::SyncError::Network(_)));
                if reached != connected {
                    if reached {
                        tracing::info!("sync sse: subscribed to relay wakeup stream");
                    } else {
                        tracing::info!(
                            "sync sse: relay wakeup stream unreachable, retrying (poll continues)"
                        );
                    }
                    connected = reached;
                }

                match &result {
                    // A healthy stream the relay closed — reconnect promptly from the base delay.
                    Ok(()) => backoff = SSE_BACKOFF_INITIAL,
                    // Any error (a 401 with a stale bearer, an unreachable relay, a mid-stream
                    // fault) backs off exponentially so no case can hot-loop. On a 401 the loop
                    // reloads the drain-rotated bearer on the next attempt — it never
                    // self-refreshes (that would race the drain's reuse-detection rotation).
                    Err(_) => backoff = next_sse_backoff(backoff),
                }

                // Interruptible backoff: sleep in short slices so shutdown is prompt.
                let mut waited = Duration::ZERO;
                while waited < backoff && !stop.load(Ordering::SeqCst) {
                    let slice = (backoff - waited).min(Duration::from_millis(250));
                    std::thread::sleep(slice);
                    waited += slice;
                }
            }
            tracing::info!("sync sse subscriber stopped");
        })
        .map_err(|e| e.to_string())?;
    Ok((shutdown, join))
}

/// What the app is told when changes from other devices came in, so that it refreshes what it
/// shows. Counts only: no row content, and not which tables.
#[derive(Clone, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SyncAppliedEvent {
    /// Rows merged from peers this cycle (the trigger; always > 0 when emitted).
    pub applied: usize,
    /// Rows deferred to quarantine this cycle (unknown-column schema gap).
    pub quarantined: usize,
    /// Quarantined rows replayed this cycle once their column existed.
    pub replayed: usize,
}

/// The [`SyncAppliedEvent`] for a drain cycle, or `None` when nothing peer-visible
/// was merged. Extracted from the drain loop so the "emit iff `applied > 0`" decision is
/// unit-testable without a running app (item 2). A purely quarantine/replay cycle
/// changes no currently-visible rows, so it does NOT trigger a refresh.
pub fn applied_event_for(report: &outbox::DrainReport) -> Option<SyncAppliedEvent> {
    (report.applied > 0).then_some(SyncAppliedEvent {
        applied: report.applied,
        quarantined: report.quarantined,
        replayed: report.replayed,
    })
}

/// Minimum wall-clock gap between MID-CYCLE [`SyncAppliedEvent`]s.
const APPLIED_PROGRESS_INTERVAL: Duration = Duration::from_millis(500);

/// Mid-cycle progress reporter for `drain_once_with_progress`. A catch-up merges the WHOLE
/// relay backlog inside one drain cycle, so the end-of-cycle emit below only fires after the
/// entire backlog has landed — minutes during which the UI shows nothing of what already
/// merged. This emits the same event as rows land, throttled to one per
/// [`APPLIED_PROGRESS_INTERVAL`] (the store debounces on top). `quarantined`/`replayed` are 0
/// because neither is known until the cycle ends; the end-of-cycle emit carries the real
/// totals. Runs on the drain thread between merge transactions, so it must stay cheap.
fn applied_progress_emitter(announce: &impl Fn(SyncAppliedEvent)) -> impl FnMut(u64) + '_ {
    let mut last = Instant::now();
    move |applied| {
        if last.elapsed() < APPLIED_PROGRESS_INTERVAL {
            return;
        }
        last = Instant::now();
        announce(SyncAppliedEvent {
            applied: applied as usize,
            quarantined: 0,
            replayed: 0,
        });
    }
}

/// Keep the published progress truthful during a cycle: a push as it goes up, and during a
/// long pull how far behind this device still is, after each page and from the moment a
/// recovery sends it back to pull again. Puts the relay's newest change as of that recovery
/// in `recovery_tip`.
pub fn cycle_progress<'a>(
    conn: &'a Connection,
    published: &'static PubCell<DrainProgress>,
    last_tip: Option<i64>,
    recovery_tip: &'a mut Option<i64>,
    mut on_applied: impl FnMut(u64) + 'a,
) -> impl FnMut(outbox::Progress) + 'a {
    move |progress| match progress {
        outbox::Progress::Applied(rows) => on_applied(rows),
        // A push is going up: show it as syncing while it runs, not only after it lands. The
        // end of the cycle publishes the backlog left behind.
        outbox::Progress::Pushing { entries, bytes } => {
            let prev = published.get();
            published.set(DrainProgress {
                pending_entries: entries,
                pending_bytes: bytes,
                syncing: entries > 0,
                ..prev
            });
        }
        outbox::Progress::Pulling { cursor, tip } => {
            *recovery_tip = tip.or(*recovery_tip);
            let behind = recovery_tip.or(last_tip).map_or(0, |t| (t - cursor).max(0)) as u64;
            // This cycle's push has run, so the backlog from before it no longer holds.
            let prev = published.get();
            let pending = outbox::pending(conn).unwrap_or(outbox::OutboxPending {
                entries: prev.pending_entries,
                bytes: prev.pending_bytes,
            });
            // There is more to pull, so this device is behind even when the tip it knew is
            // stale and the count reads 0.
            published.set(DrainProgress {
                pending_entries: pending.entries,
                pending_bytes: pending.bytes,
                syncing: pending.entries > 0,
                catching_up: pending.entries == 0,
                pull_behind: behind,
                ..prev
            });
        }
    }
}

/// Spawn the drain on its own OS thread with a **current-thread** tokio runtime.
/// The `rusqlite::Connection` (and thus the `!Send` `drain_once` future) lives
/// entirely on this thread — never crossing a thread boundary. After each cycle
/// that applied or replayed changes we run `cascade_gc` + `enforce_uniqueness`
/// (the drain itself only replays quarantine; the merge-time invariants are the
/// desktop's responsibility per the T010 handoff).
// The drain is parameterised by the full session tuple plus what it needs from the app; grouping
// these into a struct would not aid clarity here.
#[allow(clippy::too_many_arguments)]
pub fn spawn_drain(
    app: DrainHost<impl SessionStore + Sync + 'static, impl Fn(&Session, &str) + Sync + 'static>,
    announce: impl Fn(SyncAppliedEvent) + Send + 'static,
    // Starts the app's audio lane. Its two results are the lane's stop flag and its thread.
    spawn_audio_uploader: impl FnOnce()
        -> Result<(Arc<AtomicBool>, std::thread::JoinHandle<()>), String>,
    sync_db: PathBuf,
    server_url: String,
    bearer: String,
    tenant_id: Uuid,
    // This install's persistent §7.1 client_id (from the identity keychain entry, via the
    // session). Passed in — rather than minted per-DB by `state::client_id` — so the device
    // that AUTHORS changesets is the SAME device listed in the signed roster (§7.5).
    client_id: Uuid,
) -> Result<DrainHandle, String> {
    // A fresh drain starts from a clean health slate (clears any lingering auth-expired
    // / failing state from a previously stopped drain, e.g. after a re-login) and a clean
    // progress slate (session ack count resets; no stale backlog shown, T024). The relay
    // levels start from what this workspace persisted (ADR 0006 §5.6).
    reset_published_lane_state(persisted_relay_capability(&sync_db, tenant_id));
    // The key can have changed since the last run.
    KEY_CHECKED.reset();
    // Re-arm the boot-stagger latch BEFORE the audio lane is spawned, so THIS drain's first
    // cycle (not a previous spawn's) is what releases the backfill walk.
    reset_first_drain_cycle();

    // S2: spawn the INDEPENDENT audio-upload lane before the changeset drain consumes the
    // session tuple. It opens its own connection to the same CRR live DB on its own thread
    // (a 599 MB upload must never block the changeset drain), and shares the persisted
    // bearer (reloaded when stale) rather than refreshing itself — two independent refreshers
    // would race the reuse-detection family revocation (T009). Best-effort: an uploader
    // spawn failure is logged and the changeset drain still starts.
    let (audio_shutdown, audio_join) = match spawn_audio_uploader() {
        Ok((sd, jh)) => (sd, Some(jh)),
        Err(e) => {
            tracing::error!("sync: audio uploader spawn failed (upload lane disabled): {e}");
            (Arc::new(AtomicBool::new(true)), None)
        }
    };

    // Deliverable 1: the SSE wakeup subscriber. Best-effort — a spawn failure logs and leaves
    // the interval-only drain running (SSE only ADDS wakes). Uses its own copy of the
    // server_url + bearer (the drain closure below moves the originals).
    let (sse_shutdown, sse_join) =
        match spawn_sse_subscriber(&app.renewal.store, server_url.clone(), bearer.clone()) {
            Ok((sd, jh)) => (Some(sd), Some(jh)),
            Err(e) => {
                tracing::error!("sync: sse subscriber spawn failed (live wakeups disabled): {e}");
                (None, None)
            }
        };
    // Deliverable 2: the local-write kick debouncer.
    let (kick_shutdown, kick_join) = match spawn_write_kick_debouncer() {
        Ok((sd, jh)) => (Some(sd), Some(jh)),
        Err(e) => {
            tracing::error!("sync: write-kick debouncer spawn failed (local kicks disabled): {e}");
            (None, None)
        }
    };

    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = shutdown.clone();

    let join = std::thread::Builder::new()
        .name("yapstack-sync-drain".into())
        .spawn(move || {
            let Some(rt) = current_thread_rt("sync drain") else {
                return;
            };

            // Open the CRR copy on THIS thread; the connection never leaves it.
            let db = match CrsqlDb::open(&sync_db) {
                Ok(db) => db,
                Err(e) => {
                    tracing::error!("sync drain: cannot open CRR db: {e}");
                    return;
                }
            };
            let conn = db.conn();
            if let Err(e) =
                prepare_drain_connection(conn, yapstack_schema::SyncTableSetupFailures::process())
            {
                tracing::error!("sync drain: {e}");
                return;
            }
            let sv = SYNC_SCHEMA_VERSION as i32;
            let ev = CRSQLITE_ENGINE_VERSION as i32;

            // A5: if the persisted access token is already expired/near-expiry, refresh
            // proactively so the first cycle doesn't have to eat a 401 first. Staleness is
            // only a scheduling hint (unverified `exp`).
            let stale = access_token_stale(&bearer, 60);
            let info_url = server_url.clone();
            let transport = HttpTransport::new(server_url, bearer);
            let mut advisory = AdvisoryRefresher::new(transport.http_client(), info_url);
            // ADR 0006 §5: start from what earlier runs persisted for this workspace, so the
            // nudge and the version advisory show even before the relay answers.
            // (`RELAY_CAPABILITY` was seeded from the same row by the spawn's reset.)
            CAPABILITY_NOTICE.set_if_changed(seeded_capability_notice(
                yapstack_sync::state::relay_capability(conn, tenant_id).unwrap_or(None),
                yapstack_sync::SYNC_CAPABILITY_LEVEL,
            ));
            let mut last_min_client_version =
                yapstack_sync::state::relay_min_client_version(conn, tenant_id).unwrap_or(None);
            VERSION_ADVISORY.set_if_changed(advisory_for(
                app.version,
                last_min_client_version.as_deref(),
            ));
            if stale {
                match rt.block_on(token_instead_of(app.renewal, &transport.bearer())) {
                    Ok((new_access, _)) => transport.set_bearer(&new_access),
                    // R3 (HIGH — crash-window lockout): a stale access token we cannot refresh
                    // at BOOT because the relay REJECTED the refresh token is terminal. This is
                    // the exact crash-window case — the persisted refresh token was already
                    // rotated before we could save its replacement, so the relay's reuse
                    // detection revoked the family. Land on the AuthExpired surface and stop;
                    // do NOT enter the loop just to hot-eat 401s against a dead token.
                    Err(RefreshFailure::Rejected(e)) => {
                        if expire_session_terminally(&app.renewal.store) {
                            tracing::warn!(
                                "sync drain: refresh token rejected at start — session expired; sign in again ({e})"
                            );
                        }
                        return;
                    }
                    // Unreachable / transient: the refresh token is still valid, so keep the
                    // (stale) bearer and let the in-loop 401 path retry once connectivity is
                    // back. A momentary outage must never sign the owner out.
                    Err(RefreshFailure::Network(e)) | Err(RefreshFailure::Transient(e)) => {
                        tracing::warn!("sync drain: proactive token refresh deferred (transient): {e}")
                    }
                }
            }

            // R12: seed the last-known relay tip so a device that booted BEHIND on the PULL
            // side shows an honest "catching up" state during the (possibly long) first drain
            // instead of a stale "up to date". ONE cheap `GET /sync/completeness` at spawn;
            // it is refreshed every cycle thereafter from the drain report (push tip /
            // clean-pull watermark), so this is the only added round-trip. A device that has
            // NEVER reached the relay must not read "up to date": a connectivity failure here
            // lands the existing amber `Unreachable` health (which takes precedence over both
            // catching-up and up-to-date), so the pre-first-sync window is honest.
            let mut last_server_max: Option<i64> = match rt.block_on(transport.completeness()) {
                Ok(c) => Some(c.max_changeset_seq),
                Err(e) => {
                    if e.is_network() {
                        DRAIN_HEALTH.set_if_changed(DrainHealth::Unreachable(e.to_string()));
                    }
                    tracing::debug!("sync: initial relay tip unknown (completeness failed): {e}");
                    None
                }
            };
            // Behind = last-known tip − pull watermark, clamped at 0 (0 when caught up or the
            // tip is unknown). This is the PULL backlog the up-to-date gate now honours.
            let behind_now = |server_max: Option<i64>| -> u64 {
                match (server_max, state::pull_watermark(conn)) {
                    (Some(m), Ok(wm)) => (m - wm).max(0) as u64,
                    _ => 0,
                }
            };
            let initial_behind = behind_now(last_server_max);
            // One-shot "catching up" transition log, mirroring `had_backlog` for the push side.
            let mut announced_catch_up = initial_behind > 0;
            if initial_behind > 0 {
                tracing::info!(
                    "sync: catching up — {initial_behind} changeset(s) behind the relay"
                );
            }

            // T024: measure the pre-existing backlog ONCE so a big initial sync announces
            // itself in the log and shows "syncing" in the UI immediately. `had_backlog`
            // gates the one-shot "up to date" transition log; `acked_session` is the
            // cumulative this-session ack count surfaced in the status payload.
            let mut had_backlog = match outbox::pending(conn) {
                Ok(p) => {
                    if p.entries > 0 {
                        tracing::info!(
                            "sync: pushing {} pending {} ({:.1} MiB)",
                            p.entries,
                            if p.entries == 1 { "entry" } else { "entries" },
                            p.bytes as f64 / (1024.0 * 1024.0)
                        );
                    }
                    DRAIN_PROGRESS.set(DrainProgress {
                        pending_entries: p.entries,
                        pending_bytes: p.bytes,
                        acked_this_session: 0,
                        syncing: p.entries > 0,
                        last_success: None,
                        catching_up: p.entries == 0 && initial_behind > 0,
                        pull_behind: initial_behind,
                        crypto_quarantined: outbox::crypto_quarantine_pending(conn).unwrap_or(0),
                        too_big_to_sync: too_big_to_sync(conn),
                    });
                    p.entries > 0
                }
                Err(e) => {
                    tracing::warn!("sync: initial backlog read failed: {e}");
                    false
                }
            };
            let mut acked_session: u64 = 0;
            // F2: consecutive cycles that hit a (non-fatal) transport error in either
            // direction. Flips the panel to a distinct failing state past the threshold; any
            // clean cycle resets it.
            let mut consecutive_errors: u32 = 0;
            let mut ran_out_in_a_row = RanOutInARow::default();

            // Set whenever a cycle merged work; consumed by the next CLEAN (fully-drained) cycle
            // so deterministic maintenance still runs when the merge and the drained-to-tip cycle
            // fall apart (a pull that failed mid-backlog advances the watermark but returns an
            // error). In-memory, so it starts armed: a skip recorded before a restart is lost.
            let mut maintenance = MaintenanceSchedule::at_startup();

            // Seed the SSE lane's watermark gate with our starting local pull position so an
            // early wake for an already-merged seq is skipped (deliverable 1).
            if let Ok(wm) = state::pull_watermark(conn) {
                pull_watermark_pub().store(wm, Ordering::Release);
            }

            let mut tip = TipCheck::default();
            let mut list_watch = ListWatch::new();
            // From the latest check of the key. `None`: it has to be checked first.
            let mut key: Option<KeyInUse> = None;
            // The number of the key that the relay gave, if it named another one right after.
            let mut contradicted: Option<u32> = None;

            while !stop.load(Ordering::SeqCst) {
                if let Err(e) = rt.block_on(hold_drain_or_end_while_removed(app.renewal, app.removed_recheck, &stop)) {
                    tracing::warn!("sync drain: this device was removed; stopping drain ({e})");
                    break;
                }
                if stop.load(Ordering::SeqCst) {
                    break;
                }

                // CRYPTO_SPEC §16.9: nothing is sent, and nothing pulled, before this device's key
                // is known to be the account's, or while sync is stopped for it.
                if !key.as_ref().is_some_and(KeyInUse::still_good) {
                    KEY_CHECKED.reset();
                    key = None;
                }
                // Of a token that was renewed for this cycle.
                let mut lifetime = None;
                let just_checked = key.is_none();
                let cipher = match &mut key {
                    Some(key) => {
                        key.cipher.set_checked_earlier();
                        &key.cipher
                    }
                    None => match rt.block_on(check_key(app.renewal, &transport, &mut ran_out_in_a_row)) {
                        KeyCheck::Ready(checked, renewed) => {
                            lifetime = renewed;
                            KEY_CHECKED.set(true);
                            &key.insert(checked).cipher
                        }
                        KeyCheck::Stopped => {
                            // The relay answered.
                            fail_surface_step(&mut consecutive_errors, false);
                            DRAIN_HEALTH.set_if_changed(DrainHealth::Ok);
                            note_first_drain_cycle_done();
                            rt.block_on(hold_while_stopped(app.removed_recheck, &stop));
                            continue;
                        }
                        KeyCheck::NotYet(health, wait) => {
                            if fail_surface_step(&mut consecutive_errors, !REMOVED.get())
                                == FailSurface::Surface
                                && DRAIN_HEALTH.set_if_changed(health.clone())
                            {
                                tracing::warn!("sync drain: the account's key isn't known: {health:?}");
                            }
                            note_first_drain_cycle_done();
                            rt.block_on(wait_to_ask(wait, &stop));
                            continue;
                        }
                        KeyCheck::SignInEnded(e) => {
                            if expire_session_terminally(&app.renewal.store) {
                                tracing::warn!(
                                    "sync drain: session expired; stopping drain (sign in again) ({e})"
                                );
                            }
                            break;
                        }
                    },
                };

                // After a wake or reconnect, say so before the first page lands. A failed
                // ask leaves the count unknown; this cycle's pull surfaces the failure.
                if tip.start_cycle(&DRAIN_PROGRESS) {
                    match rt.block_on(transport.completeness()) {
                        Ok(c) => last_server_max = Some(c.max_changeset_seq),
                        Err(e) => tracing::debug!("sync: relay tip unknown after resume: {e}"),
                    }
                }

                // R12: BEFORE the (possibly long, multi-page) drain, publish the catching-up
                // state if the last-known tip already says we are behind on the PULL. Without
                // this, a big catch-up pull would leave the UI on the PRIOR state (e.g. a stale
                // "up to date") for its whole grind — the exact display-honesty bug. Only
                // touches progress when actually behind, so a caught-up device never strobes.
                let start_behind = behind_now(last_server_max);
                if start_behind > 0 {
                    if !announced_catch_up {
                        tracing::info!(
                            "sync: catching up — {start_behind} changeset(s) behind the relay"
                        );
                        announced_catch_up = true;
                    }
                    let prev = DRAIN_PROGRESS.get();
                    DRAIN_PROGRESS.set(DrainProgress {
                        catching_up: prev.pending_entries == 0,
                        pull_behind: start_behind,
                        ..prev
                    });
                }

                CAPABILITY_RESETS.apply(conn);

                // A cycle now ALWAYS attempts BOTH push and pull (F1); a per-direction
                // transport error rides on the report rather than aborting the cycle. Only a
                // cycle-fatal LOCAL (sqlite/replay) fault returns `Err` — never crash the
                // thread on it; count it toward the failing threshold and retry next cycle.
                let mut recovery_tip = None;
                let mut on_progress = cycle_progress(
                    conn,
                    &DRAIN_PROGRESS,
                    last_server_max,
                    &mut recovery_tip,
                    applied_progress_emitter(&announce),
                );
                let mut report =
                    match rt.block_on(outbox::drain_once_with_progress(
                        conn, cipher, &transport, client_id, sv, ev, &mut on_progress,
                    )) {
                        Ok(r) => r,
                        Err(e) => {
                            let msg = e.to_string();
                            if fail_surface_step(&mut consecutive_errors, true) == FailSurface::Surface
                                && DRAIN_HEALTH.set_if_changed(DrainHealth::Failing(msg.clone()))
                            {
                                tracing::warn!("sync drain cycle failed: {msg}");
                            }
                            std::thread::sleep(DRAIN_INTERVAL);
                            continue;
                        }
                    };

                // Bug A (T023), now covering BOTH directions (F1): a 401 in push OR pull →
                // refresh the access token once and retry the whole cycle.
                let watermark_before = state::pull_watermark(conn).unwrap_or(i64::MAX);
                if report.has_unauthorized() && lifetime.is_none() {
                    let retried = rt.block_on(async {
                        loop {
                            let token;
                            (token, lifetime) = token_instead_of(app.renewal, &transport.bearer()).await?;
                            transport.set_bearer(&token);
                            let again = outbox::drain_once_with_progress(
                                conn,
                                cipher,
                                &transport,
                                client_id,
                                sv,
                                ev,
                                &mut on_progress,
                            )
                            .await;
                            let refused = again.as_ref().is_ok_and(|r| r.has_unauthorized());
                            if lifetime.is_some() || !refused {
                                return Ok(again);
                            }
                        }
                    });
                    match retried {
                        Ok(again) => {
                            report = match again {
                                Ok(r) => r,
                                Err(e) => {
                                    tracing::warn!("sync drain cycle failed after refresh: {e}");
                                    std::thread::sleep(DRAIN_INTERVAL);
                                    continue;
                                }
                            };
                        }
                        // R3 (HIGH): the relay REJECTED the refresh token (401 — reuse
                        // detection revoked the family after the crash-rotation window), or
                        // there is none. Terminal: strip the spent credentials + raise
                        // AuthExpired ("sign in again"), then stop. NEVER hot-loop a dead token,
                        // and never re-present the spent token on the next boot.
                        Err(RefreshFailure::Rejected(e)) => {
                            if expire_session_terminally(&app.renewal.store) {
                                tracing::warn!(
                                    "sync drain: refresh token rejected — session expired; stopping drain (sign in again) ({e})"
                                );
                            }
                            break;
                        }
                        // R3: couldn't refresh RIGHT NOW (relay unreachable / 5xx), but the
                        // refresh token is still valid — a connectivity blip, not auth expiry.
                        // Surface it (unreachable vs failing) and retry next cycle; do NOT sign
                        // out. `retryable_refresh_health` never returns None here (Rejected is
                        // handled above).
                        Err(fail) => {
                            if let Some(health) = retryable_refresh_health(&fail) {
                                if fail_surface_step(&mut consecutive_errors, true)
                                    == FailSurface::Surface
                                    && DRAIN_HEALTH.set_if_changed(health)
                                {
                                    tracing::warn!(
                                        "sync drain: token refresh deferred — {fail:?}"
                                    );
                                }
                            }
                            std::thread::sleep(DRAIN_INTERVAL);
                            continue;
                        }
                    }
                }
                // Refresh succeeded but a direction STILL 401'd. If the new token ran out during
                // a long cycle or a sleep, the next cycle renews again. Refused while in date,
                // the token is truly dead. Terminal, same treatment as a rejected refresh.
                let refused = report.has_unauthorized();
                let ran_out = refused && lifetime.is_some_and(Lifetime::ran_out);
                if !refused {
                    ran_out_in_a_row = RanOutInARow::default();
                }
                let worked = report.pushed > 0 || report.pull_watermark > watermark_before;
                if refused && !(ran_out && ran_out_in_a_row.renew_again(worked)) {
                    if expire_session_terminally(&app.renewal.store) {
                        tracing::warn!(
                            "sync drain: refreshed token still rejected — session expired; stopping drain"
                        );
                    }
                    break;
                }

                // CRYPTO_SPEC §16.9: the key was changed meanwhile, so this cycle ended early. Take
                // the new one before the next cycle. Even right after a check that is no failure,
                // because the key can change in between. But a relay that gives the same key again
                // and names another number again contradicts itself. Nor is it a failure if the relay
                // lost changes, and the key has to be compared before they are sent back.
                let other_key = report.met_another_key();
                let recovery_waits = report.recovery_waits_for_key();
                if other_key.is_some() || recovery_waits {
                    check_key_again();
                }
                let key_changed = recovery_waits || other_key.is_some() && !just_checked;
                let contradicts_itself = other_key.is_some()
                    && just_checked
                    && contradicted.replace(cipher.epoch()) == Some(cipher.epoch());

                // Reinstate the stripped FK cascade + UNIQUE invariants deterministically after a
                // merge (R4/R5). The proven-guards make maintenance safe against SYNTHETIC-DEFAULT
                // partial rows (cascade only touches PROVEN-DELETED parents; dedup only rows whose
                // relevant columns are PROVEN-MERGED). But `proven ⇏ fresh`: a proven-but-STALE
                // editable LWW winner (notes.updated_at, tags.name) read on a PARTIAL pull can pick
                // the wrong winner and permanently tombstone a genuine row. So only run on a CLEAN,
                // fully-drained pull (`pull_error.is_none()` — the same drained-to-tip signal
                // `drain_once` uses), where every column's latest edit up to the tip is present.
                // FP1: also held while stashed rows fail to replay (a later value may be
                // stuck behind an earlier one), and rerun once a table it skipped appears.
                if maintenance.due(&report, || schema::crr_sync_tables(conn).ok()) {
                    let mut skipped = 0usize;
                    match cascade::cascade_gc(conn) {
                        Ok(s) => skipped += s.skipped,
                        Err(e) => tracing::warn!("sync drain: cascade_gc: {e}"),
                    }
                    match uniqueness::enforce_uniqueness(conn) {
                        Ok(s) => skipped += s.skipped,
                        Err(e) => tracing::warn!("sync drain: enforce_uniqueness: {e}"),
                    }
                    maintenance.ran(skipped, schema::crr_sync_tables(conn).ok());
                }

                // Item 3 (R6): pull-side observability. The push transitions log above; before
                // this the PULL/apply half was a black box (Round-5 Windows logs had ZERO pull
                // lines across hours of syncing). Log per cycle ONLY when a merge actually landed
                // — never per idle cycle, counts only, no row content or secrets.
                if report.applied > 0 || report.quarantined > 0 || report.replayed > 0 {
                    tracing::info!(
                        "sync: pulled and applied {} change(s) ({} quarantined, {} replayed; \
                         {} waiting for an app update, {} failed to apply)",
                        report.applied,
                        report.quarantined,
                        report.replayed,
                        report.replay_waiting,
                        report.replay_failed
                    );
                }

                // Item 2 (R6): tell the frontend a merge landed so it can refresh the affected
                // views WITHOUT an app restart. Only when peer rows were actually applied
                // (`applied > 0`); a purely-quarantine/replay cycle changes no visible rows.
                // Best-effort emit — a missing webview (not yet mounted) must never wedge the
                // drain, exactly like `device_broker`'s `devices-changed`.
                if let Some(ev) = applied_event_for(&report) {
                    announce(ev);
                }

                // ADR 0006 §5: the capability notice for lane status (update required, held
                // push with its blockers, or the "another device needs you to update" nudge),
                // and the levels persisted per workspace for UX (never for authorization).
                CAPABILITY_NOTICE.set_if_changed(capability_notice(
                    &report,
                    CAPABILITY_NOTICE.get(),
                    yapstack_sync::SYNC_CAPABILITY_LEVEL,
                ));
                publish_relay_capability(
                    &RELAY_CAPABILITY,
                    conn,
                    tenant_id,
                    report.relay_capability,
                );
                // ADR 0006 §5.9: refresh the version advisory on the first cycle, on a
                // reachability flip, and otherwise every 15 min, without ever waiting on it;
                // keep the last-seen minimum while the relay is unreachable.
                let reachable = !report
                    .first_transport_error()
                    .is_some_and(yapstack_sync::SyncError::is_network);
                if let Some(fetched) = advisory.tick(&rt, Instant::now(), reachable) {
                    apply_min_client_version(
                        conn,
                        tenant_id,
                        &mut last_min_client_version,
                        fetched,
                    );
                }
                VERSION_ADVISORY.set_if_changed(advisory_for(
                    app.version,
                    last_min_client_version.as_deref(),
                ));
                // CRYPTO_SPEC §15.9: a device added elsewhere is noticed within 15 minutes.
                if reachable {
                    list_watch.tick(&rt, &app.renewal.store, app.after_list_read, pairing::now());
                }

                // A refusal can mean this device was removed. Only the device list can tell.
                let removed = report.is_forbidden()
                    && rt.block_on(check_if_removed(app.renewal)).unwrap_or_else(|e| {
                        tracing::debug!("sync drain: device list: {e}");
                        false
                    });

                // F2: surface the tolerated push/pull transport errors via the existing
                // DrainHealth channel — before this the owner had ZERO feedback while a push or
                // pull silently failed every cycle.
                match reportable_error(&report) {
                    _ if recovery_waits || other_key.is_some() => {}
                    _ if removed || ran_out => consecutive_errors = 0,
                    // A transient relay error (push OR pull): count it, and after a
                    // short run flip the panel to a distinct state carrying the VERBATIM error.
                    // R3: a transport-layer CONNECTIVITY failure (typed
                    // `SyncError::Network`, classified in the transport — never by string
                    // match) becomes the amber "unreachable" state; every other relay error
                    // stays the destructive "failing" state.
                    Some(e) => {
                        let msg = e.to_string();
                        let health = if e.is_network() {
                            DrainHealth::Unreachable(msg.clone())
                        } else {
                            DrainHealth::Failing(msg.clone())
                        };
                        if fail_surface_step(&mut consecutive_errors, true) == FailSurface::Surface
                            && DRAIN_HEALTH.set_if_changed(health)
                        {
                            tracing::warn!(
                                "sync drain: relay error on {consecutive_errors} consecutive cycles: {msg}"
                            );
                        }
                    }
                    // A fully clean cycle — clear the run and any prior failing state.
                    // A clean relay cycle still isn't healthy while stashed peer changes keep
                    // failing to apply (FP1): that is a possible corruption signal, distinct from
                    // rows merely waiting for an app update, which stay Ok.
                    None => {
                        contradicted = None;
                        UPLOAD_WAKES.clean_cycle(consecutive_errors);
                        fail_surface_step(&mut consecutive_errors, false);
                        let health = replay_health(report.replay_failed);
                        if DRAIN_HEALTH.set_if_changed(health.clone()) {
                            if let DrainHealth::Failing(msg) = &health {
                                tracing::warn!("sync drain: {msg}");
                            }
                        }
                    }
                }

                drop(on_progress);
                last_server_max = relay_tip_after(recovery_tip.or(last_server_max), &report);
                tip.after_cycle(report.pull_error.as_ref());
                // Behind after this cycle: the last-known tip minus the watermark we reached.
                // A CLEAN full pull drives this to 0; a failed/partial pull leaves the honest
                // shortfall so we never claim "up to date" over an un-merged peer backlog.
                let pull_behind = last_server_max
                    .map_or(0i64, |m| (m - report.pull_watermark).max(0)) as u64;
                // Publish the LOCAL pull watermark for the SSE lane's wake gate (deliverable 1):
                // a subsequent wake at or below this seq is already merged and skipped.
                pull_watermark_pub().store(report.pull_watermark, Ordering::Release);

                // T024 progress: recompute the backlog from the outbox after this cycle's
                // push, accumulate the session ack count, and log ONLY on real progress /
                // transitions — never every idle 5s cycle.
                acked_session += report.pushed as u64;
                match outbox::pending(conn) {
                    Ok(p) => {
                        if report.pushed > 0 {
                            tracing::info!(
                                "sync: pushed {} {}, {} remaining",
                                report.pushed,
                                if report.pushed == 1 { "entry" } else { "entries" },
                                p.entries
                            );
                            had_backlog = true;
                        } else if !had_backlog && p.entries > 0 {
                            // Fresh local writes appeared this cycle but could not be pushed
                            // yet — announce the new backlog once.
                            tracing::info!(
                                "sync: pushing {} pending {} ({:.1} MiB)",
                                p.entries,
                                if p.entries == 1 { "entry" } else { "entries" },
                                p.bytes as f64 / (1024.0 * 1024.0)
                            );
                            had_backlog = true;
                        }
                        // "Up to date" (R12) counts ONLY when ALL hold:
                        //   1. the outbox is empty (`p.entries == 0`) — push fully acked;
                        //   2. the PULL watermark has reached the last-known relay tip
                        //      (`pull_behind == 0`) — the fix: an empty outbox is NOT up to
                        //      date while a peer's changesets remain un-merged;
                        //   3. no transport error this cycle (`clean`) — else we'd claim success
                        //      mid-failure.
                        // Item 1: a crypto-quarantined changeset does NOT block "up to date". The
                        // pull ADVANCED past it (watermark at the tip), so the device IS caught up
                        // — honestly, WITH a standing "N unreadable" warning surfaced separately
                        // via `crypto_quarantined`. This is the deliberate change from the old R5
                        // halt (which kept the device perpetually "catching up"): caught-up and
                        // a durable warning now coexist.
                        // While (2) fails we publish a DISTINCT `catching_up` state carrying the
                        // honest `pull_behind` count; connectivity/auth health (Unreachable /
                        // Failing / AuthExpired) already takes precedence over both in
                        // `build_status_dto` (unreachable/failing > catching-up > up-to-date).
                        let clean = report.first_transport_error().is_none();
                        let caught_up = p.entries == 0 && pull_behind == 0 && clean;
                        let last_success = if caught_up {
                            if had_backlog || announced_catch_up {
                                tracing::info!("sync: up to date");
                                had_backlog = false;
                                announced_catch_up = false;
                            }
                            Some(chrono::Utc::now().to_rfc3339())
                        } else {
                            DRAIN_PROGRESS.get().last_success
                        };
                        DRAIN_PROGRESS.set(DrainProgress {
                            pending_entries: p.entries,
                            pending_bytes: p.bytes,
                            acked_this_session: acked_session,
                            syncing: p.entries > 0,
                            last_success,
                            // Catching-up is a PULL-side state; a pending PUSH backlog
                            // (`syncing`) takes visual precedence, so only flag it when the
                            // outbox is empty but the pull is still behind (or, after a wake
                            // or reconnect, hasn't yet reached the tip).
                            catching_up: tip.catching_up(p.entries, pull_behind),
                            pull_behind,
                            // Item 1: the durable crypto-quarantine total drives the persistent
                            // "N unreadable" warning, refreshed every cycle from the table.
                            crypto_quarantined: outbox::crypto_quarantine_pending(conn)
                                .unwrap_or(0),
                            too_big_to_sync: too_big_to_sync(conn),
                        });
                    }
                    Err(e) => tracing::warn!("sync: backlog read failed: {e}"),
                }

                // Boot stagger: one full cycle is done, so the boot burst (catch-up merge +
                // capture + self-heal) has had the write lock to itself. Releases the audio
                // lane's backfill walk. Idempotent — only the first call latches.
                note_first_drain_cycle_done();

                if key_changed {
                    continue;
                }
                if let (Some(relay), true) = (other_key, contradicts_itself) {
                    fail_surface_step(&mut consecutive_errors, false);
                    DRAIN_HEALTH.set_if_changed(DrainHealth::Ok);
                    note_contradiction(relay, cipher.epoch());
                    rt.block_on(hold_while_stopped(app.removed_recheck, &stop));
                    continue;
                }

                // Idle wait: wake EARLY on an SSE wakeup or a debounced local-write kick, else
                // fall through after DRAIN_INTERVAL (the fallback floor — the poll never stops).
                // A wake stored during the cycle above returns this immediately (coalesced to
                // one follow-up). `stop` is re-checked at the loop head; `DrainHandle::stop`
                // also notifies to break this wait promptly.
                DRAIN_IDLE_SINCE_MS.store(wall_ms(), Ordering::Release);
                rt.block_on(async {
                    tokio::select! {
                        () = drain_wake().notified() => {}
                        () = tokio::time::sleep(DRAIN_INTERVAL) => {}
                    }
                });
                tip.after_wait(DRAIN_IDLE_SINCE_MS.swap(0, Ordering::AcqRel), wall_ms());
            }
            DRAIN_IDLE_SINCE_MS.store(0, Ordering::Release);
            // The drain is gone (stopped, or terminal auth expiry). Release the boot-stagger
            // latch so the audio lane never waits out its budget for a cycle that will never
            // come.
            note_first_drain_cycle_done();
            tracing::info!("sync drain stopped");
        })
        .map_err(|e| e.to_string())?;

    Ok(DrainHandle {
        shutdown,
        join: Some(join),
        audio_shutdown,
        audio_join,
        sse_shutdown,
        sse_join,
        kick_shutdown,
        kick_join,
    })
}

/// The relay tip to measure "behind" against after a cycle (R12). A clean pull drained to the
/// tip, so it is exact, and lower than before when the relay was restored from a backup. Any
/// other cycle can only raise it: one that learned nothing keeps the previous tip.
fn relay_tip_after(previous: Option<i64>, report: &outbox::DrainReport) -> Option<i64> {
    if report.pull_error.is_none() {
        return report.server_max;
    }
    previous.max(report.server_max)
}

/// Drain health for a cycle with no relay error, given the stashed rows that failed to apply
/// (or are held behind one) in this cycle's replay.
fn replay_health(replay_failed: usize) -> DrainHealth {
    if replay_failed == 0 {
        return DrainHealth::Ok;
    }
    DrainHealth::Failing(format!(
        "{replay_failed} change(s) from another device couldn't be applied and are held on this \
         device. Other changes keep syncing. This can mean the data is damaged."
    ))
}

/// When deterministic maintenance runs, across drain cycles.
#[derive(Debug, Default)]
struct MaintenanceSchedule {
    /// A merge or replay happened that a clean cycle hasn't maintained yet.
    pending: bool,
    /// Set when the last run skipped passes for tables that weren't CRRs: the CRR'd sync
    /// tables it saw. A change to that set reruns maintenance even on an idle cycle.
    skipped_at: Option<Vec<&'static str>>,
}

impl MaintenanceSchedule {
    /// The schedule a drain starts with: one pass armed. The schedule is in memory, so a skip
    /// recorded before a restart is gone; arming once covers a table that appeared meanwhile.
    /// It still waits for a clean cycle with no failing replay rows, like any other pass.
    fn at_startup() -> Self {
        Self {
            pending: true,
            skipped_at: None,
        }
    }

    /// Whether maintenance runs after this cycle. Held while the pull failed or stashed rows
    /// failed to replay: a column's newer value may be stuck behind an older one that already
    /// landed, and a dedup on the stale value could tombstone the real winner. `crr_now` is
    /// called only when the last run skipped something.
    fn due(
        &mut self,
        report: &outbox::DrainReport,
        crr_now: impl FnOnce() -> Option<Vec<&'static str>>,
    ) -> bool {
        let readiness_changed = self
            .skipped_at
            .as_ref()
            .is_some_and(|prev| crr_now().is_some_and(|now| &now != prev));
        maintenance_ready(
            report.applied + report.replayed > 0 || readiness_changed,
            report.pull_error.is_none() && report.replay_failed == 0,
            &mut self.pending,
        )
    }

    /// Record a run: `skipped` passes were skipped for tables that weren't CRRs, against the
    /// CRR set `crr_now`.
    fn ran(&mut self, skipped: usize, crr_now: Option<Vec<&'static str>>) {
        self.skipped_at = if skipped > 0 { crr_now } else { None };
    }
}

/// Whether deterministic maintenance (`cascade_gc` / `enforce_uniqueness`) may run this drain
/// cycle. It runs ONLY on a clean, fully-drained pull (`pull_error_none`): the proven-guards make
/// it safe against synthetic-default partial rows, but a proven-but-STALE editable LWW winner read
/// on a partial (mid-backlog-failed) pull could pick the wrong winner and permanently tombstone a
/// genuine row. `pending` carries a merge that happened on a non-clean cycle forward, so the next
/// clean cycle still maintains even if it merged nothing itself.
fn maintenance_ready(merged: bool, pull_error_none: bool, pending: &mut bool) -> bool {
    if merged {
        *pending = true;
    }
    if pull_error_none && *pending {
        *pending = false;
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_known_relay_tip_drops_only_after_a_clean_pull() {
        let report = |server_max, pull_failed: bool| outbox::DrainReport {
            server_max,
            pull_error: pull_failed.then(|| yapstack_sync::SyncError::Transport("test".into())),
            ..Default::default()
        };
        // A relay restored from a backup has a lower tip; keeping the old one would show
        // "catching up" for good.
        assert_eq!(
            relay_tip_after(Some(100), &report(Some(83), false)),
            Some(83)
        );
        assert_eq!(
            relay_tip_after(Some(100), &report(Some(83), true)),
            Some(100)
        );
        assert_eq!(relay_tip_after(Some(100), &report(None, true)), Some(100));
        assert_eq!(
            relay_tip_after(Some(100), &report(Some(101), true)),
            Some(101)
        );
    }

    #[test]
    fn maintenance_only_runs_on_a_clean_drained_pull() {
        // A partial pull (mid-backlog transport failure) merged some rows but did NOT reach tip.
        // Maintenance must NOT run then — a proven-but-stale LWW winner could tombstone a genuine
        // row — but the merge must be remembered and maintained on the next CLEAN cycle.
        let mut pending = false;
        // Clean cycle with a merge → runs immediately.
        assert!(maintenance_ready(true, true, &mut pending));
        assert!(!pending);
        // Partial cycle (pull errored) that merged work → deferred, remembered.
        assert!(!maintenance_ready(true, false, &mut pending));
        assert!(pending);
        // A later clean cycle that merged NOTHING itself still maintains the deferred work.
        assert!(maintenance_ready(false, true, &mut pending));
        assert!(!pending);
        // Idle clean cycle with nothing pending → no-op.
        assert!(!maintenance_ready(false, true, &mut pending));
    }

    /// FP1 P1b: a note's newer `updated_at` is stuck in the stash (its replay fails) while its
    /// older one already landed. Dedup on that stale value would keep the wrong note and
    /// tombstone the real winner, so maintenance waits until the replay recovers.
    #[test]
    fn maintenance_holds_while_stashed_rows_fail_and_runs_after_recovery() {
        use yapstack_sync::change::read_local_changes_since;
        use yapstack_sync::quarantine::{merge_changeset, replay_pending};
        use yapstack_sync::CrsqlDb;
        const NOTES: &str = "CREATE TABLE notes(id TEXT NOT NULL PRIMARY KEY, \
            session_id TEXT NOT NULL DEFAULT '', content TEXT NOT NULL DEFAULT '', \
            updated_at TEXT NOT NULL DEFAULT '');";
        let crr = |db: &CrsqlDb| {
            db.conn().execute_batch(NOTES).unwrap();
            db.conn()
                .query_row("SELECT crsql_as_crr('notes')", [], |_| Ok(()))
                .unwrap();
        };
        let a = CrsqlDb::open_in_memory().unwrap();
        crr(&a);
        a.conn()
            .execute_batch(
                "INSERT INTO notes VALUES('na','s1','a','2026-01-02'); \
                 INSERT INTO notes VALUES('nb','s1','b','2026-01-01');",
            )
            .unwrap();
        let first = read_local_changes_since(a.conn(), 0).unwrap();
        let v: i64 = a
            .conn()
            .query_row("SELECT crsql_db_version()", [], |r| r.get(0))
            .unwrap();
        a.conn()
            .execute("UPDATE notes SET updated_at='2026-01-03' WHERE id='nb'", [])
            .unwrap();
        let newer = read_local_changes_since(a.conn(), v).unwrap();

        // Both arrive while B lacks `notes`, so both wait; then B gains the table, and a
        // trigger stands in for whatever makes the newer value fail to apply.
        let b = CrsqlDb::open_in_memory().unwrap();
        merge_changeset(b.conn(), &first).unwrap();
        merge_changeset(b.conn(), &newer).unwrap();
        crr(&b);
        b.conn()
            .execute_batch(
                "CREATE TRIGGER fail_newer BEFORE UPDATE ON notes \
                 WHEN NEW.updated_at = '2026-01-03' BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            )
            .unwrap();
        let cycle = |b: &CrsqlDb| {
            let r = replay_pending(b.conn()).unwrap();
            outbox::DrainReport {
                replayed: r.replayed,
                replay_failed: r.failed + r.blocked,
                ..Default::default()
            }
        };
        let mut schedule = MaintenanceSchedule::default();
        let report = cycle(&b);
        assert!(report.replayed > 0 && report.replay_failed > 0);
        assert!(
            !schedule.due(&report, || None),
            "held while a replay row fails"
        );
        assert!(
            !schedule.due(&cycle(&b), || None),
            "still held on the next idle cycle"
        );

        b.conn().execute_batch("DROP TRIGGER fail_newer;").unwrap();
        let report = cycle(&b);
        assert_eq!(report.replay_failed, 0);
        assert!(
            schedule.due(&report, || None),
            "runs once the replay recovers"
        );
        let stats = yapstack_sync::uniqueness::enforce_uniqueness(b.conn()).unwrap();
        assert_eq!(stats.notes_removed, 1);
        let kept: String = b
            .conn()
            .query_row("SELECT id FROM notes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, "nb", "the note with the newest updated_at wins");
    }

    /// FP1 P2a: maintenance that skipped passes for a missing table reruns when that table
    /// becomes a CRR, even on an idle cycle; it doesn't rerun while nothing changed.
    #[test]
    fn maintenance_reruns_when_a_skipped_table_appears_on_an_idle_cycle() {
        let idle = outbox::DrainReport::default();
        let merged = outbox::DrainReport {
            applied: 1,
            ..Default::default()
        };
        let mut schedule = MaintenanceSchedule::default();
        assert!(schedule.due(&merged, || panic!("not consulted before a skipping run")));
        schedule.ran(2, Some(vec!["sessions", "tags"]));
        assert!(!schedule.due(&idle, || Some(vec!["sessions", "tags"])));
        assert!(schedule.due(&idle, || Some(vec!["sessions", "tags", "session_tags"])));
        schedule.ran(0, Some(vec!["sessions", "tags", "session_tags"]));
        assert!(!schedule.due(&idle, || panic!("nothing skipped, nothing to watch")));
    }

    /// FP1 P2a: a skip recorded before a restart is lost with the in-memory schedule, so the
    /// drain arms one pass at startup. Skip, restart, an idle first cycle runs it (recording
    /// the skip again), then the table appearing on a later idle cycle reruns it.
    #[test]
    fn maintenance_runs_after_restart_then_again_when_the_table_appears() {
        let idle = outbox::DrainReport::default();
        let before = vec!["sessions", "tags"];
        let after = vec!["sessions", "tags", "session_tags"];
        let mut old = MaintenanceSchedule::at_startup();
        assert!(old.due(&idle, || None));
        old.ran(1, Some(before.clone()));
        drop(old); // restart

        let mut schedule = MaintenanceSchedule::at_startup();
        assert!(
            schedule.due(&idle, || Some(before.clone())),
            "armed at startup"
        );
        schedule.ran(1, Some(before.clone()));
        assert!(!schedule.due(&idle, || Some(before.clone())));
        assert!(
            schedule.due(&idle, || Some(after.clone())),
            "table appeared while idle"
        );

        let failing = outbox::DrainReport {
            replay_failed: 1,
            ..Default::default()
        };
        let mut held = MaintenanceSchedule::at_startup();
        assert!(
            !held.due(&failing, || None),
            "the startup pass still waits on failing rows"
        );
    }

    /// FP1 P2b: stashed rows that keep failing make the drain unhealthy on every clean cycle,
    /// with zero merges, while rows merely waiting for an app update don't.
    #[test]
    fn replay_failures_keep_health_failing_with_no_merges() {
        assert_eq!(replay_health(0), DrainHealth::Ok);
        for _ in 0..3 {
            let idle_failing = outbox::DrainReport {
                replay_failed: 2,
                replay_waiting: 5,
                ..Default::default()
            };
            assert!(idle_failing.first_transport_error().is_none());
            match replay_health(idle_failing.replay_failed) {
                DrainHealth::Failing(msg) => assert!(msg.starts_with("2 change(s)"), "{msg}"),
                other => panic!("expected Failing, got {other:?}"),
            }
        }
        let waiting_only = outbox::DrainReport {
            replay_waiting: 5,
            ..Default::default()
        };
        assert_eq!(replay_health(waiting_only.replay_failed), DrainHealth::Ok);
    }

    /// A drain whose only lane runs until it is told to stop, then sets `ended`.
    fn fake_drain(ended: &Arc<AtomicBool>) -> DrainHandle {
        let shutdown = Arc::new(AtomicBool::new(false));
        let (stop, ended) = (shutdown.clone(), ended.clone());
        DrainHandle {
            shutdown,
            join: Some(std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                ended.store(true, Ordering::SeqCst);
            })),
            audio_shutdown: Arc::default(),
            audio_join: None,
            sse_shutdown: None,
            sse_join: None,
            kick_shutdown: None,
            kick_join: None,
        }
    }

    #[test]
    fn stopping_sync_while_it_is_being_turned_on_wins() {
        let runtime = SyncRuntimeState::default();
        let stops_seen = runtime.lock().unwrap().stops;
        stop_sync(&runtime, || Ok(())).unwrap();
        let told =
            start_unless_stopped::<()>(&runtime, stops_seen, || panic!("sync must not start"))
                .unwrap_err();
        assert_eq!(told, STOPPED_MEANWHILE);
        assert!(runtime.lock().unwrap().drain.is_none());

        // Turning it on afterwards works.
        let ended = Arc::default();
        let stops_seen = runtime.lock().unwrap().stops;
        start_unless_stopped(&runtime, stops_seen, || Ok((fake_drain(&ended), ()))).unwrap();
        stop_sync(&runtime, || Ok(())).unwrap();
        assert!(ended.load(Ordering::SeqCst));
    }

    #[test]
    fn stopping_sync_as_it_starts_waits_then_stops_it_before_recording() {
        let runtime = SyncRuntimeState::default();
        let ended = Arc::<AtomicBool>::default();
        let (starting, started) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|s| {
            let (runtime, ended) = (&runtime, &ended);
            s.spawn(move || {
                start_unless_stopped(runtime, 0, || {
                    starting.send(()).unwrap();
                    wait.recv().unwrap();
                    Ok((fake_drain(ended), ()))
                })
                .unwrap();
            });
            started.recv().unwrap();
            let stopping = s.spawn(|| stop_sync(runtime, || Ok(ended.load(Ordering::SeqCst))));
            go.send(()).unwrap();
            assert!(
                stopping.join().unwrap().unwrap(),
                "the session is written once nothing can write it again"
            );
        });
        assert!(runtime.lock().unwrap().drain.is_none());
    }

    #[test]
    fn turning_sync_on_again_ends_the_old_drain_first() {
        let runtime = SyncRuntimeState::default();
        let ended = Arc::<AtomicBool>::default();
        start_unless_stopped(&runtime, 0, || Ok((fake_drain(&ended), ()))).unwrap();
        let second = Arc::default();
        start_unless_stopped(&runtime, 0, || {
            assert!(ended.load(Ordering::SeqCst));
            Ok((fake_drain(&second), ()))
        })
        .unwrap();
        stop_sync(&runtime, || Ok(())).unwrap();
    }
}
