// SPDX-License-Identifier: AGPL-3.0-only
//! What the sync lanes last reported, for an app to show: health, progress, versions and
//! capabilities. Each lane writes its own; nothing here holds a token or a key.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use uuid::Uuid;
use yapstack_common::auth::DeviceInfo;
use yapstack_sync::audio::{StuckUploads, Uploader};
use yapstack_sync::{outbox, CrsqlDb};

use crate::cache::update_session;
use crate::probe::*;
use crate::relay::*;
use crate::removed::REMOVED;
use crate::renewal::invalidate_session_credentials;
use crate::secrets::SessionStore;
use crate::version::*;

/// A process-global publish/read cell: a lane thread overwrites the whole snapshot, the
/// command thread clones it out. Reads and writes are POISON-TOLERANT (`into_inner`) —
/// a panicking publisher must never make the status surface permanently unreadable.
///
/// Only for cells whose `Default` IS the correct seed AND the correct reset value. A cell
/// with a load-bearing sentinel (e.g. `pull_watermark_pub`'s `i64::MIN` "unknown") must stay
/// hand-rolled, or the sentinel silently becomes 0.
#[derive(Default)]
pub struct PubCell<T: Clone + Default> {
    cell: OnceLock<RwLock<T>>,
}

impl<T: Clone + Default> PubCell<T> {
    pub const fn new() -> Self {
        Self {
            cell: OnceLock::new(),
        }
    }

    fn slot(&self) -> &RwLock<T> {
        self.cell.get_or_init(|| RwLock::new(T::default()))
    }

    pub fn get(&self) -> T {
        self.slot()
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set(&self, next: T) {
        *self.slot().write().unwrap_or_else(|e| e.into_inner()) = next;
    }

    /// Clear back to the default snapshot, so a later poll never shows stale state from a
    /// drain/uploader that has stopped or a session that was cleared.
    pub fn reset(&self) {
        self.set(T::default());
    }
}

impl<T: Clone + Default + PartialEq> PubCell<T> {
    /// Publish, returning true if the value CHANGED (so the caller logs only on a
    /// transition, never every 5s cycle).
    pub fn set_if_changed(&self, next: T) -> bool {
        let mut g = self.slot().write().unwrap_or_else(|e| e.into_inner());
        if *g != next {
            *g = next;
            true
        } else {
            false
        }
    }
}

// ----- Drain health (Bug A/B status surfacing) -----
//
// The drain runs on its own thread; `sync_status` runs on the command thread. This
// process-global cell is the one-way channel between them: the drain writes its latest
// health, and `build_status_dto` reads it to surface an auth-expired phase or a
// distinct failing `last_error` — the "existing sync status mechanism" the
// frontend already renders (phase string + last_error). Never carries token material.

/// The drain's latest self-reported health.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DrainHealth {
    /// Cycling normally (or not started).
    #[default]
    Ok,
    /// The relay rejected the access token AND a refresh was impossible (no refresh
    /// token) or also rejected — the owner must sign in again. The drain has STOPPED
    /// (it never hot-loops on a dead token).
    AuthExpired,
    /// [`DRAIN_FAIL_SURFACE_THRESHOLD`] CONSECUTIVE drain cycles hit a (non-fatal) transport
    /// error in push OR pull (F2). Surfaces the VERBATIM latest error as `last_error` so the
    /// frontend's `deriveSyncDisplay` renders the distinct "Sync error" state — before F2 the
    /// owner watched "syncing" with nothing moving and zero feedback. The drain keeps
    /// retrying (not fatal); a single transient blip stays quiet, and a later clean cycle
    /// clears it.
    Failing(String),
    /// Like [`DrainHealth::Failing`] but the surfaced error is a transport-layer CONNECTIVITY
    /// failure ([`yapstack_sync::SyncError::Network`] — the relay is unreachable), classified
    /// at the transport (never by string-matching). Surfaced as the distinct `unreachable`
    /// phase so the UI shows the amber "Can't reach relay" state instead of the destructive
    /// red "Sync error" (R3, closes the TODO(T02x) pair). The drain keeps retrying; a later
    /// clean cycle clears it.
    Unreachable(String),
}

/// Seeded from `Default` — [`DrainHealth::Ok`], i.e. "cycling normally (or not started)".
pub static DRAIN_HEALTH: PubCell<DrainHealth> = PubCell::new();

/// How many CONSECUTIVE drain cycles must hit a (non-fatal) push/pull error before the
/// panel flips to a distinct "Sync error" state (F2). A single blip — relay restart, laptop
/// sleep, a momentary network drop — is common and self-heals next cycle, so we require a
/// short run before nagging the owner; the verbatim error is then surfaced honestly. A later
/// clean cycle clears it. Value 2: the smallest run that distinguishes a real outage from a
/// one-cycle transient.
pub const DRAIN_FAIL_SURFACE_THRESHOLD: u32 = 2;

/// What the F2 threshold step decided this cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailSurface {
    /// A failure, but not enough consecutive ones yet — stay quiet (a single blip).
    Quiet,
    /// The consecutive-failure run reached [`DRAIN_FAIL_SURFACE_THRESHOLD`] — surface the
    /// verbatim error as a distinct failing state.
    Surface,
    /// A clean cycle — reset the run and clear any prior failing state.
    Clear,
}

