//! Always-on device-change broker.
//!
//! Owns the receiving end of the audio crate's runtime-agnostic
//! [`DeviceEventSink`]. Lives in the Tauri layer (not the audio crate)
//! because it needs `tokio` and an [`AppHandle`] to emit events to the
//! frontend — the audio crate is intentionally synchronous and
//! runtime-agnostic.
//!
//! Spawned once during Tauri `setup()` and runs for the app's lifetime.
//! Reacts to:
//!
//! * `kAudioHardwarePropertyDevices` (hardware add/remove) →
//!   re-enumerate, emit `devices-changed`.
//! * Default-input / default-output / default-system-output changes →
//!   re-enumerate (so `is_default` flags refresh) and emit
//!   `devices-changed`. Per-kind events are not surfaced — the
//!   re-emitted device list is the single FE-facing signal.
//!
//! Events arriving in a 250 ms window are coalesced — a bluetooth
//! handshake typically fires `Devices`, then `DefaultOutput`, then
//! sometimes `DefaultSystemOutput` in rapid succession; the broker
//! emits one consolidated set of FE events at the trailing edge and
//! dispatches at most one restart per Source per debounce window.
//!
//! A direct restart that fails is tried again after each of
//! [`RETRY_PAUSES`]: right after undocking, the OS can refuse a new stream
//! for a moment. Pending retries live in the broker's own loop, so a newer
//! default-device change simply replaces them and no lock is held during a
//! pause. They end when a live session starts: it owns the streams then.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tracing::{debug, info, warn};
use yapstack_audio::device::DeviceLiveness;
use yapstack_audio::manager::RestartTarget;
use yapstack_audio::system::device_watcher::{DeviceEvent, DeviceEventSink};
use yapstack_audio::{AudioError, AudioManager};
use yapstack_common::types::AudioDeviceInfo;

use crate::commands::audio::AudioDeviceInfoDto;
use crate::commands::audio::{
    mic_unavailable_words, AudioManagerState, SYSTEM_AUDIO_STOPPED_WORDS,
};
use crate::commands::live_transcription::{
    source_display_name, AudioSourceLabel, LiveSessionPresent, RestartIntent, RestartIntentInbox,
    StreamHealthEvent,
};

/// Coalescing window for bursty Core Audio listener events. 250 ms is
/// short enough that the FE sees device changes almost instantly and
/// long enough to absorb the typical bluetooth-handshake event burst
/// (Devices → DefaultOutput → DefaultSystemOutput within ~50 ms).
const DEBOUNCE_MS: u64 = 250;

/// Pauses before trying a failed direct restart again. After the last one
/// the broker gives up until the next default-device change.
const RETRY_PAUSES: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_millis(1500),
    Duration::from_secs(4),
];

/// What the broker asks of the OS and tells the window. Tests replace both.
trait Surroundings: Send + Sync {
    /// The current default input (Mic) or output (System).
    fn default_device(&self, source: AudioSourceLabel) -> Option<AudioDeviceInfo>;
    /// Whether the device with this bare (no cpal prefix) ID is usable.
    fn liveness(&self, bare_id: &str) -> DeviceLiveness;
    fn devices_changed(&self);
    fn stream_health(&self, event: StreamHealthEvent);
}

impl Surroundings for AppHandle {
    fn default_device(&self, source: AudioSourceLabel) -> Option<AudioDeviceInfo> {
        match source {
            AudioSourceLabel::Mic => yapstack_audio::device::default_input_device(),
            AudioSourceLabel::System => yapstack_audio::device::default_output_device(),
        }
        .ok()
    }

    fn liveness(&self, bare_id: &str) -> DeviceLiveness {
        yapstack_audio::device::device_liveness(bare_id)
    }

    fn devices_changed(&self) {
        emit_devices_changed(self);
    }

    fn stream_health(&self, event: StreamHealthEvent) {
        let _ = self.emit("stream-health", event);
    }
}

/// Spawn the device-change broker on the Tauri async runtime. Returns
/// immediately; the broker runs until the shutdown signal flips to
/// `true` or the audio manager drops its watchers.
pub fn spawn(
    app_handle: AppHandle,
    audio_state: AudioManagerState,
    restart_intent_inbox: RestartIntentInbox,
    live_session_present: LiveSessionPresent,
    shutdown_rx: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        let (tx, rx) = mpsc::unbounded_channel::<DeviceEvent>();

        // Build the sink. The closure runs on the Core Audio listener
        // thread; it must not block or .await, so it only forwards into
        // the unbounded channel and returns.
        let sink: DeviceEventSink = Arc::new(move |event| {
            let _ = tx.send(event);
        });
        audio_state.lock().await.subscribe_device_events(Some(sink));

        info!("device broker: started");
        Broker {
            surroundings: app_handle,
            audio_state,
            inbox: restart_intent_inbox,
            live_session_present,
            mic_retry: None,
            system_retry: None,
        }
        .run(rx, shutdown_rx)
        .await;
    });
}

/// A failed direct restart waiting to be tried again.
#[derive(Debug, Clone, Copy)]
struct Retry {
    /// 1 for the first retry.
    number: usize,
    at: Instant,
}

struct Broker<S> {
    surroundings: S,
    audio_state: AudioManagerState,
    inbox: RestartIntentInbox,
    live_session_present: LiveSessionPresent,
    mic_retry: Option<Retry>,
    system_retry: Option<Retry>,
}

