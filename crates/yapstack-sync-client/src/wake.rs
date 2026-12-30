// SPDX-License-Identifier: AGPL-3.0-only
//! What wakes the drain before its next turn, and what it knows of the relay after a sleep.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::status::*;

/// How often the drain cycles when idle. This is the FALLBACK floor: it always runs
/// (SSE wakeups + local-write kicks only ADD earlier cycles, never replace it), so a
/// dead SSE stream or a missed kick degrades to at-worst this latency — never to no sync.
pub const DRAIN_INTERVAL: Duration = Duration::from_secs(5);

/// How long the drain's idle wait (at most [`DRAIN_INTERVAL`]) has to last by the wall clock
/// before we take it that the computer slept through it. Measured by the wall clock because
/// the monotonic clock stops during sleep on macOS but not on Windows; a sleeping computer
/// moves the wall clock on both.
pub const RESUME_GAP: Duration = Duration::from_secs(30);

/// Trailing debounce for the local-write kick (deliverable 2). On each committed local
/// write (`db_service::db_execute`) the kick deadline is pushed to `now + KICK_DEBOUNCE`;
/// the debouncer fires ONE drain wake only once writes stay quiet for this long. Chosen at
/// 400 ms: long enough to batch a multi-statement UI save (a note + its rows committed in
/// quick succession) into a single push-capturing cycle, short enough that a deliberate
/// one-off edit syncs sub-second.
///
/// RECORDING-WORKLOAD REASONING (why this needs no explicit "is recording" gate): a live
/// recording streams segment writes CONTINUOUSLY, faster than 400 ms apart, so the trailing
/// deadline is perpetually pushed forward and the kick NEVER settles — the session rides the
/// existing `DRAIN_INTERVAL` instead of spawning a cycle per segment. That is exactly the
/// "suppress kicks while a live recording is active in favour of the interval" behaviour,
/// achieved structurally (continuous writes = no settle) rather than by reaching into the
/// async recording state from this sync writer. When writes finally quiesce (recording
/// stops / editing pauses) the kick fires once for a prompt final sync. Worst-case latency
/// under a sustained write stream is therefore `DRAIN_INTERVAL` — never worse than today.
pub const KICK_DEBOUNCE: Duration = Duration::from_millis(400);

// ----- SSE / local-write LIVENESS: wake the drain instead of waiting the full interval -----
//
// The drain's idle wait (deliverable-A loop) is normally a fixed `DRAIN_INTERVAL` sleep. Two
// sources shorten it to near-round-trip latency WITHOUT ever replacing the interval floor:
//   1. the relay SSE stream (`GET /sync/stream`) — a peer's push wakes us to pull promptly;
//   2. a local write committing through `db_service::db_execute` — nudges a push-capturing
//      cycle promptly (debounced).
// Both funnel into ONE process-global `tokio::sync::Notify`. Because `notify_one` stores AT
// MOST ONE permit, any number of wakes arriving DURING an in-flight cycle collapse into a
// single queued follow-up cycle — never a busy-loop. Neither source ever touches DrainHealth:
// a dead SSE stream with a working poll is NOT "unreachable" (the drain's own transport result
// stays the sole source of drain-health truth, R12/R3).

/// The single wake channel every liveness source notifies and the drain's idle wait awaits.
/// Runtime-agnostic (`Notify` is not bound to a runtime), so it survives drain re-spawns.
pub fn drain_wake() -> &'static tokio::sync::Notify {
    static WAKE: OnceLock<tokio::sync::Notify> = OnceLock::new();
    WAKE.get_or_init(tokio::sync::Notify::new)
}

/// The drain's latest LOCAL pull watermark, published each cycle (and seeded at start) so the
/// SSE lane can gate wakes: an incoming `changeset_seq <= watermark` is already merged and must
/// NOT trigger a redundant cycle. `i64::MIN` = not yet known (wake conservatively).
pub fn pull_watermark_pub() -> &'static AtomicI64 {
    static WM: OnceLock<AtomicI64> = OnceLock::new();
    WM.get_or_init(|| AtomicI64::new(i64::MIN))
}

/// True if an SSE wake carrying `event_seq` should trigger a drain cycle given the last-known
/// local pull `watermark`. Unknown watermark (`i64::MIN`) always wakes (we cannot prove we are
/// caught up); otherwise only a seq strictly beyond what we have merged is worth a pull. Pure
/// so the gate is unit-testable without a live relay.
pub fn should_wake(event_seq: i64, watermark: i64) -> bool {
    watermark == i64::MIN || event_seq > watermark
}