/// Fold one cycle's success/failure into the running consecutive-failure count and decide
/// whether to surface a failing state, stay quiet, or clear (F2). Pure — extracted so the
/// "1 blip stays quiet, 2-in-a-row surfaces, a later success clears" contract is unit-tested
/// without spinning up the drain thread. `cycle_failed` is true for any non-fatal transport
/// error or a cycle-fatal local fault.
pub fn fail_surface_step(consecutive_errors: &mut u32, cycle_failed: bool) -> FailSurface {
    if cycle_failed {
        *consecutive_errors = consecutive_errors.saturating_add(1);
        if *consecutive_errors >= DRAIN_FAIL_SURFACE_THRESHOLD {
            FailSurface::Surface
        } else {
            FailSurface::Quiet
        }
    } else {
        *consecutive_errors = 0;
        FailSurface::Clear
    }
}

// ----- Drain progress (T024 push-progress surfacing) -----
//
// A second one-way channel from the drain thread to the polled `sync_status`, alongside
// `DrainHealth`. Where health carries the exceptional states (auth-expired / failing),
// this carries the NORMAL push progress the owner had no way to see: how many entries /
// bytes are still queued, how many have been acked this drain session, whether a push is
// in flight, and when the outbox was last fully drained. Read straight from the cheap
// `outbox::pending` view each cycle — no counter to keep in step with the table. Carries
// only counts/bytes/timestamps: never token, key, or plaintext material.

/// The drain's latest self-reported push progress.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrainProgress {
    /// Unacked entries still to push as of the last cycle (0 == up to date).
    pub pending_entries: u64,
    /// Total ciphertext bytes of those unacked entries.
    pub pending_bytes: u64,
    /// Entries acked since THIS drain thread started (cumulative across cycles). Resets
    /// when a fresh drain spawns (re-login / enable), so it reads as "this session".
    pub acked_this_session: u64,
    /// True while a backlog remains (`pending_entries > 0`) — drives the `syncing` phase.
    pub syncing: bool,
    /// RFC3339 of the last cycle that completed with the outbox fully drained AND the
    /// relay reachable — the "last synced" time the panel shows relative to now.
    pub last_success: Option<String>,
    /// R12: PULL-side backlog. True when this device's pull watermark is behind the
    /// last-known relay tip — it is actively CATCHING UP and must NOT claim "up to date"
    /// merely because the outbox is empty. Distinct from `syncing` (which is the PUSH
    /// backlog). Set at cycle START (from the last-known tip) so a long catch-up pull shows
    /// honestly WHILE it grinds, not only after it finishes.
    pub catching_up: bool,
    /// R12: changesets still to pull to reach the last-known relay tip (0 when caught up or
    /// the tip is not yet known). Counts CHANGESETS (commit-ordered seqs), not cells.
    pub pull_behind: u64,
    /// Item 1: DURABLE count of changesets held in the crypto-quarantine — peer writes this
    /// device pulled but could not decrypt/decode (corruption, tampering, or a not-yet-arrived
    /// key epoch). Read from `_yapstack_crypto_quarantine` each cycle. A NON-ZERO value is a
    /// persistent, non-dismissable warning (a potential tamper signal), shown INDEPENDENTLY of
    /// the up-to-date state: a device is honestly caught up (watermark at the tip) yet still
    /// flags "N unreadable". Cleared only when a manual retry recovers every changeset.
    pub crypto_quarantined: u64,
    /// What this device keeps back because it is too big to push, named for the user.
    pub too_big_to_sync: Vec<String>,
}

/// The drain rebuilds the WHOLE snapshot each cycle; `reset()` is "nothing pending,
/// never synced".
pub static DRAIN_PROGRESS: PubCell<DrainProgress> = PubCell::new();

// ----- Sync capability notice (ADR 0006 §5) -----

/// The drain's latest sync capability state, published each cycle for lane status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CapabilityNotice {
    #[default]
    None,
    UpdateRequired,
    AnotherDeviceNeedsUpdate,
    /// A raise to `level` was refused because of `blockers`.
    WaitingFor {
        level: i32,
        blockers: Vec<yapstack_common::sync::CapabilityBlocker>,
    },
    RelayNeedsUpdate,
}

pub static CAPABILITY_NOTICE: PubCell<CapabilityNotice> = PubCell::new();

/// Capability resets other lanes request for the drain's connection, which only the drain
/// thread touches. The drain applies them before its next cycle.
pub struct CapabilityResets {
    /// O3: set by the events that may have unblocked a refused floor raise (the roster shows
    /// every blocker updated or gone, a device removed here): clear the raise backoff.
    pub(crate) raise_backoff: AtomicBool,
}

impl CapabilityResets {
    const fn new() -> Self {
        Self {
            raise_backoff: AtomicBool::new(false),
        }
    }