impl<S: Surroundings> Broker<S> {
    async fn run(
        mut self,
        mut rx: mpsc::UnboundedReceiver<DeviceEvent>,
        mut shutdown_rx: watch::Receiver<bool>,
    ) {
        loop {
            let next_retry = [self.mic_retry, self.system_retry]
                .into_iter()
                .flatten()
                .map(|r| r.at)
                .min();
            tokio::select! {
                maybe_event = rx.recv() => match maybe_event {
                    Some(first_event) => {
                        debug!("device broker: listener fired ({:?}), opening debounce window", first_event);
                        let mut state = CollapsedEvents::default();
                        state.merge(first_event);

                        // Drain any events that arrive within the
                        // debounce window before deciding what to emit.
                        let deadline = Instant::now() + Duration::from_millis(DEBOUNCE_MS);
                        loop {
                            match tokio::time::timeout_at(deadline, rx.recv()).await {
                                Ok(Some(next)) => state.merge(next),
                                Ok(None) => {
                                    // Sink dropped — handled by the outer
                                    // loop; flush what we have first.
                                    debug!("device broker: channel closed mid-debounce");
                                    break;
                                }
                                Err(_) => break, // window elapsed
                            }
                        }

                        info!(
                            "device broker: debounce flush — \
                             device_list={}, default_input={}, default_output={}, default_system_output={}",
                            state.device_list,
                            state.default_input,
                            state.default_output,
                            state.default_system_output,
                        );
                        self.flush(state).await;
                    }
                    None => {
                        info!("device broker: sink detached, exiting");
                        break;
                    }
                },
                _ = tokio::time::sleep_until(next_retry.unwrap_or_else(Instant::now)),
                    if next_retry.is_some() => self.run_due_retries().await,
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        self.audio_state.lock().await.subscribe_device_events(None);
                        info!("device broker: shutdown signal received, exiting");
                        break;
                    }
                }
            }
        }
    }

    async fn flush(&mut self, state: CollapsedEvents) {
        // FE event emission. Re-enumerate the device list whenever any
        // kind fired, not only on `DeviceListChanged`: a default-only
        // change updates `is_default` flags on the existing dtos, and we
        // need the FE store to see the new flags. (Cheap on macOS: a
        // single Core Audio enumeration round-trip.) Per-kind events are
        // intentionally not surfaced — there's no FE consumer and the
        // re-emitted device list carries everything the UI needs.
        let any_default_changed =
            state.default_input || state.default_output || state.default_system_output;
        if state.device_list || any_default_changed {
            self.surroundings.devices_changed();
        }

        // Restart dispatch — Output and SystemOutput coalesce into one
        // System restart. Each dispatch is `IsAlive`-gated to absorb the
        // AirPods/Bluetooth revert window. A bare `DeviceListChanged` must
        // not restart anything, not even a stream that is down: opening the
        // loopback can change the device list itself, so a failing restart
        // could keep triggering the next one.
        if state.default_input {
            self.restart_or_plan_retry(AudioSourceLabel::Mic, 0).await;
        }
        if state.default_output || state.default_system_output {
            self.restart_or_plan_retry(AudioSourceLabel::System, 0)
                .await;
        }
    }

    async fn run_due_retries(&mut self) {
        let now = Instant::now();
        for (source, retry) in [
            (AudioSourceLabel::Mic, self.mic_retry),
            (AudioSourceLabel::System, self.system_retry),
        ] {
            if let Some(retry) = retry.filter(|r| r.at <= now) {
                self.restart_or_plan_retry(source, retry.number).await;
            }
        }
    }

    /// Restarts `source` for a device change (`retry` 0) or as the given
    /// retry. Whatever was pending for it is replaced: by the next retry if
    /// this one failed, else by nothing.
    async fn restart_or_plan_retry(&mut self, source: AudioSourceLabel, retry: usize) {
        let result = self.restart(source, retry > 0).await;
        let next = match result {
            Ok(()) => None,
            Err(e) => {
                warn!(
                    "device broker: direct {:?} restart failed (try {}/{}): {}",
                    source,
                    retry + 1,
                    RETRY_PAUSES.len() + 1,
                    e
                );
                let pause = RETRY_PAUSES.get(retry);
                if pause.is_none() {
                    self.report_failure(source, &e).await;
                }
                pause.map(|pause| Retry {
                    number: retry + 1,
                    at: Instant::now() + *pause,
                })
            }
        };
        match source {
            AudioSourceLabel::Mic => self.mic_retry = next,
            AudioSourceLabel::System => self.system_retry = next,
        }
    }

    async fn report_failure(&self, source: AudioSourceLabel, error: &AudioError) {
        let status = self.audio_state.lock().await.status();
        let message = match source {
            AudioSourceLabel::Mic if status.system_audio_active => mic_unavailable_words(None),
            AudioSourceLabel::System if status.mic_active => SYSTEM_AUDIO_STOPPED_WORDS.to_string(),
            _ => {
                let tries = RETRY_PAUSES.len() + 1;
                let name = source_display_name(&source);
                format!("{name} stream restart failed: {error} (attempt {tries}/{tries})")
            }
        };
        // Not "restart_abandoned": the next device change tries again.
        self.surroundings.stream_health(StreamHealthEvent {
            source,
            status: "restart_failed".into(),
            message,
            bound_device_name: None,
        });
    }

    /// Resolves the current default device, gates on its liveness (one
    /// re-check at +250 ms if it isn't alive yet), then routes the restart
    /// through the live-transcription inbox if a session is running, or
    /// restarts the stream directly if the person has capture on. `Err` only
    /// when a direct restart failed.
    ///
    /// A retry only revives a stream that is still down, and leaves it to
    /// the session if one started meanwhile.
    async fn restart(&self, source: AudioSourceLabel, is_retry: bool) -> Result<(), AudioError> {
        // Snapshot bound state under the lock; release before doing any
        // sleep/gate work so we don't block other async actors.
        let (bound, explicit_mic, running) = {
            let manager = self.audio_state.lock().await;
            let bound = match source {
                AudioSourceLabel::Mic => manager.mic_device_id(),
                AudioSourceLabel::System => manager.system_audio_bound_device(),
            };
            (
                bound.map(str::to_string),
                matches!(source, AudioSourceLabel::Mic) && !manager.mic_bound_is_default(),
                is_running(&manager, source),
            )
        };

        let mut target = RestartTarget::FollowDefault;
        if explicit_mic {
            // Explicit pick — strict policy. Honor the pick *only* when we
            // can confirm Alive. `Absent` (genuinely unplugged), `Dead`, and
            // `Unknown` (couldn't tell) all fall through to failover, since
            // it is safer to bind to the new default than to silently keep
            // a stale binding when an explicit pick may have disappeared.
            // See `DeviceLiveness` docs in the audio crate for the policy
            // split between this call site and `alive_gate`.
            let liveness = bound
                .as_deref()
                .map(strip_cpal_prefix)
                .map(|id| self.surroundings.liveness(id))
                .unwrap_or(DeviceLiveness::Unknown);
            if liveness == DeviceLiveness::Alive {
                if running || self.live_session_present.load(Ordering::Acquire) {
                    info!(
                        "device broker: explicit Mic ({:?}) still alive — ignoring DefaultInputChanged",
                        bound
                    );
                    return Ok(());
                }
                target = RestartTarget::PreserveBinding;
            } else {
                info!(
                    "device broker: explicit Mic ({:?}) liveness={:?} — falling over to system default",
                    bound, liveness
                );
            }
        }

        let default = self.surroundings.default_device(source);
        self.alive_gate(default.as_ref().and_then(|d| d.id.as_deref()))
            .await;

        let sent = !is_retry
            && try_send_intent(
                &self.inbox,
                match source {
                    AudioSourceLabel::Mic => RestartIntent::Mic,
                    AudioSourceLabel::System => RestartIntent::System,
                },
            );
        // Decided and done under one lock, so a stop that came in during a
        // pause or the gate above always wins.
        let mut manager = self.audio_state.lock().await;
        match decide_routing(
            sent,
            self.live_session_present.load(Ordering::Acquire),
            is_wanted(&manager, source),
        ) {
            RoutingDecision::SentThroughInbox => {
                info!(
                    "device broker: routing {:?} failover to live loop (from={:?} → to={:?})",
                    source,
                    bound,
                    default.map(|d| d.name)
                );
                return Ok(());
            }
            RoutingDecision::SkipLiveSession => {
                debug!(
                    "device broker: a live session owns the audio — skipping direct {:?} restart",
                    source
                );
                return Ok(());
            }
            RoutingDecision::SkipNotWanted => {
                debug!(
                    "device broker: no live loop and {:?} capture is off — skipping restart",
                    source
                );
                return Ok(());
            }
            RoutingDecision::DirectRestart => {}
        }
        if is_retry && is_running(&manager, source) {
            return Ok(());
        }

        let report = match source {
            AudioSourceLabel::Mic => manager.restart_mic(target),
            AudioSourceLabel::System => manager.restart_system_audio(),
        }?;
        if report.same_device {
            warn!(
                "device broker: direct {:?} restart re-bound to the same device ({:?}) — \
                 OS may still be settling; retry on next event",
                source, report.new_device_id
            );
        } else {
            info!(
                "device broker: direct {:?} restart succeeded ({:?}, bound={:?})",
                source, report.outcome, report.bound_device_name
            );
        }
        Ok(())
    }

    /// Bluetooth/AirPods absorbs the default-device change before the route
    /// is fully alive. Lenient policy: `Alive` and `Unknown` (couldn't tell)
    /// proceed immediately — a genuine "couldn't tell" must not stall a
    /// restart that the actual cpal `start` will validate anyway. `Dead` and
    /// `Absent` get one more debounce window to settle, then fall through;
    /// a restart that fails after that is retried.
    async fn alive_gate(&self, id: Option<&str>) {
        let Some(id) = id else {
            return;
        };
        let bare = strip_cpal_prefix(id);
        match self.surroundings.liveness(bare) {
            DeviceLiveness::Alive | DeviceLiveness::Unknown => return,
            DeviceLiveness::Dead | DeviceLiveness::Absent => {}
        }
        debug!(
            "device broker: target {} not yet alive — waiting {}ms before restart",
            bare, DEBOUNCE_MS
        );
        tokio::time::sleep(Duration::from_millis(DEBOUNCE_MS)).await;
    }
}