/// Wall-clock time (epoch ms) the drain began its idle wait; 0 while a cycle runs or no drain
/// is running. Lets the status say "catching up" as soon as the computer wakes, before the
/// drain has had its first cycle.
pub static DRAIN_IDLE_SINCE_MS: AtomicI64 = AtomicI64::new(0);

pub fn wall_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Whether an idle wait that began at `since_ms` (0 = not waiting) has lasted so much longer
/// than it can that the computer must have slept, or lost its connection for as long.
pub fn slept_through_wait(since_ms: i64, now_ms: i64) -> bool {
    since_ms > 0 && now_ms.saturating_sub(since_ms) > RESUME_GAP.as_millis() as i64
}

/// Whether the drain can vouch that this device has everything on the relay. Once the
/// computer wakes or the relay drops out, the tip it knew may be stale, so the status says
/// "catching up", never "up to date", until a pull reaches the tip again.
#[derive(Debug, Default)]
pub struct TipCheck {
    /// No pull has reached the relay's tip since the wake or the dropout.
    unconfirmed: bool,
    /// Ask the relay for its tip before the next cycle, once per wake, so the count is right.
    ask: bool,
    /// The last cycle's pull couldn't reach the relay: asking now would only wait out the
    /// same timeout and delay "Can't reach Relay", so the ask waits for a cycle that got through.
    offline: bool,
}

impl TipCheck {
    /// The computer slept through the drain's idle wait.
    pub fn woke(&mut self) {
        self.unconfirmed = true;
        self.ask = true;
    }

    /// After the drain's idle wait, begun at `since_ms` and ended at `now_ms`: a wait far
    /// longer than it can be means the computer slept through it.
    pub fn after_wait(&mut self, since_ms: i64, now_ms: i64) {
        if slept_through_wait(since_ms, now_ms) {
            tracing::debug!("sync: resumed after a pause; checking the relay for changes");
            self.woke();
        }
    }

    /// At the start of a cycle: publish catching up before the first page lands, and say
    /// whether to ask the relay for its tip now.
    pub fn start_cycle(&mut self, published: &PubCell<DrainProgress>) -> bool {
        if !self.unconfirmed {
            return false;
        }
        let prev = published.get();
        published.set(DrainProgress {
            catching_up: prev.pending_entries == 0,
            ..prev
        });
        let ask = self.ask && !self.offline;
        if ask {
            self.ask = false;
        }
        ask
    }

    /// After a cycle whose pull ended with `pull_error`: only a clean pull reached the tip.
    /// A pull that couldn't reach the relay leaves the tip unconfirmed even on a device that
    /// had everything; any other error leaves it as it was.
    pub fn after_cycle(&mut self, pull_error: Option<&yapstack_sync::SyncError>) {
        self.offline = pull_error.is_some_and(yapstack_sync::SyncError::is_network);
        self.unconfirmed = pull_error.is_some() && (self.unconfirmed || self.offline);
        if !self.unconfirmed {
            self.ask = false;
        }
    }

    /// Whether the status after a cycle says catching up: the outbox is empty (a push backlog
    /// shows as syncing instead) and the pull is behind or hasn't confirmed the tip.
    pub fn catching_up(&self, pending_entries: u64, pull_behind: u64) -> bool {
        pending_entries == 0 && (pull_behind > 0 || self.unconfirmed)
    }
}

/// The drain's published progress as the status reports it: when the computer slept through
/// the drain's idle wait and the first cycle since hasn't started, what it last published
/// can't be vouched for.
pub fn progress_for_status(now_ms: i64) -> DrainProgress {
    let mut progress = DRAIN_PROGRESS.get();
    progress.catching_up |= slept_through_wait(DRAIN_IDLE_SINCE_MS.load(Ordering::Acquire), now_ms);
    progress
}

// ----- Boot stagger: the audio backfill walk waits out the drain's first cycle -----
//
// At boot EVERYTHING starts at once: the changeset drain's catch-up merge + capture, the CRR
// trigger self-heal, the app's own first writes, and the audio lane's backfill walk. On the
// owner's log two of those lost the write lock to the same burst ("database is locked" from
// the walk AND a db_service writer in the same millisecond). The walk is documented
// idempotent and re-runnable, and its work is pure upload DEBT bookkeeping — nothing is
// waiting on it — so it is the one lane that can simply go LAST.
//
// The gate is a one-way latch: the drain sets it once a full cycle has COMPLETED (or once
// the drain thread exits, so a stopped/failed drain never strands the lane), and the walk
// waits on it with a bounded budget. Fail-open by construction: on timeout the walk runs
// anyway (its per-part busy-retry is what actually guarantees correctness — this gate only
// buys a calmer boot).