    pub fn request_raise_backoff_reset(&self) {
        self.raise_backoff.store(true, Ordering::Release);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn pending(&self) -> bool {
        self.raise_backoff.load(Ordering::Acquire)
    }

    /// Apply the resets requested since the last call to the drain's connection.
    pub fn apply(&self, conn: &rusqlite::Connection) {
        if self.raise_backoff.swap(false, Ordering::AcqRel) {
            if let Err(e) = yapstack_sync::state::clear_raise_backoff(conn) {
                tracing::warn!("sync drain: could not clear the floor-raise backoff: {e}");
            }
        }
    }
}

pub static CAPABILITY_RESETS: CapabilityResets = CapabilityResets::new();

/// True when the device index shows that every device a refused raise named has since
/// reached the level, been revoked, or left the account, so the raise is worth asking again.
pub fn roster_clears_capability_blockers(
    notice: &CapabilityNotice,
    devices: &[DeviceInfo],
) -> bool {
    let CapabilityNotice::WaitingFor { level, blockers } = notice else {
        return false;
    };
    !blockers.is_empty()
        && blockers.iter().all(|b| {
            devices
                .iter()
                .find(|d| d.client_id == b.client_id)
                .is_none_or(|d| d.status == "revoked" || d.sync_capability >= *level)
        })
}

/// The drain's latest version advisory (ADR 0006 §5.9), published for lane status.
pub static VERSION_ADVISORY: PubCell<Option<VersionAdvisory>> = PubCell::new();

/// The workspace's capability levels as the relay last returned them (ADR 0006 §5.4, §5.6),
/// seeded from the persisted copy at drain start. For the UX feature gate only: it never
/// authorizes a push, which the relay checks per batch.
pub static RELAY_CAPABILITY: PubCell<Option<yapstack_common::sync::SyncCapabilityLevels>> =
    PubCell::new();

/// Clear every lane's published state, so a status poll never shows what a stopped drain,
/// uploader or cleared session last published. The relay levels are replaced by
/// `relay_capability` in the same step: a starting drain passes the floor persisted for its
/// workspace, so a respawn never shows "no floor" in between; sign-out and sync off pass
/// `None`.
pub fn reset_published_lane_state(
    relay_capability: Option<yapstack_common::sync::SyncCapabilityLevels>,
) {
    DRAIN_HEALTH.set_if_changed(DrainHealth::Ok);
    DRAIN_PROGRESS.reset();
    CAPABILITY_NOTICE.reset();
    RELAY_CAPABILITY.set(relay_capability);
    VERSION_ADVISORY.reset();
    AUDIO_LANE.reset();
    REMOVED.reset();
}

/// The levels persisted for `workspace` in the DB at `path`, or `None` when there are none
/// or the DB can't be read.
pub fn persisted_relay_capability(
    path: &Path,
    workspace: Uuid,
) -> Option<yapstack_common::sync::SyncCapabilityLevels> {
    let db = CrsqlDb::open(path).ok()?;
    yapstack_sync::state::relay_capability(db.conn(), workspace).unwrap_or(None)
}

/// Fold one cycle's relay levels into `cell` (for lane status) and persist them for the
/// workspace (for the next drain start). A cycle that learned nothing changes nothing.
pub fn publish_relay_capability(
    cell: &PubCell<Option<yapstack_common::sync::SyncCapabilityLevels>>,
    conn: &Connection,
    workspace: Uuid,
    levels: Option<yapstack_common::sync::SyncCapabilityLevels>,
) {
    let Some(levels) = levels else {
        return;
    };
    cell.set(Some(levels));
    if let Err(e) = yapstack_sync::state::record_relay_capability(conn, workspace, levels) {
        tracing::warn!("sync drain: could not persist the relay floor: {e}");
    }
}

/// The notice a drain starts with, from the levels persisted by earlier runs: the nudge
/// survives a restart while the relay is unreachable. Refusals and holds are not seeded;
/// they come back from the first cycle that meets them.
pub fn seeded_capability_notice(
    persisted: Option<yapstack_common::sync::SyncCapabilityLevels>,
    own_level: i32,
) -> CapabilityNotice {
    match persisted {
        Some(l) if l.requested_sync_capability > own_level => {
            CapabilityNotice::AnotherDeviceNeedsUpdate
        }
        _ => CapabilityNotice::None,
    }
}

/// Apply one advisory fetch result: keep, replace or clear the last-seen minimum, and
/// persist the change (a clear included) so a restart sees the same value.
pub fn apply_min_client_version(
    conn: &rusqlite::Connection,
    workspace: Uuid,
    last_seen: &mut Option<String>,
    fetched: Result<Option<String>, String>,
) {
    let refreshed = refreshed_min_client_version(fetched, last_seen.clone());
    if refreshed == *last_seen {
        return;
    }
    let persisted = match refreshed.as_deref() {
        Some(min) => yapstack_sync::state::set_relay_min_client_version(conn, workspace, min),
        None => yapstack_sync::state::clear_relay_min_client_version(conn, workspace),
    };
    if let Err(e) = persisted {
        tracing::warn!("sync drain: could not persist the relay's minimum version: {e}");
    }
    *last_seen = refreshed;
}

/// How often the drain re-reads the relay's `min_client_version` when nothing changes.
const ADVISORY_REFRESH_INTERVAL: Duration = Duration::from_secs(15 * 60);

/// When the drain should re-read the relay's `min_client_version`: on the first cycle,
/// whenever the relay's reachability flips (lost, or reconnected), and otherwise at most
/// every [`ADVISORY_REFRESH_INTERVAL`]. SSE wakes and local-write kicks run extra cycles;
/// none of them refetch.
#[derive(Debug, Default)]
struct AdvisoryThrottle {
    last_fetch: Option<Instant>,
    last_reachable: Option<bool>,
}

impl AdvisoryThrottle {
    fn should_fetch(&mut self, now: Instant, reachable: bool) -> bool {
        let transition = self.last_reachable.is_some_and(|r| r != reachable);
        self.last_reachable = Some(reachable);
        let due = self
            .last_fetch
            .is_none_or(|t| now.duration_since(t) >= ADVISORY_REFRESH_INTERVAL);
        if due || transition {
            self.last_fetch = Some(now);
            true
        } else {
            false
        }
    }
}

/// The drain's non-blocking advisory refresh. A fetch is spawned on the drain's own
/// runtime and only makes progress while the drain is already awaiting (a drain cycle or
/// its idle wait), so a slow relay never delays the cycle, the first-cycle latch or the
/// stop check. One fetch at a time, on the transport's shared client.
pub struct AdvisoryRefresher {
    client: reqwest::Client,
    server_url: String,
    throttle: AdvisoryThrottle,
    in_flight: Option<tokio::task::JoinHandle<Result<Option<String>, String>>>,
}

impl AdvisoryRefresher {
    pub fn new(client: reqwest::Client, server_url: String) -> Self {
        Self {
            client,
            server_url,
            throttle: AdvisoryThrottle::default(),
            in_flight: None,
        }
    }