fn is_running(manager: &AudioManager, source: AudioSourceLabel) -> bool {
    let status = manager.status();
    match source {
        AudioSourceLabel::Mic => status.mic_active,
        AudioSourceLabel::System => status.system_audio_active,
    }
}

fn is_wanted(manager: &AudioManager, source: AudioSourceLabel) -> bool {
    match source {
        AudioSourceLabel::Mic => manager.mic_wanted(),
        AudioSourceLabel::System => manager.system_audio_wanted(),
    }
}

/// Tracks which kinds of events fired during a debounce window. Booleans
/// rather than counts because emitting the same FE event twice for the
/// same window adds no signal — the FE re-reads OS state on receipt.
#[derive(Default, Debug)]
struct CollapsedEvents {
    device_list: bool,
    default_input: bool,
    default_output: bool,
    default_system_output: bool,
}

impl CollapsedEvents {
    fn merge(&mut self, event: DeviceEvent) {
        match event {
            DeviceEvent::DeviceListChanged => self.device_list = true,
            DeviceEvent::DefaultInputChanged => self.default_input = true,
            DeviceEvent::DefaultOutputChanged => self.default_output = true,
            DeviceEvent::DefaultSystemOutputChanged => self.default_system_output = true,
        }
    }
}

/// Outcome of `decide_routing` — the four mutually exclusive choices
/// the broker can make once it has tried the live-loop inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoutingDecision {
    /// Intent was queued through the inbox; the live loop will handle it.
    SentThroughInbox,
    /// Nothing was queued but a live session is there: mid-stop, where a
    /// direct restart would race the loop's snapshotted final-flush
    /// positions, or started since a retry was planned, where its start has
    /// already tried to bring the stream back.
    SkipLiveSession,
    /// No live session, and the person doesn't have this capture on.
    SkipNotWanted,
    /// No live session, and capture is wanted, whether its stream runs or
    /// an earlier restart left it down. Direct restart
    /// via `AudioManager::restart_*` is safe.
    DirectRestart,
}