struct FirstCycleGate {
    done: Mutex<bool>,
    cv: Condvar,
}

fn first_cycle_gate() -> &'static FirstCycleGate {
    static CELL: OnceLock<FirstCycleGate> = OnceLock::new();
    CELL.get_or_init(|| FirstCycleGate {
        done: Mutex::new(false),
        cv: Condvar::new(),
    })
}

/// Re-arm the gate for a NEW drain spawn (app start, enable, re-login), so the newly spawned
/// audio lane waits for THAT drain's first cycle rather than reading a latch a previous drain
/// left set.
pub fn reset_first_drain_cycle() {
    *first_cycle_gate()
        .done
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = false;
}

/// Latch the gate open and wake every waiter. Called at the END of a completed drain cycle
/// and again when the drain thread exits — idempotent.
pub fn note_first_drain_cycle_done() {
    let mut g = first_cycle_gate()
        .done
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !*g {
        *g = true;
        first_cycle_gate().cv.notify_all();
    }
}

/// Block until the drain's first cycle completes, `stop` is raised, or `budget` elapses.
/// Returns true iff the gate actually opened (false = timed out / stopping — the caller
/// proceeds anyway).
pub fn wait_for_first_drain_cycle(stop: &AtomicBool, budget: Duration) -> bool {
    let gate = first_cycle_gate();
    let deadline = Instant::now() + budget;
    let mut done = gate.done.lock().unwrap_or_else(|e| e.into_inner());
    while !*done {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
        // Slice the wait so `stop` is re-checked promptly during a long budget.
        let (g, _) = gate
            .cv
            .wait_timeout(done, left.min(Duration::from_millis(250)))
            .unwrap_or_else(|e| e.into_inner());
        done = g;
    }
    true
}

// --- local-write kick debouncer ------------------------------------------------------------
//
// `note_local_write` (called from `db_service::db_execute`) pushes a trailing deadline; a
// dedicated debouncer thread fires ONE `drain_wake` once writes stay quiet for `KICK_DEBOUNCE`.
// The channel is a process global so the write path can reach it without threading a handle
// through Tauri state; `KICK_ARMED` makes `note_local_write` a cheap no-op whenever no drain
// (hence no debouncer) is running.

pub struct KickChannel {
    /// The trailing deadline: fire a wake once `Instant::now()` reaches it and no later write
    /// has pushed it forward. `None` = no write pending.
    pub deadline: Mutex<Option<Instant>>,
    pub cv: Condvar,
}

pub fn kick_channel() -> &'static KickChannel {
    static CH: OnceLock<KickChannel> = OnceLock::new();
    CH.get_or_init(|| KickChannel {
        deadline: Mutex::new(None),
        cv: Condvar::new(),
    })
}

/// True while a drain's debouncer thread is live and willing to consume kicks.
pub static KICK_ARMED: AtomicBool = AtomicBool::new(false);

/// Ownership stamp for [`KICK_ARMED`] (item 2). Each debouncer claims a unique generation on
/// entry and records it here; on exit it clears `KICK_ARMED` ONLY if it is still the owner
/// (`KICK_GEN` unchanged). Without this, `sync_enable` spawning a NEW debouncer BEFORE joining
/// the OLD one (`spawn_drain` then `prev.stop()`) let the stale debouncer's final store =false
/// clobber the flag the live one set =true — permanently disarming `note_local_write` so every
/// local-write push-kick was silently dropped.
pub static KICK_GEN: AtomicU64 = AtomicU64::new(0);

/// Nudge the drain to run a push-capturing cycle soon after a local write commits. Debounced
/// (see [`KICK_DEBOUNCE`]): a burst of writes collapses to one wake once they quiesce, and a
/// continuous stream (a live recording's segments) never settles so it rides the interval
/// instead of spawning a cycle per write. A cheap no-op when no drain is running.
pub fn note_local_write() {
    if !KICK_ARMED.load(Ordering::Acquire) {
        return;
    }
    let ch = kick_channel();
    *ch.deadline.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + KICK_DEBOUNCE);
    ch.cv.notify_one();
}

/// The debouncer's per-wait decision, factored out so the trailing-debounce settle logic is
/// unit-testable without sleeping.
#[derive(Debug, PartialEq, Eq)]
enum KickWait {
    /// No write pending — block until a kick arrives.
    Idle,
    /// A write is pending but its deadline is in the future — wait this long, then re-check
    /// (a later write may have pushed the deadline out again).
    WaitFor(Duration),
    /// The deadline has passed with no newer write — fire one wake now.
    Fire,
}