    /// Hand over a finished fetch, if any, and start the next one when it's due. Never
    /// waits on the network.
    pub fn tick(
        &mut self,
        rt: &tokio::runtime::Runtime,
        now: Instant,
        reachable: bool,
    ) -> Option<Result<Option<String>, String>> {
        let mut done = None;
        if self.in_flight.as_ref().is_some_and(|h| h.is_finished()) {
            if let Some(h) = self.in_flight.take() {
                // Already finished, so this returns at once.
                done = Some(rt.block_on(h).unwrap_or_else(|e| Err(e.to_string())));
            }
        }
        if self.in_flight.is_none() && self.throttle.should_fetch(now, reachable) {
            self.in_flight = Some(rt.spawn(fetch_min_client_version(
                self.client.clone(),
                self.server_url.clone(),
            )));
        }
        done
    }
}

/// The error lane status shows for a cycle. A capability refusal the notice already shows
/// (a held push, a refused pull) is skipped so it isn't repeated as "Connection problem",
/// but the other direction's error is never hidden behind it.
pub fn reportable_error(report: &outbox::DrainReport) -> Option<&yapstack_sync::SyncError> {
    use yapstack_sync::SyncError;
    let push = report.push_error.as_ref().filter(|e| {
        !matches!(
            e,
            SyncError::CapabilityBlocked { .. } | SyncError::CapabilityGateMissing { .. }
        )
    });
    let pull = report
        .pull_error
        .as_ref()
        .filter(|e| !matches!(e, SyncError::UpdateRequired { .. }));
    push.or(pull)
}

/// Fold one drain cycle into the capability notice. A refused pull wins (nothing syncs in
/// until the app updates), then a held push (names the blockers, or says the relay predates
/// the gate), then the nudge when the relay's `requested` level is above this build's. A
/// cycle whose pull returned nothing (e.g. the relay was unreachable) keeps the previous
/// nudge rather than flickering it.
pub fn capability_notice(
    report: &outbox::DrainReport,
    previous: CapabilityNotice,
    own_level: i32,
) -> CapabilityNotice {
    use yapstack_sync::SyncError;
    if matches!(report.pull_error, Some(SyncError::UpdateRequired { .. })) {
        return CapabilityNotice::UpdateRequired;
    }
    match &report.push_error {
        Some(SyncError::CapabilityBlocked { level, blockers }) => {
            return CapabilityNotice::WaitingFor {
                level: *level,
                blockers: blockers.clone(),
            };
        }
        Some(SyncError::CapabilityGateMissing { .. }) => {
            return CapabilityNotice::RelayNeedsUpdate;
        }
        _ => {}
    }
    match report.relay_capability {
        Some(l) if l.requested_sync_capability > own_level => {
            CapabilityNotice::AnotherDeviceNeedsUpdate
        }
        Some(_) => CapabilityNotice::None,
        None => match previous {
            CapabilityNotice::AnotherDeviceNeedsUpdate => previous,
            _ => CapabilityNotice::None,
        },
    }
}

// ----- Audio upload lane status (S2) -----
//
// The audio uploader runs on its OWN thread (independent of the changeset drain — a
// 599 MB upload must never starve changeset sync). This process-global cell is the same
// one-way channel pattern as `DrainProgress`/`DrainHealth`: the uploader publishes its
// latest lane counts each cycle; `build_status_dto` reads them into the status DTO under
// the DISTINCT "audio-upload" label (never merged with changeset health). Never carries
// token material or a plaintext path.

/// Point-in-time audio-upload lane snapshot surfaced to the Sync panel.
#[derive(Debug, Default, Clone, Copy)]
pub struct AudioLaneSnapshot {
    /// Outstanding work across BOTH priorities (pending + sealing + uploading).
    pub outstanding: u64,
    /// Of `outstanding`, the low-priority backfill lane (the D9 historical library walk).
    pub backfill_outstanding: u64,
    /// Entries the uploader marked `failed` (needs attention; app-start + manual retry).
    pub failed: u64,
    /// Recordings whose audio is on neither this device nor the relay. Not in `failed`.
    pub missing: u64,
    /// Cumulative blobs the relay confirms it holds for this device (queue rows in `done`).
    pub uploaded_total: u64,
    /// Whether the idempotent backfill walk has completed on this device (D9).
    pub backfill_complete: bool,
    /// What `failed` counts although it still waits, for whoever publishes next without the
    /// uploader at hand.
    pub stuck: StuckUploads,
}

/// The uploader publishes the whole snapshot each cycle; `reset()` (uploader stopped /
/// signed out) clears it so a poll never shows a stale upload backlog.
pub static AUDIO_LANE: PubCell<AudioLaneSnapshot> = PubCell::new();

/// What ends a pause of the uploader early. Only its own thread has the [`Uploader`].
#[derive(Default)]
pub struct UploadWakes {
    retry: AtomicBool,
    relay_back: AtomicBool,
}

impl UploadWakes {
    pub const fn new() -> Self {
        Self {
            retry: AtomicBool::new(false),
            relay_back: AtomicBool::new(false),
        }
    }