/// Pure routing decision used by `Broker::restart`. Extracted so the
/// four-way branching is unit-testable without a real `AudioManager`.
fn decide_routing(
    intent_sent: bool,
    live_session_present: bool,
    capture_wanted: bool,
) -> RoutingDecision {
    if intent_sent {
        return RoutingDecision::SentThroughInbox;
    }
    if live_session_present {
        // See `LiveSessionPresent` docs: stop_live_transcription clears
        // the inbox before the loop's final flush, so an empty inbox
        // with the flag still set means we're inside the teardown
        // window and a direct restart would replace the ring buffer
        // mid-finalize.
        return RoutingDecision::SkipLiveSession;
    }
    if !capture_wanted {
        return RoutingDecision::SkipNotWanted;
    }
    RoutingDecision::DirectRestart
}

/// Best-effort send into the live-loop's restart-intent inbox. Returns
/// `true` if a sender was present and the send queued; `false` if no
/// session is running or the receiver has been dropped (caller routes
/// the decision through `decide_routing`).
fn try_send_intent(inbox: &RestartIntentInbox, intent: RestartIntent) -> bool {
    let guard = match inbox.lock() {
        Ok(g) => g,
        Err(poisoned) => {
            warn!("device broker: restart-intent inbox poisoned — recovering");
            poisoned.into_inner()
        }
    };
    match guard.as_ref() {
        Some(sender) => sender.send(intent).is_ok(),
        None => false,
    }
}

/// Strip cpal's `DeviceId` host prefix (`"coreaudio:"` on macOS,
/// `"wasapi:"` on Windows) so the bare device identifier — a
/// `kAudioDevicePropertyDeviceUID` string or a WASAPI endpoint ID — can
/// be passed to `yapstack_audio::device::device_liveness`. cpal's
/// `HostId::Display` lowercases the host name (see
/// `cpal/src/platform/mod.rs`), so the real prefixes are lowercase; the
/// CamelCase arms are belt-and-braces in case cpal ever changes the
/// formatter.
fn strip_cpal_prefix(uid: &str) -> &str {
    for prefix in ["coreaudio:", "CoreAudio:", "wasapi:", "WASAPI:"] {
        if let Some(rest) = uid.strip_prefix(prefix) {
            return rest;
        }
    }
    uid
}