fn kick_wait(deadline: Option<Instant>, now: Instant) -> KickWait {
    match deadline {
        None => KickWait::Idle,
        Some(dl) if now >= dl => KickWait::Fire,
        Some(dl) => KickWait::WaitFor(dl - now),
    }
}

/// Spawn the trailing-debounce thread that turns local-write kicks into drain wakes. Returns
/// its shutdown flag + join handle (bundled into [`DrainHandle`] so every stop-site tears it
/// down). Cheap: it sleeps on a condvar until a kick arrives, and re-checks `stop` at most
/// once a second so shutdown is prompt.
pub fn spawn_write_kick_debouncer() -> Result<(Arc<AtomicBool>, std::thread::JoinHandle<()>), String>
{
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = shutdown.clone();
    let join = std::thread::Builder::new()
        .name("yapstack-sync-writekick".into())
        .spawn(move || {
            let ch = kick_channel();
            // Claim a unique ownership generation for KICK_ARMED (item 2): become the current
            // owner, then arm. A later-spawned debouncer overwrites KICK_GEN, so THIS thread's
            // stale exit-store below is suppressed once it is no longer the owner.
            // `fetch_add` already publishes this thread's ownership (KICK_GEN == prev + 1 ==
            // my_gen); a follow-up `store(my_gen)` would clobber a newer debouncer that raced
            // in between, so it is deliberately omitted.
            //
            // Claim + arm happen under the channel mutex, as does the exit's owner-check +
            // disarm below, so the two are mutually atomic. Otherwise a stale debouncer could
            // read itself as owner, a new one claim and arm, and the stale store =false land
            // last, disarming the live debouncer for good.
            let my_gen = {
                let mut g = ch.deadline.lock().unwrap_or_else(|e| e.into_inner());
                // Drop any stale deadline a prior drain left behind, then arm.
                *g = None;
                KICK_ARMED.store(true, Ordering::Release);
                KICK_GEN.fetch_add(1, Ordering::SeqCst) + 1
            };
            let poll_cap = Duration::from_secs(1);
            while !stop.load(Ordering::SeqCst) {
                let mut g = ch.deadline.lock().unwrap_or_else(|e| e.into_inner());
                match kick_wait(*g, Instant::now()) {
                    KickWait::Idle => {
                        // Block until a kick (or the periodic re-check) wakes us.
                        let (ng, _) = ch
                            .cv
                            .wait_timeout(g, poll_cap)
                            .unwrap_or_else(|e| e.into_inner());
                        drop(ng);
                    }
                    KickWait::WaitFor(d) => {
                        let (ng, _) = ch
                            .cv
                            .wait_timeout(g, d.min(poll_cap))
                            .unwrap_or_else(|e| e.into_inner());
                        drop(ng);
                    }
                    KickWait::Fire => {
                        *g = None;
                        drop(g);
                        drain_wake().notify_one();
                    }
                }
            }
            // Item 2: only the CURRENT owner disarms. If a newer debouncer has since claimed
            // KICK_GEN, this stale thread leaves KICK_ARMED alone so the live one stays armed.
            let _g = ch.deadline.lock().unwrap_or_else(|e| e.into_inner());
            if KICK_GEN.load(Ordering::SeqCst) == my_gen {
                KICK_ARMED.store(false, Ordering::Release);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok((shutdown, join))
}

/// The SSE lane's handler for one wakeup: run a drain cycle when the seq is beyond the local
/// pull watermark. A wake by itself resets no capability state (O3 as amended).
pub fn on_sse_wake(seq: i64) {
    if should_wake(seq, pull_watermark_pub().load(Ordering::Acquire)) {
        drain_wake().notify_one();
    }
}

/// First reconnect delay after the SSE stream drops (deliverable 1). Doubles each
/// consecutive failure up to [`SSE_BACKOFF_MAX`]; resets on a successful (re)connect.
pub const SSE_BACKOFF_INITIAL: Duration = Duration::from_secs(1);
/// Cap on the SSE reconnect backoff. The polling interval keeps running underneath the
/// whole time, so an unreachable relay still syncs at the [`DRAIN_INTERVAL`] floor while the
/// stream retries no more often than this.
pub const SSE_BACKOFF_MAX: Duration = Duration::from_secs(30);

/// Next SSE reconnect backoff: double `prev`, capped at [`SSE_BACKOFF_MAX`]. Pure so the
/// 1s→2s→4s→…→30s→30s schedule is unit-testable. The caller resets to [`SSE_BACKOFF_INITIAL`]
/// on a successful (re)connect.
pub fn next_sse_backoff(prev: Duration) -> Duration {
    (prev * 2).min(SSE_BACKOFF_MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::removed::{note_if_removed, REMOVED};
    use crate::test_support::SESSION_SLOT;

    #[test]
    fn an_sse_wake_alone_requests_no_capability_reset() {
        // O3 as amended: only the relay's levels, the roster and a local removal reset the
        // backoff. Removing a device does, and the command tests that remove one hold the
        // session slot, so with it held and the flag cleared any pending flag came from the wakes.
        let _slot = SESSION_SLOT.blocking_lock();
        CAPABILITY_RESETS
            .raise_backoff
            .store(false, Ordering::SeqCst);
        for seq in [i64::MAX, 0, 1] {
            on_sse_wake(seq);
        }
        assert!(!CAPABILITY_RESETS.pending());
    }

    /// Whether something woke the drain, without a drain to use the wake up.
    async fn woken(within: Duration) -> bool {
        tokio::time::timeout(within, drain_wake().notified())
            .await
            .is_ok()
    }

    const AT_ONCE: Duration = Duration::from_millis(20);

    #[tokio::test]
    async fn a_change_on_the_relay_wakes_the_drain() {
        let _slot = SESSION_SLOT.lock().await;
        let watermark = pull_watermark_pub().swap(10, Ordering::SeqCst);
        woken(AT_ONCE).await;
        on_sse_wake(10);
        let already_here = woken(AT_ONCE).await;
        on_sse_wake(11);
        let new = woken(AT_ONCE).await;
        pull_watermark_pub().store(watermark, Ordering::SeqCst);
        assert!(!already_here);
        assert!(new);
    }

    #[tokio::test]
    async fn a_local_write_wakes_the_drain() {
        let _slot = SESSION_SLOT.lock().await;
        let (stop, debouncer) = spawn_debouncer_and_await_claim();
        woken(AT_ONCE).await;
        note_local_write();
        let written = woken(Duration::from_secs(30)).await;
        let once = !woken(KICK_DEBOUNCE * 2).await;
        stop.store(true, Ordering::SeqCst);
        kick_channel().cv.notify_all();
        debouncer.join().unwrap();
        assert!(written);
        assert!(once);
    }

    /// Both ways: a removed device holds still at once, and one that is back goes on at once.
    #[tokio::test]
    async fn a_changed_removal_wakes_the_drain() {
        let _slot = SESSION_SLOT.lock().await;
        let me = uuid::Uuid::from_u128(7);
        let list = |status: &str| {
            [yapstack_common::auth::DeviceInfo {
                client_id: me,
                ed25519_pub: String::new(),
                label: "This Mac".into(),
                platform: String::new(),
                status: status.into(),
                added_at: String::new(),
                sync_capability: 0,
                capability_seen_at: None,
                declined: false,
                request_id: None,
            }]
        };
        REMOVED.set(false);
        woken(AT_ONCE).await;
        let mut woke = Vec::new();
        for status in ["active", "revoked", "revoked", "active"] {
            note_if_removed(&list(status), me);
            woke.push(woken(AT_ONCE).await);
        }
        REMOVED.reset();
        assert_eq!(woke, [false, true, false, true]);
    }

    #[test]
    fn a_wait_far_longer_than_the_drain_interval_means_the_computer_slept() {
        let now = 1_000_000_000;
        assert!(!slept_through_wait(0, now), "not waiting");
        assert!(
            !slept_through_wait(now - 5_000, now),
            "an ordinary idle wait"
        );
        assert!(!slept_through_wait(now, now));
        assert!(
            slept_through_wait(now - 8 * 3_600_000, now),
            "a night asleep"
        );
        assert!(
            !slept_through_wait(now + 60_000, now),
            "the clock moved back"
        );
    }

    /// After a wake the status says "catching up" until a pull reaches the relay's tip; a
    /// device idling with everything never leaves "up to date".
    #[test]
    fn after_a_wake_only_a_pull_that_reaches_the_tip_counts_as_up_to_date() {
        use yapstack_sync::SyncError;
        static PUBLISHED: PubCell<DrainProgress> = PubCell::new();
        let offline = SyncError::Network("connection refused".into());
        let refused = SyncError::Transport("500".into());
        let caught_up = DrainProgress {
            last_success: Some("before".into()),
            ..Default::default()
        };
        let mut tip = TipCheck::default();

        // Normal idle: nothing published at the start, and clean cycles end up to date.
        PUBLISHED.set(caught_up.clone());
        assert!(!tip.start_cycle(&PUBLISHED));
        assert_eq!(PUBLISHED.get(), caught_up);
        tip.after_cycle(None);
        assert!(!tip.catching_up(0, 0));
        assert!(tip.catching_up(0, 3), "a known backlog still counts");

        // Woke: catching up shows before the first page, and the relay is asked once.
        tip.woke();
        assert!(tip.start_cycle(&PUBLISHED));
        assert!(PUBLISHED.get().catching_up, "{:?}", PUBLISHED.get());
        // The network isn't back yet, then a pull fails part-way: still not up to date, even
        // though no count is known.
        tip.after_cycle(Some(&offline));
        assert!(tip.catching_up(0, 0));
        assert!(
            !tip.catching_up(2, 0),
            "a push backlog shows as syncing instead"
        );
        PUBLISHED.set(caught_up.clone());
        assert!(!tip.start_cycle(&PUBLISHED), "asked once per wake");
        assert!(PUBLISHED.get().catching_up);
        tip.after_cycle(Some(&refused));
        assert!(tip.catching_up(0, 0));
        // A pull that reaches the tip settles it.
        tip.after_cycle(None);
        assert!(!tip.catching_up(0, 0));
        PUBLISHED.set(caught_up.clone());
        assert!(!tip.start_cycle(&PUBLISHED));
        assert_eq!(PUBLISHED.get(), caught_up);

        // Losing the relay counts like a wake; any other error on a confirmed device doesn't.
        tip.after_cycle(Some(&refused));
        assert!(!tip.catching_up(0, 0));
        tip.after_cycle(Some(&offline));
        assert!(tip.catching_up(0, 0));
        tip.after_cycle(None);
        assert!(!tip.catching_up(0, 0));
    }

    /// Only a wait the computer slept through starts a wake: catching up, and one ask.
    #[test]
    fn a_wait_the_computer_slept_through_starts_a_wake() {
        static PUBLISHED: PubCell<DrainProgress> = PubCell::new();
        let now = 1_000_000_000;

        let mut tip = TipCheck::default();
        tip.after_wait(now - 5_000, now);
        assert!(!tip.catching_up(0, 0), "an ordinary idle wait");
        assert!(!tip.start_cycle(&PUBLISHED));

        tip.after_wait(now - 8 * 3_600_000, now);
        assert!(tip.catching_up(0, 0), "a night asleep");
        assert!(tip.start_cycle(&PUBLISHED), "asks the relay for its tip");
        assert!(!tip.start_cycle(&PUBLISHED), "once");
    }

    /// Offline after a wake, the relay is asked for its tip once, not before every cycle:
    /// each ask can wait out the connect timeout and delay "Can't reach Relay".
    #[test]
    fn the_relay_is_asked_for_its_tip_once_per_wake_and_not_while_it_is_unreachable() {
        use yapstack_sync::SyncError;
        static PUBLISHED: PubCell<DrainProgress> = PubCell::new();
        let offline = SyncError::Network("connection refused".into());
        let asks = |tip: &mut TipCheck, pulls: &[Option<&SyncError>]| {
            pulls
                .iter()
                .filter(|pull| {
                    let asked = tip.start_cycle(&PUBLISHED);
                    tip.after_cycle(**pull);
                    asked
                })
                .count()
        };

        // Woke offline: one ask, then none for the cycles while the relay stays unreachable.
        let mut tip = TipCheck::default();
        tip.woke();
        assert_eq!(asks(&mut tip, &[Some(&offline); 5]), 1);

        // Asleep while offline: no ask until a cycle gets through.
        let mut tip = TipCheck::default();
        tip.after_cycle(Some(&offline));
        tip.woke();
        assert_eq!(asks(&mut tip, &[Some(&offline); 5]), 0);
        let partial = SyncError::Transport("500".into());
        assert_eq!(
            asks(&mut tip, &[Some(&partial)]),
            0,
            "this cycle followed an offline one"
        );
        assert_eq!(asks(&mut tip, &[None]), 1, "the next cycle asks");

        // A dropout on its own is no wake: no ask, the pull confirms the tip.
        let mut tip = TipCheck::default();
        assert_eq!(
            asks(&mut tip, &[Some(&offline), Some(&offline), None, None]),
            0
        );
    }

    #[test]
    fn wake_gate_skips_already_merged_seqs() {
        // Unknown watermark → always wake (we cannot prove we are caught up).
        assert!(should_wake(1, i64::MIN));
        assert!(should_wake(0, i64::MIN));
        // Known watermark → only a seq strictly beyond what we merged is worth a pull.
        assert!(should_wake(11, 10), "a newer seq wakes");
        assert!(!should_wake(10, 10), "our own tip does not re-trigger");
        assert!(!should_wake(9, 10), "an already-merged seq is skipped");
    }

    #[test]
    fn kick_wait_is_trailing_debounce() {
        let now = Instant::now();
        // No pending write → block for a kick.
        assert_eq!(kick_wait(None, now), KickWait::Idle);
        // Deadline reached (or passed) with no newer write → fire once.
        assert_eq!(kick_wait(Some(now), now), KickWait::Fire);
        assert_eq!(
            kick_wait(Some(now - Duration::from_millis(1)), now),
            KickWait::Fire
        );
        // Deadline in the future (a write pushed it out) → keep waiting, do not fire yet.
        // This is the recording-workload guard: continuous writes keep pushing the deadline
        // so the kick never settles and the session rides DRAIN_INTERVAL.
        match kick_wait(Some(now + KICK_DEBOUNCE), now) {
            KickWait::WaitFor(d) => assert!(d <= KICK_DEBOUNCE && d > Duration::ZERO),
            other => panic!("expected WaitFor, got {other:?}"),
        }
    }

    /// The load-bearing anti-busy-loop invariant: `Notify::notify_one` stores AT MOST ONE
    /// permit, so N wakes arriving during an in-flight cycle collapse into exactly ONE
    /// queued follow-up cycle — never a storm. Uses a local `Notify` (identical primitive
    /// to `drain_wake`) so the assertion is deterministic and isolated from other tests.
    #[tokio::test(flavor = "current_thread")]
    async fn wakes_coalesce_to_one_followup() {
        let n = tokio::sync::Notify::new();
        // Five wakes arrive while the "drain" is busy (nobody awaiting yet).
        for _ in 0..5 {
            n.notify_one();
        }
        // The next idle wait returns immediately (the single stored permit)...
        tokio::time::timeout(Duration::from_millis(100), n.notified())
            .await
            .expect("one coalesced permit must wake the first follow-up");
        // ...but a SECOND wait blocks: the five wakes produced only ONE follow-up.
        assert!(
            tokio::time::timeout(Duration::from_millis(50), n.notified())
                .await
                .is_err(),
            "coalesced wakes must not queue a second follow-up cycle"
        );
    }

    /// Spawn a debouncer and return once it has claimed `KICK_GEN` (and so armed: both
    /// happen in one critical section). Waiting on `KICK_ARMED` instead is vacuous when an
    /// earlier debouncer already set it, which let the test race the new thread's start.
    fn spawn_debouncer_and_await_claim() -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
        use std::sync::atomic::Ordering;
        let claimed = KICK_GEN.load(Ordering::SeqCst) + 1;
        let handle = spawn_write_kick_debouncer().unwrap();
        let t0 = Instant::now();
        while KICK_GEN.load(Ordering::SeqCst) < claimed {
            assert!(
                t0.elapsed() < Duration::from_secs(30),
                "debouncer thread never claimed its generation"
            );
            std::thread::yield_now();
        }
        handle
    }

    /// Regression guard for the re-enable disarm bug: `sync_enable` spawns the NEW
    /// debouncer (inside `spawn_drain`) BEFORE it joins the OLD handle's debouncer
    /// (`prev.stop()`). Without generation ownership (`KICK_GEN`) the stale debouncer's
    /// final `KICK_ARMED = false` clobbered the flag the live one had just set, turning
    /// `note_local_write` into a permanent no-op so every push-kick was dropped.
    ///
    /// This reproduces the exact ordering with the REAL `spawn_write_kick_debouncer` +
    /// stop/join, then asserts the invariant: a live debouncer stays armed.
    #[test]
    fn stale_debouncer_shutdown_disarms_the_live_debouncer() {
        use std::sync::atomic::Ordering;
        let _serial = SESSION_SLOT.blocking_lock();
        KICK_ARMED.store(false, Ordering::SeqCst);

        // The OLD drain's debouncer — still alive in SyncRuntimeState (e.g. after a
        // terminal refresh `break`). This is the thread `prev.stop()` will join.
        let (old_shutdown, old_join) = spawn_debouncer_and_await_claim();

        // sync_enable runs `spawn_drain` FIRST → a NEW debouncer is spawned and arms.
        let (new_shutdown, new_join) = spawn_debouncer_and_await_claim();

        // ...THEN `prev.stop()` joins the OLD debouncer, whose final statement stores
        // KICK_ARMED = false.
        old_shutdown.store(true, Ordering::SeqCst);
        kick_channel().cv.notify_all();
        old_join.join().unwrap();

        // Capture the observable state: a LIVE (new) debouncer still exists, so the flag
        // must be armed and a kick must register a deadline.
        let armed_with_live_debouncer = KICK_ARMED.load(Ordering::Acquire);
        *kick_channel()
            .deadline
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        note_local_write();
        let kick_registered = kick_channel()
            .deadline
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();

        // Tear down the still-live new debouncer and reset the globals for other tests.
        new_shutdown.store(true, Ordering::SeqCst);
        kick_channel().cv.notify_all();
        new_join.join().unwrap();
        *kick_channel()
            .deadline
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        KICK_ARMED.store(false, Ordering::SeqCst);

        assert!(
            armed_with_live_debouncer,
            "a live debouncer must remain armed after a STALE debouncer shuts down"
        );
        assert!(
            kick_registered,
            "note_local_write must register a kick while a live debouncer exists"
        );
    }

    /// `note_local_write` is a cheap no-op when no drain (hence no debouncer) is armed —
    /// it must never panic or set a stray deadline that a later drain would over-fire on.
    #[test]
    fn note_local_write_is_noop_when_unarmed() {
        let _serial = SESSION_SLOT.blocking_lock();
        // KICK_ARMED starts false in a unit-test process (no debouncer thread).
        KICK_ARMED.store(false, std::sync::atomic::Ordering::SeqCst);
        *kick_channel()
            .deadline
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        note_local_write();
        assert_eq!(
            *kick_channel().deadline.lock().unwrap(),
            None,
            "an unarmed kick must not set a deadline"
        );
    }

    #[test]
    fn backfill_walk_waits_for_the_first_drain_cycle_then_falls_open() {
        let _slot = SESSION_SLOT.blocking_lock();
        // Boot stagger: the audio lane's backfill walk holds off until the changeset drain has
        // completed ONE cycle, so it is not competing for the write lock during the boot burst
        // (catch-up merge + capture + self-heal). It is a POLITENESS gate, never a dependency:
        // it fails open on a budget so a slow, wedged, or absent drain can never stop a device
        // from backing up its library.
        let never_stop = AtomicBool::new(false);

        // Un-signalled: the waiter times out and reports that it did NOT wait for a cycle.
        reset_first_drain_cycle();
        let t0 = Instant::now();
        assert!(
            !wait_for_first_drain_cycle(&never_stop, Duration::from_millis(120)),
            "an un-signalled gate must fall open on the budget, not block forever"
        );
        assert!(
            t0.elapsed() >= Duration::from_millis(100),
            "the waiter actually waited out its budget"
        );

        // Signalled by a completed cycle: the waiter is released promptly.
        let signaller = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(40));
            note_first_drain_cycle_done();
        });
        let t1 = Instant::now();
        assert!(
            wait_for_first_drain_cycle(&never_stop, Duration::from_secs(10)),
            "a completed drain cycle releases the walk"
        );
        assert!(
            t1.elapsed() < Duration::from_secs(5),
            "released by the signal, not by the budget"
        );
        signaller.join().unwrap();

        // The latch is one-way and re-entrant until the next drain spawn re-arms it.
        assert!(wait_for_first_drain_cycle(
            &never_stop,
            Duration::from_millis(1)
        ));
        note_first_drain_cycle_done();
        assert!(wait_for_first_drain_cycle(
            &never_stop,
            Duration::from_millis(1)
        ));

        // A stopping lane never waits at all (shutdown must not be delayed by the gate).
        reset_first_drain_cycle();
        let stopping = AtomicBool::new(true);
        let t2 = Instant::now();
        assert!(!wait_for_first_drain_cycle(
            &stopping,
            Duration::from_secs(30)
        ));
        assert!(
            t2.elapsed() < Duration::from_secs(1),
            "a stopping lane returns immediately"
        );
        // Leave the global latch open so no other test in this process can be gated by it.
        note_first_drain_cycle_done();
    }

    #[test]
    fn sse_backoff_doubles_and_caps() {
        // 1s → 2 → 4 → 8 → 16 → 30 (capped) → 30 (stays capped).
        let mut d = SSE_BACKOFF_INITIAL;
        assert_eq!(d, Duration::from_secs(1));
        let expected = [2u64, 4, 8, 16, 30, 30, 30];
        for want in expected {
            d = next_sse_backoff(d);
            assert_eq!(d, Duration::from_secs(want), "backoff step to {want}s");
        }
        assert_eq!(d, SSE_BACKOFF_MAX, "never exceeds the cap");
    }
}