    /// The user asked to try again.
    pub fn retry(&self) {
        self.retry.store(true, Ordering::Release);
    }

    /// Call at each clean sync cycle, with how many failed right before it.
    pub fn clean_cycle(&self, failed_before: u32) {
        if failed_before > 0 {
            self.relay_back.store(true, Ordering::Release);
        }
    }

    /// Tell the uploader what happened since the last call, and whether anything did.
    pub fn apply(&self, uploader: &mut Uploader) -> bool {
        let retry = self.retry.swap(false, Ordering::AcqRel);
        let back = self.relay_back.swap(false, Ordering::AcqRel);
        if retry {
            uploader.retry();
        }
        if back {
            uploader.relay_is_back();
        }
        retry || back
    }
}

pub static UPLOAD_WAKES: UploadWakes = UploadWakes::new();

/// The `DrainHealth` a failed refresh maps to WITHOUT signing out — i.e. for the retryable
/// [`RefreshFailure::Network`] / [`RefreshFailure::Transient`] cases. Returns `None` for a
/// [`RefreshFailure::Rejected`], which is terminal and handled by `expire_session_terminally`
/// instead. Pure — makes the "network ⇒ unreachable, transient ⇒ failing, rejected ⇒ sign
/// out" decision unit-testable.
pub fn retryable_refresh_health(f: &RefreshFailure) -> Option<DrainHealth> {
    match f {
        RefreshFailure::Rejected(_) => None,
        RefreshFailure::Network(m) => Some(DrainHealth::Unreachable(m.clone())),
        RefreshFailure::Transient(m) => Some(DrainHealth::Failing(m.clone())),
    }
}

/// React to a TERMINAL refresh failure (the relay rejected the refresh token, or none exists):
/// wipe the spent credentials from the persisted session (keeping the session record + device
/// identity, T019) and raise [`DrainHealth::AuthExpired`] so the UI lands on the "Session
/// expired — sign in again" surface (T023/R2) — never a retry loop, never a generic error.
///
/// We deliberately DO NOT call `clear_session` (which would drop the whole session and degrade
/// the UI to the neutral "disconnected/off" state, NOT the AuthExpired surface the requirement
/// names): instead we keep the record and null only the tokens. Order matters — the store
/// write happens first, then the `DRAIN_HEALTH` publish. Returns whether AuthExpired newly
/// transitioned (for one-shot logging). NEVER logs tokens.
pub fn expire_session_terminally(store: &impl SessionStore) -> bool {
    // Only the tokens, in the sign-in as it is saved. Memory can be behind it after a save that
    // failed halfway, and would put an old vault key back (CRYPTO_SPEC §16.9).
    let ended = update_session(store, |s| *s = invalidate_session_credentials(s.clone()));
    if let Err(e) = ended {
        tracing::warn!("sync drain: could not persist expired-session state: {e}");
    }
    DRAIN_HEALTH.set_if_changed(DrainHealth::AuthExpired)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{
        store_session,
        tests::{empty_cache, Flaky},
    };
    use crate::test_support::{sample_session, SESSION_SLOT};

    #[test]
    fn a_capability_hold_never_hides_the_other_directions_error() {
        use yapstack_sync::SyncError;
        let blocked = || SyncError::CapabilityBlocked {
            level: 1,
            blockers: vec![],
        };
        let update = || SyncError::UpdateRequired {
            level: 1,
            required: 2,
            requested: 2,
        };
        // Push held by the capability gate, pull failing for an unrelated reason: the pull
        // error is what lane status must show.
        let r = outbox::DrainReport {
            push_error: Some(blocked()),
            pull_error: Some(SyncError::Transport("HTTP 403 forbidden".into())),
            ..Default::default()
        };
        assert_eq!(
            reportable_error(&r).unwrap().to_string(),
            "transport error: HTTP 403 forbidden"
        );
        // Pull refused for an update, push hitting a quota: the push error still shows.
        let r = outbox::DrainReport {
            push_error: Some(SyncError::Transport("quota exceeded".into())),
            pull_error: Some(update()),
            ..Default::default()
        };
        assert_eq!(
            reportable_error(&r).unwrap().to_string(),
            "transport error: quota exceeded"
        );
        // Only capability errors: nothing generic to show; the notice covers both.
        let r = outbox::DrainReport {
            push_error: Some(blocked()),
            pull_error: Some(update()),
            ..Default::default()
        };
        assert!(reportable_error(&r).is_none());
    }

    #[test]
    fn advisory_refresh_is_throttled_across_a_burst_of_wakes() {
        let t0 = Instant::now();
        let mut throttle = AdvisoryThrottle::default();
        assert!(throttle.should_fetch(t0, true), "the first cycle fetches");
        // A burst of SSE wakes and local-write kicks: no further fetch.
        for i in 1..200u64 {
            assert!(
                !throttle.should_fetch(t0 + Duration::from_millis(i * 50), true),
                "wake {i} must not refetch"
            );
        }
        // Losing and regaining the relay is a transition: refetch once on each.
        assert!(throttle.should_fetch(t0 + Duration::from_secs(20), false));
        assert!(!throttle.should_fetch(t0 + Duration::from_secs(25), false));
        assert!(
            throttle.should_fetch(t0 + Duration::from_secs(30), true),
            "reconnect"
        );
        assert!(!throttle.should_fetch(t0 + Duration::from_secs(35), true));
        // Otherwise at most every ADVISORY_REFRESH_INTERVAL.
        assert!(!throttle.should_fetch(t0 + ADVISORY_REFRESH_INTERVAL, true));
        assert!(throttle.should_fetch(
            t0 + Duration::from_secs(30) + ADVISORY_REFRESH_INTERVAL,
            true
        ));
    }

    #[test]
    fn a_slow_relay_never_blocks_the_drain_cycle() {
        // A relay that accepts the connection and never answers. Starting the refresh must
        // return at once (the fetch runs on the drain runtime only while the drain is already
        // waiting), so the first-cycle latch and the stop check are never delayed by it.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hold = std::thread::spawn(move || {
            let conn = listener.accept();
            std::thread::sleep(Duration::from_millis(500));
            drop(conn);
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut refresher =
            AdvisoryRefresher::new(reqwest::Client::new(), format!("http://{addr}"));
        let t = Instant::now();
        assert!(
            refresher.tick(&rt, Instant::now(), true).is_none(),
            "nothing finished yet"
        );
        assert!(
            t.elapsed() < Duration::from_millis(100),
            "starting the refresh must not wait on the relay ({:?})",
            t.elapsed()
        );
        // Still in flight: the next cycle neither waits nor starts a second fetch.
        let t = Instant::now();
        assert!(refresher.tick(&rt, Instant::now(), true).is_none());
        assert!(t.elapsed() < Duration::from_millis(100));
        // Once the drain's idle wait drives the runtime, the fetch resolves (here as an error,
        // the relay hung up) and the next tick hands it over.
        rt.block_on(async { tokio::time::sleep(Duration::from_millis(800)).await });
        assert!(matches!(
            refresher.tick(&rt, Instant::now(), true),
            Some(Err(_))
        ));
        hold.join().unwrap();
    }

    #[test]
    fn a_cleared_advisory_minimum_stays_cleared_across_a_restart() {
        let dir = std::env::temp_dir().join(format!("ys-adv-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("meta.db");
        let ws = Uuid::from_u128(5);
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            let mut last = None;
            apply_min_client_version(&conn, ws, &mut last, Ok(Some("1.0.0-alpha.12".into())));
            assert_eq!(last.as_deref(), Some("1.0.0-alpha.12"));
            // The relay stops publishing a minimum: cleared in memory AND on disk.
            apply_min_client_version(&conn, ws, &mut last, Ok(None));
            assert_eq!(last, None);
            // A failed fetch changes nothing.
            apply_min_client_version(&conn, ws, &mut last, Err("down".into()));
            assert_eq!(last, None);
        }
        let conn = rusqlite::Connection::open(&path).unwrap();
        assert_eq!(
            yapstack_sync::state::relay_min_client_version(&conn, ws).unwrap(),
            None,
            "the clear survives a restart"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persisted_levels_seed_the_nudge_at_drain_start() {
        use yapstack_common::sync::SyncCapabilityLevels;
        let l = |requested| SyncCapabilityLevels {
            required_sync_capability: 0,
            requested_sync_capability: requested,
        };
        assert_eq!(seeded_capability_notice(None, 1), CapabilityNotice::None);
        assert_eq!(
            seeded_capability_notice(Some(l(1)), 1),
            CapabilityNotice::None
        );
        assert_eq!(
            seeded_capability_notice(Some(l(2)), 1),
            CapabilityNotice::AnotherDeviceNeedsUpdate
        );
    }

    #[test]
    fn capability_notice_ranks_refusal_then_held_push_then_nudge() {
        use yapstack_common::sync::{CapabilityBlocker, SyncCapabilityLevels};
        use yapstack_sync::SyncError;
        let levels = |required, requested| {
            Some(SyncCapabilityLevels {
                required_sync_capability: required,
                requested_sync_capability: requested,
            })
        };
        let blocker = CapabilityBlocker {
            client_id: Uuid::from_u128(9),
            label: "old laptop".into(),
            platform: "windows".into(),
            sync_capability: 0,
            capability_seen_at: "2026-10-30T00:00:00+00:00".into(),
        };

        // A refused pull wins over everything.
        let r = outbox::DrainReport {
            pull_error: Some(SyncError::UpdateRequired {
                level: 1,
                required: 2,
                requested: 2,
            }),
            push_error: Some(SyncError::CapabilityBlocked {
                level: 2,
                blockers: vec![blocker.clone()],
            }),
            ..Default::default()
        };
        assert_eq!(
            capability_notice(&r, CapabilityNotice::None, 1),
            CapabilityNotice::UpdateRequired
        );

        // A held push names its blockers; pull still ran.
        let r = outbox::DrainReport {
            push_error: Some(SyncError::CapabilityBlocked {
                level: 2,
                blockers: vec![blocker.clone()],
            }),
            relay_capability: levels(1, 2),
            ..Default::default()
        };
        assert_eq!(
            capability_notice(&r, CapabilityNotice::None, 1),
            CapabilityNotice::WaitingFor {
                level: 2,
                blockers: vec![blocker]
            }
        );

        // Below `requested`: the nudge. It survives a cycle whose pull returned nothing,
        // and clears once the relay reports nothing above this build.
        let r = outbox::DrainReport {
            relay_capability: levels(0, 2),
            ..Default::default()
        };
        let nudge = capability_notice(&r, CapabilityNotice::None, 1);
        assert_eq!(nudge, CapabilityNotice::AnotherDeviceNeedsUpdate);
        let silent = outbox::DrainReport::default();
        assert_eq!(capability_notice(&silent, nudge.clone(), 1), nudge);
        let r = outbox::DrainReport {
            relay_capability: levels(1, 1),
            ..Default::default()
        };
        assert_eq!(capability_notice(&r, nudge, 1), CapabilityNotice::None);
    }

    #[test]
    fn requested_capability_resets_are_applied_once() {
        use yapstack_sync::state::{self, RaiseRefusal, RefusedRaise};
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let now = 1_000_000;
        let blocked = RefusedRaise {
            level: 1,
            refusal: RaiseRefusal::Blocked(vec![]),
        };
        let held = |conn: &rusqlite::Connection| state::raise_backoff(conn, now + 1).unwrap();
        // A local instance, so no other test can touch these flags.
        let resets = CapabilityResets::new();

        state::record_refused_raise(&conn, &blocked, now).unwrap();
        resets.apply(&conn);
        assert!(
            held(&conn).is_some(),
            "nothing requested: the backoff stands"
        );
        resets.request_raise_backoff_reset();
        resets.apply(&conn);
        assert!(held(&conn).is_none());
        state::record_refused_raise(&conn, &blocked, now).unwrap();
        resets.apply(&conn);
        assert!(held(&conn).is_some(), "a reset is taken once");
    }

    #[test]
    fn the_roster_clears_a_hold_once_every_blocker_updated_or_left() {
        use yapstack_common::auth::DeviceInfo;
        let blocker = |n: u128| yapstack_common::sync::CapabilityBlocker {
            client_id: Uuid::from_u128(n),
            label: "old".into(),
            platform: "windows".into(),
            sync_capability: 0,
            capability_seen_at: "2026-10-30T00:00:00+00:00".into(),
        };
        let device = |n: u128, status: &str, level: i32| DeviceInfo {
            client_id: Uuid::from_u128(n),
            ed25519_pub: String::new(),
            label: String::new(),
            platform: String::new(),
            status: status.into(),
            added_at: String::new(),
            sync_capability: level,
            capability_seen_at: None,
            declined: false,
            request_id: None,
        };
        let notice = CapabilityNotice::WaitingFor {
            level: 1,
            blockers: vec![blocker(1), blocker(2), blocker(3)],
        };
        let still_blocked = [
            device(1, "active", 1),
            device(2, "revoked", 0),
            device(3, "active", 0),
        ];
        assert!(!roster_clears_capability_blockers(&notice, &still_blocked));
        let cleared = [device(1, "active", 1), device(2, "revoked", 0)];
        assert!(
            roster_clears_capability_blockers(&notice, &cleared),
            "updated, revoked or gone"
        );
        assert!(!roster_clears_capability_blockers(
            &CapabilityNotice::RelayNeedsUpdate,
            &cleared
        ));
    }

    #[test]
    fn fail_surface_threshold_gates_a_single_blip_but_surfaces_a_run() {
        // F2 contract: one failed cycle stays QUIET (a transient blip self-heals); the
        // SECOND consecutive failure (== DRAIN_FAIL_SURFACE_THRESHOLD) surfaces; a later
        // clean cycle CLEARS the run so the next single blip is quiet again.
        assert_eq!(DRAIN_FAIL_SURFACE_THRESHOLD, 2, "test assumes threshold 2");
        let mut n: u32 = 0;

        // 1st failure — below threshold, quiet.
        assert_eq!(fail_surface_step(&mut n, true), FailSurface::Quiet);
        assert_eq!(n, 1);
        // 2nd consecutive failure — reaches threshold, surface the verbatim error.
        assert_eq!(fail_surface_step(&mut n, true), FailSurface::Surface);
        assert_eq!(n, 2);
        // 3rd consecutive failure — stays surfaced (still at/over threshold).
        assert_eq!(fail_surface_step(&mut n, true), FailSurface::Surface);
        assert_eq!(n, 3);
        // A clean cycle clears the run.
        assert_eq!(fail_surface_step(&mut n, false), FailSurface::Clear);
        assert_eq!(n, 0);
        // A single blip after recovery is quiet again (no flap).
        assert_eq!(fail_surface_step(&mut n, true), FailSurface::Quiet);
        assert_eq!(n, 1);
    }

    #[test]
    fn refresh_failure_maps_to_the_right_drain_health() {
        // R3 decision: rejected ⇒ terminal (None here → the expire/AuthExpired path); a network
        // failure ⇒ amber "unreachable"; any other transient ⇒ "failing". Network/transient
        // NEVER sign out.
        assert!(
            retryable_refresh_health(&RefreshFailure::Rejected("x".into())).is_none(),
            "a rejected refresh is terminal, not retried"
        );
        assert!(matches!(
            retryable_refresh_health(&RefreshFailure::Network("x".into())),
            Some(DrainHealth::Unreachable(_))
        ));
        assert!(matches!(
            retryable_refresh_health(&RefreshFailure::Transient("x".into())),
            Some(DrainHealth::Failing(_))
        ));
    }

    /// Sign-out and turning sync off clear the published relay levels, so the feature gate
    /// never runs on a stopped drain's (or another workspace's) floor.
    #[test]
    fn resetting_lane_state_clears_the_relay_capability() {
        let _slot = SESSION_SLOT.blocking_lock();
        RELAY_CAPABILITY.set(Some(yapstack_common::sync::SyncCapabilityLevels {
            required_sync_capability: 1,
            requested_sync_capability: 2,
        }));
        reset_published_lane_state(None);
        assert_eq!(RELAY_CAPABILITY.get(), None);
    }

    /// A stopped or restarted drain never leaves behind what the last one said.
    #[test]
    fn resetting_lane_state_clears_everything_a_lane_published() {
        let _slot = SESSION_SLOT.blocking_lock();
        DRAIN_HEALTH.set(DrainHealth::Failing("the relay said no".into()));
        DRAIN_PROGRESS.set(DrainProgress {
            pending_entries: 3,
            ..Default::default()
        });
        CAPABILITY_NOTICE.set(CapabilityNotice::UpdateRequired);
        VERSION_ADVISORY.set(Some(VersionAdvisory {
            min_client_version: "9.0.0".into(),
            raw: "update".into(),
        }));
        AUDIO_LANE.set(AudioLaneSnapshot {
            outstanding: 2,
            ..Default::default()
        });
        REMOVED.set(true);

        reset_published_lane_state(None);

        assert_eq!(DRAIN_HEALTH.get(), DrainHealth::Ok);
        assert_eq!(DRAIN_PROGRESS.get(), DrainProgress::default());
        assert_eq!(CAPABILITY_NOTICE.get(), CapabilityNotice::None);
        assert_eq!(VERSION_ADVISORY.get(), None);
        assert_eq!(AUDIO_LANE.get().outstanding, 0);
        assert!(!REMOVED.get());
    }

    /// The person is asked to sign in again, the account is still named, and its tokens are gone.
    #[test]
    fn an_expired_sign_in_says_to_sign_in_again() {
        let _slot = SESSION_SLOT.blocking_lock();
        let _turn = empty_cache();
        let store = Flaky::default();
        let session = sample_session();
        store_session(&store, &session).unwrap();
        DRAIN_HEALTH.set(DrainHealth::Ok);

        let first = expire_session_terminally(&store);
        let health = DRAIN_HEALTH.get();
        let again = expire_session_terminally(&store);
        DRAIN_HEALTH.reset();

        assert_eq!(health, DrainHealth::AuthExpired);
        assert!(first && !again, "only the first one is news");
        let kept = store.load_session_from_store().unwrap().unwrap();
        assert_eq!(kept.email, session.email);
        assert!(kept.bearer.is_empty() && kept.refresh_token.is_none());
    }
}