fn emit_devices_changed(app_handle: &AppHandle) {
    let inputs = match yapstack_audio::device::list_input_devices() {
        Ok(v) => v,
        Err(e) => {
            warn!("device broker: list_input_devices failed: {}", e);
            return;
        }
    };
    let outputs = match yapstack_audio::device::list_output_devices() {
        Ok(v) => v,
        Err(e) => {
            warn!("device broker: list_output_devices failed: {}", e);
            return;
        }
    };
    let input_summary: Vec<String> = inputs
        .iter()
        .map(|d| format!("{}{}", d.name, if d.is_default { " (default)" } else { "" }))
        .collect();
    let output_summary: Vec<String> = outputs
        .iter()
        .map(|d| format!("{}{}", d.name, if d.is_default { " (default)" } else { "" }))
        .collect();
    info!(
        "device broker: devices-changed — inputs=[{}], outputs=[{}]",
        input_summary.join(", "),
        output_summary.join(", ")
    );
    let mut all = inputs;
    all.extend(outputs);
    let payload: Vec<AudioDeviceInfoDto> = all.into_iter().map(AudioDeviceInfoDto::from).collect();
    if let Err(e) = app_handle.emit("devices-changed", payload) {
        warn!("device broker: emit devices-changed failed: {}", e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    #[test]
    fn collapsed_events_default_all_false() {
        let s = CollapsedEvents::default();
        assert!(!s.device_list);
        assert!(!s.default_input);
        assert!(!s.default_output);
        assert!(!s.default_system_output);
    }

    #[test]
    fn collapsed_events_merge_sets_each_kind() {
        let mut s = CollapsedEvents::default();
        s.merge(DeviceEvent::DeviceListChanged);
        s.merge(DeviceEvent::DefaultInputChanged);
        s.merge(DeviceEvent::DefaultOutputChanged);
        s.merge(DeviceEvent::DefaultSystemOutputChanged);
        assert!(s.device_list);
        assert!(s.default_input);
        assert!(s.default_output);
        assert!(s.default_system_output);
    }

    #[test]
    fn collapsed_events_merge_is_idempotent_per_kind() {
        // Repeated events of the same kind during the debounce window
        // collapse to a single emit pass.
        let mut s = CollapsedEvents::default();
        s.merge(DeviceEvent::DefaultInputChanged);
        s.merge(DeviceEvent::DefaultInputChanged);
        s.merge(DeviceEvent::DefaultInputChanged);
        assert!(s.default_input);
        assert!(!s.default_output);
        assert!(!s.default_system_output);
        assert!(!s.device_list);
    }

    #[test]
    fn collapsed_events_merge_preserves_independent_kinds() {
        let mut s = CollapsedEvents::default();
        s.merge(DeviceEvent::DefaultOutputChanged);
        s.merge(DeviceEvent::DeviceListChanged);
        // Output and DeviceList both fired; the other two stayed clean.
        assert!(s.default_output);
        assert!(s.device_list);
        assert!(!s.default_input);
        assert!(!s.default_system_output);
    }

    #[test]
    fn strip_cpal_prefix_removes_lowercase_prefix() {
        // cpal's actual `HostId::Display` lowercases the host name, so
        // the prefix is "coreaudio:" — this is the path real device
        // ids take. Regression test for the bug where the helper used
        // CamelCase and silently no-op'd every macOS UID.
        assert_eq!(strip_cpal_prefix("coreaudio:BuiltInMic"), "BuiltInMic");
        assert_eq!(
            strip_cpal_prefix("coreaudio:com.apple.audio.SystemMicrophone"),
            "com.apple.audio.SystemMicrophone"
        );
    }

    #[test]
    fn strip_cpal_prefix_falls_back_on_camelcase() {
        // Belt-and-braces in case cpal ever changes its formatter back
        // to CamelCase or a hand-built id uses it.
        assert_eq!(strip_cpal_prefix("CoreAudio:BuiltInMic"), "BuiltInMic");
    }

    #[test]
    fn strip_cpal_prefix_leaves_other_strings_alone() {
        // Non-cpal-format strings (raw UID, empty, foreign prefix) must
        // pass through unchanged so callers can pipe them straight into
        // device_liveness's lookup path.
        assert_eq!(strip_cpal_prefix("BuiltInMic"), "BuiltInMic");
        assert_eq!(strip_cpal_prefix(""), "");
        assert_eq!(
            strip_cpal_prefix("wasapi:{0.0.1.00000000}.{72cf7635-4bbf-45bc-a195-b8d916da4aac}"),
            "{0.0.1.00000000}.{72cf7635-4bbf-45bc-a195-b8d916da4aac}"
        );
    }

    #[test]
    fn try_send_intent_returns_false_for_empty_inbox() {
        let inbox: RestartIntentInbox = Arc::new(StdMutex::new(None));
        assert!(!try_send_intent(&inbox, RestartIntent::Mic));
        assert!(!try_send_intent(&inbox, RestartIntent::System));
    }

    #[test]
    fn try_send_intent_routes_to_populated_inbox() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<RestartIntent>();
        let inbox: RestartIntentInbox = Arc::new(StdMutex::new(Some(tx)));

        assert!(try_send_intent(&inbox, RestartIntent::Mic));
        assert!(try_send_intent(&inbox, RestartIntent::System));

        // Both intents arrived in order.
        let first = rx.try_recv().expect("first intent buffered");
        let second = rx.try_recv().expect("second intent buffered");
        assert!(matches!(first, RestartIntent::Mic));
        assert!(matches!(second, RestartIntent::System));
    }

    #[test]
    fn decide_routing_sends_through_inbox_when_intent_queued() {
        // The inbox accepted the intent — that's authoritative; the
        // other inputs are ignored.
        assert_eq!(
            decide_routing(true, true, true),
            RoutingDecision::SentThroughInbox
        );
        assert_eq!(
            decide_routing(true, false, false),
            RoutingDecision::SentThroughInbox
        );
    }

    #[test]
    fn decide_routing_skips_when_live_session_in_teardown() {
        // Inbox empty (`stop_live_transcription` cleared it) but the
        // spawned task hasn't cleared the presence flag yet — the loop
        // is still running its final flush. Direct-restart here would
        // race the snapshotted stop positions, so skip. This is the
        // P2 ultrareview fix.
        assert_eq!(
            decide_routing(false, true, true),
            RoutingDecision::SkipLiveSession
        );
        assert_eq!(
            decide_routing(false, true, false),
            RoutingDecision::SkipLiveSession
        );
    }

    #[test]
    fn decide_routing_skips_when_capture_is_not_wanted() {
        // No live session, and the person has capture off.
        assert_eq!(
            decide_routing(false, false, false),
            RoutingDecision::SkipNotWanted
        );
    }

    #[test]
    fn decide_routing_direct_restart_when_idle_capture_is_wanted() {
        // No live loop owns audio state and capture is on (Rewind).
        // Direct restart is safe.
        assert_eq!(
            decide_routing(false, false, true),
            RoutingDecision::DirectRestart
        );
    }

    #[test]
    fn try_send_intent_returns_false_when_receiver_was_dropped() {
        // The live loop ended (receiver dropped) but the inbox still
        // holds a stale sender. send() returns Err, broker falls back
        // to direct restart.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<RestartIntent>();
        drop(rx);
        let inbox: RestartIntentInbox = Arc::new(StdMutex::new(Some(tx)));

        assert!(!try_send_intent(&inbox, RestartIntent::Mic));
    }

    // --- Failed restarts (fake devices, paused time) ---

    use yapstack_audio::fake::FakeDevices;
    use yapstack_common::types::CaptureSource;

    #[derive(Clone, Default)]
    struct FakeSurroundings {
        absent: Arc<StdMutex<Vec<String>>>,
        health: Arc<StdMutex<Vec<StreamHealthEvent>>>,
    }

    impl Surroundings for FakeSurroundings {
        fn default_device(&self, _source: AudioSourceLabel) -> Option<AudioDeviceInfo> {
            None
        }
        fn liveness(&self, bare_id: &str) -> DeviceLiveness {
            if self.absent.lock().unwrap().iter().any(|id| id == bare_id) {
                DeviceLiveness::Absent
            } else {
                DeviceLiveness::Alive
            }
        }
        fn devices_changed(&self) {}
        fn stream_health(&self, event: StreamHealthEvent) {
            self.health.lock().unwrap().push(event);
        }
    }

    /// A running broker with Rewind on, on fake devices.
    struct Rig {
        source: AudioSourceLabel,
        audio: AudioManagerState,
        devices: Arc<FakeDevices>,
        inbox: RestartIntentInbox,
        live: LiveSessionPresent,
        around: FakeSurroundings,
        events: mpsc::UnboundedSender<DeviceEvent>,
        shutdown: watch::Sender<bool>,
    }

    /// Long enough for every retry to have run.
    const ALL_RETRIES: Duration = Duration::from_secs(60);
    /// Long enough for a device change's own restart, before the first retry.
    const FIRST_TRY: Duration = Duration::from_millis(DEBOUNCE_MS + 100);

    impl Rig {
        fn new(source: AudioSourceLabel, mic_device: Option<&str>) -> Self {
            let mic = Arc::new(FakeDevices::new("mic"));
            let system = Arc::new(FakeDevices::new("speakers"));
            let mut manager =
                AudioManager::with_fake_devices(Arc::clone(&mic), Arc::clone(&system));
            manager
                .start_capture(CaptureSource::Mixed, mic_device)
                .unwrap();
            let audio: AudioManagerState = Arc::new(tokio::sync::Mutex::new(manager));
            let inbox: RestartIntentInbox = Arc::default();
            let live: LiveSessionPresent = Arc::default();
            let around = FakeSurroundings::default();
            let (events, rx) = mpsc::unbounded_channel();
            let (shutdown, shutdown_rx) = watch::channel(false);
            tokio::spawn(
                Broker {
                    surroundings: around.clone(),
                    audio_state: Arc::clone(&audio),
                    inbox: Arc::clone(&inbox),
                    live_session_present: Arc::clone(&live),
                    mic_retry: None,
                    system_retry: None,
                }
                .run(rx, shutdown_rx),
            );
            Rig {
                source,
                audio,
                devices: match source {
                    AudioSourceLabel::Mic => mic,
                    AudioSourceLabel::System => system,
                },
                inbox,
                live,
                around,
                events,
                shutdown,
            }
        }

        fn both() -> [Self; 2] {
            [
                Rig::new(AudioSourceLabel::Mic, None),
                Rig::new(AudioSourceLabel::System, None),
            ]
        }

        /// Fails the next `tries` restarts. One mic restart opens up to three
        /// candidates.
        fn fail_restarts(&self, tries: usize) {
            self.devices
                .fail_next_opens(tries.saturating_mul(self.opens_per_failure()));
        }

        fn opens_per_failure(&self) -> usize {
            match self.source {
                AudioSourceLabel::Mic => 3,
                AudioSourceLabel::System => 1,
            }
        }

        fn change_device(&self, new_default: &str) {
            self.devices.set_default(new_default);
            let event = match self.source {
                AudioSourceLabel::Mic => DeviceEvent::DefaultInputChanged,
                AudioSourceLabel::System => DeviceEvent::DefaultOutputChanged,
            };
            self.events.send(event).unwrap();
        }

        async fn running(&self) -> bool {
            is_running(&*self.audio.lock().await, self.source)
        }

        /// The device the stream runs on, `None` while it is down.
        async fn bound(&self) -> Option<String> {
            let manager = self.audio.lock().await;
            if !is_running(&manager, self.source) {
                return None;
            }
            match self.source {
                AudioSourceLabel::Mic => manager.mic_bound_device(),
                AudioSourceLabel::System => manager.system_audio_bound_device(),
            }
            .map(str::to_string)
        }

        fn opens(&self) -> usize {
            self.devices.opens().len()
        }

        fn reports(&self) -> Vec<(String, String)> {
            let health = self.around.health.lock().unwrap();
            health
                .iter()
                .map(|e| (e.status.clone(), e.message.clone()))
                .collect()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_restart_is_retried_until_it_works() {
        for rig in Rig::both() {
            rig.fail_restarts(2);
            rig.change_device("dock");
            tokio::time::sleep(FIRST_TRY).await;
            assert!(!rig.running().await);

            tokio::time::sleep(ALL_RETRIES).await;
            assert!(rig.running().await, "{:?} stayed off", rig.source);
            assert_eq!(rig.bound().await.as_deref(), Some("dock"));
            assert!(rig.reports().is_empty(), "nothing is lost, so say nothing");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn retries_end_with_one_report_and_the_next_device_change_tries_again() {
        for rig in Rig::both() {
            let opens = rig.opens();
            rig.fail_restarts(usize::MAX);
            rig.change_device("dock");
            tokio::time::sleep(ALL_RETRIES).await;
            let tries = (rig.opens() - opens) / rig.opens_per_failure();
            assert_eq!(tries, 1 + RETRY_PAUSES.len());
            let words = match rig.source {
                AudioSourceLabel::Mic => "Microphone couldn't start. Recording system audio only.",
                AudioSourceLabel::System => "System audio stopped. Recording your mic only.",
            };
            assert_eq!(rig.reports(), [("restart_failed".into(), words.into())]);

            rig.fail_restarts(0);
            rig.change_device("speakers again");
            tokio::time::sleep(FIRST_TRY).await;
            assert!(rig.running().await, "{:?} stayed off", rig.source);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_during_a_pause_wins() {
        for rig in Rig::both() {
            rig.fail_restarts(1);
            rig.change_device("dock");
            tokio::time::sleep(FIRST_TRY).await;
            // The lock is free during the pause.
            rig.audio.try_lock().unwrap().stop_all().unwrap();
            let opens = rig.opens();

            tokio::time::sleep(ALL_RETRIES).await;
            rig.change_device("speakers again");
            tokio::time::sleep(ALL_RETRIES).await;
            assert!(!rig.running().await);
            assert_eq!(rig.opens(), opens);
            assert!(rig.reports().is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn quitting_ends_the_retries() {
        for rig in Rig::both() {
            rig.fail_restarts(1);
            rig.change_device("dock");
            tokio::time::sleep(FIRST_TRY).await;
            rig.shutdown.send(true).unwrap();
            tokio::time::sleep(ALL_RETRIES).await;
            assert!(!rig.running().await);
            assert!(rig.events.is_closed(), "the broker still runs");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_retry_that_is_due_runs() {
        use AudioSourceLabel::{Mic, System};
        for due in [Mic, System] {
            let mic = Arc::new(FakeDevices::new("mic"));
            let system = Arc::new(FakeDevices::new("speakers"));
            let mut manager =
                AudioManager::with_fake_devices(Arc::clone(&mic), Arc::clone(&system));
            manager.start_capture(CaptureSource::Mixed, None).unwrap();
            mic.fail_next_opens(usize::MAX);
            system.fail_next_opens(usize::MAX);
            assert!(manager.restart_mic(RestartTarget::FollowDefault).is_err());
            assert!(manager.restart_system_audio().is_err());
            mic.fail_next_opens(0);
            system.fail_next_opens(0);

            let retry = |source| {
                let wait = if source == due { 0 } else { 1 };
                Some(Retry {
                    number: 1,
                    at: Instant::now() + Duration::from_secs(wait),
                })
            };
            let mut broker = Broker {
                surroundings: FakeSurroundings::default(),
                audio_state: Arc::new(tokio::sync::Mutex::new(manager)),
                inbox: Arc::default(),
                live_session_present: Arc::default(),
                mic_retry: retry(Mic),
                system_retry: retry(System),
            };
            broker.run_due_retries().await;
            let manager = broker.audio_state.lock().await;
            for source in [Mic, System] {
                assert_eq!(is_running(&manager, source), source == due, "{source:?}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_while_waiting_for_the_device_wins() {
        let mut manager = AudioManager::with_fake_devices(
            Arc::new(FakeDevices::new("mic")),
            Arc::new(FakeDevices::new("speakers")),
        );
        manager.start_capture(CaptureSource::Mixed, None).unwrap();
        let audio: AudioManagerState = Arc::new(tokio::sync::Mutex::new(manager));

        struct NotYetAlive;
        impl Surroundings for NotYetAlive {
            fn default_device(&self, _source: AudioSourceLabel) -> Option<AudioDeviceInfo> {
                Some(AudioDeviceInfo {
                    id: Some("dock".into()),
                    name: "dock".into(),
                    device_type: yapstack_common::types::DeviceType::Output,
                    is_default: true,
                })
            }
            fn liveness(&self, _bare_id: &str) -> DeviceLiveness {
                DeviceLiveness::Dead
            }
            fn devices_changed(&self) {}
            fn stream_health(&self, _event: StreamHealthEvent) {}
        }
        let broker = Broker {
            surroundings: NotYetAlive,
            audio_state: Arc::clone(&audio),
            inbox: Arc::default(),
            live_session_present: Arc::default(),
            mic_retry: None,
            system_retry: None,
        };
        for source in [AudioSourceLabel::Mic, AudioSourceLabel::System] {
            let stop = async {
                tokio::time::sleep(Duration::from_millis(DEBOUNCE_MS / 2)).await;
                audio.lock().await.stop_all().unwrap();
            };
            let (restarted, ()) = tokio::join!(broker.restart(source, false), stop);
            restarted.unwrap();
            assert!(!is_running(&*audio.lock().await, source));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_device_change_replaces_the_pending_retries() {
        for rig in Rig::both() {
            let opens = rig.opens();
            rig.fail_restarts(usize::MAX);
            rig.change_device("dock");
            // Past the second retry, so only the long last pause is left.
            tokio::time::sleep(FIRST_TRY + RETRY_PAUSES[0] + RETRY_PAUSES[1]).await;
            rig.change_device("speakers again");
            tokio::time::sleep(ALL_RETRIES).await;

            // Three tries for the first change, then a full new round.
            let tries = (rig.opens() - opens) / rig.opens_per_failure();
            assert_eq!(tries, 3 + 1 + RETRY_PAUSES.len());
            assert_eq!(rig.reports().len(), 1);

            // And one that works leaves nothing pending behind it.
            rig.fail_restarts(1);
            rig.change_device("dock");
            tokio::time::sleep(FIRST_TRY).await;
            rig.change_device("speakers again");
            tokio::time::sleep(FIRST_TRY).await;
            assert_eq!(rig.bound().await.as_deref(), Some("speakers again"));
            let opens = rig.opens();
            tokio::time::sleep(ALL_RETRIES).await;
            assert_eq!(rig.opens(), opens);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_retry_leaves_a_stream_that_is_back_alone() {
        for rig in Rig::both() {
            rig.fail_restarts(1);
            rig.change_device("dock");
            tokio::time::sleep(FIRST_TRY).await;
            {
                // What a recording's preflight does.
                let mut manager = rig.audio.lock().await;
                match rig.source {
                    AudioSourceLabel::Mic => manager.restart_mic(RestartTarget::FollowDefault),
                    AudioSourceLabel::System => manager.restart_system_audio(),
                }
                .unwrap();
            }
            let opens = rig.opens();
            tokio::time::sleep(ALL_RETRIES).await;
            assert_eq!(rig.opens(), opens);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_live_session_takes_over_from_the_broker() {
        for rig in Rig::both() {
            rig.fail_restarts(1);
            rig.change_device("dock");
            tokio::time::sleep(FIRST_TRY).await;
            // A recording starts during the pause.
            let (tx, mut intents) = mpsc::unbounded_channel();
            *rig.inbox.lock().unwrap() = Some(tx);
            rig.live.store(true, Ordering::Release);
            let opens = rig.opens();
            tokio::time::sleep(ALL_RETRIES).await;
            assert_eq!(rig.opens(), opens);
            assert!(intents.try_recv().is_err());

            // Its loop gets the next device change, though the stream is down.
            rig.change_device("speakers again");
            tokio::time::sleep(ALL_RETRIES).await;
            assert_eq!(rig.opens(), opens);
            // An explicit mic that is still there stays the watchdog's job;
            // here the mic follows the default.
            let intent = intents.try_recv().expect("intent for the live loop");
            assert_eq!(
                matches!(intent, RestartIntent::Mic),
                matches!(rig.source, AudioSourceLabel::Mic)
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn capture_the_person_did_not_ask_for_stays_off() {
        for rig in Rig::both() {
            {
                let mut manager = rig.audio.lock().await;
                manager.stop_all().unwrap();
                let other = match rig.source {
                    AudioSourceLabel::Mic => CaptureSource::SystemOnly,
                    AudioSourceLabel::System => CaptureSource::MicOnly,
                };
                manager.start_capture(other, None).unwrap();
            }
            let opens = rig.opens();
            rig.change_device("dock");
            tokio::time::sleep(ALL_RETRIES).await;
            assert!(!rig.running().await);
            assert_eq!(rig.opens(), opens);
        }
    }

    /// Opening the loopback can change the device list by itself, so reacting
    /// to that could let a failing restart trigger the next one for ever.
    #[tokio::test(start_paused = true)]
    async fn a_device_list_change_alone_does_not_start_new_tries() {
        for rig in Rig::both() {
            rig.fail_restarts(usize::MAX);
            rig.change_device("dock");
            tokio::time::sleep(ALL_RETRIES).await;
            let opens = rig.opens();
            rig.events.send(DeviceEvent::DeviceListChanged).unwrap();
            tokio::time::sleep(ALL_RETRIES).await;
            assert_eq!(rig.opens(), opens);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_picked_mic_is_kept_while_it_runs_and_comes_back_when_it_was_down() {
        let rig = Rig::new(AudioSourceLabel::Mic, Some("usb"));
        rig.change_device("dock");
        tokio::time::sleep(ALL_RETRIES).await;
        assert_eq!(rig.opens(), 1, "a picked mic that works is left alone");

        // Unplugged while nothing else opens either, then plugged in again.
        rig.around.absent.lock().unwrap().push("usb".into());
        rig.fail_restarts(1);
        rig.change_device("mic");
        tokio::time::sleep(FIRST_TRY).await;
        assert!(!rig.running().await);
        rig.around.absent.lock().unwrap().clear();
        tokio::time::sleep(ALL_RETRIES).await;
        assert_eq!(rig.bound().await.as_deref(), Some("usb"));
    }
}
