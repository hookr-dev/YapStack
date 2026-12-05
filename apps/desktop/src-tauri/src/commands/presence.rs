//! Shell presence: one value that says what the microphone is doing and
//! whether the user has to act. The tray icon, its tooltip and every window
//! render this value; nothing else derives it.
//!
//! Capture truth (mic open or failed, session and dictation runtimes) is read
//! from Rust state. The speech-engine phase lives in the main window, so the
//! window reports it as a leased claim that expires unless renewed. A
//! reloaded or crashed window therefore can't pin a stale state, and a claim
//! never outranks live capture.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::sync::Notify;

use super::live_transcription::{LiveTranscriptionSlots, RuntimeSlot};

pub const PRESENCE_EVENT: &str = "shell-presence";

/// How long a claim lives without renewal. The main window renews well
/// inside this (`CLAIM_HEARTBEAT_MS` in `usePresenceClaims.ts`).
const CLAIM_TTL: Duration = Duration::from_secs(5);

pub const TITLE_IDLE: &str = "Rewind paused";
/// Rewind is on and nothing is wrong. Surfaces explain on hover or in the
/// status card that Rewind is keeping the last few minutes.
pub const TITLE_READY: &str = "Ready";
/// Rewind is on while speech recognition is still setting up, so recording
/// isn't ready yet.
pub const TITLE_REWIND_ON: &str = "Rewind on";
pub const TITLE_RECORDING: &str = "Recording";
pub const TITLE_DICTATING: &str = "Dictating";
pub const TITLE_MIC_UNAVAILABLE: &str = "Microphone unavailable";
pub const TITLE_SPEECH_FAILED: &str = "Speech recognition didn't load";
pub const DETAIL_SAVING: &str = "Saving…";
pub const DETAIL_SETTING_UP: &str = "Setting up…";
pub const KEPT_NOTHING: &str = "Nothing is being saved";
pub const KEPT_IN_MEMORY: &str = "Keeping recent sound in memory · nothing saved";
pub const KEPT_RECORDING: &str = "Saving to your recording";
pub const KEPT_FINISHING: &str = "Finishing your recording";
pub const KEPT_DICTATION: &str = "Saving this dictation";
pub const ACTION_RETRY: &str = "Retry";
pub const ACTION_OPEN_SETTINGS: &str = "Open settings";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PresenceClaim {
    SpeechLoading,
    SpeechFailed,
}

/// The four states the tray draws as four glyph shapes, in precedence order
/// from highest: `NeedsYou` > `Capture` > `RewindOn` > `Idle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PresenceState {
    Idle,
    RewindOn,
    Capture,
    NeedsYou,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub struct ShellPresence {
    /// Increases by one on every emitted change. A window keeps the value
    /// with the highest `seq` it has seen, so a getter reply that races the
    /// event can't roll it back.
    pub seq: u32,
    pub state: PresenceState,
    pub title: &'static str,
    pub detail: Option<&'static str>,
    /// Whether any audio is being saved, read from capture truth alone.
    pub kept: &'static str,
    pub action: Option<PresenceAction>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PresenceActionKind {
    RetrySpeech,
    OpenAudioSettings,
}

/// The one thing the user can do about a `NeedsYou` state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub struct PresenceAction {
    pub kind: PresenceActionKind,
    pub label: &'static str,
}

const RETRY_SPEECH: PresenceAction = PresenceAction {
    kind: PresenceActionKind::RetrySpeech,
    label: ACTION_RETRY,
};
const OPEN_AUDIO_SETTINGS: PresenceAction = PresenceAction {
    kind: PresenceActionKind::OpenAudioSettings,
    label: ACTION_OPEN_SETTINGS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mic {
    Closed,
    Open,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    None,
    Recording,
    Saving,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureTruth {
    pub mic: Mic,
    pub session: Session,
    pub dictating: bool,
}

impl CaptureTruth {
    pub fn read(mic: Mic, slots: &LiveTranscriptionSlots) -> Self {
        let running = |slot: &RuntimeSlot| matches!(slot, RuntimeSlot::Running(r) if r.controller.is_running());
        let session = if running(&slots.session) {
            Session::Recording
        } else if matches!(slots.session, RuntimeSlot::Stopping(_)) {
            Session::Saving
        } else {
            Session::None
        };
        Self {
            mic,
            session,
            dictating: running(&slots.dictation),
        }
    }
}

/// Mic truth only, so a claim can never make this line say audio is saved
/// when it isn't, or the reverse.
fn kept(truth: CaptureTruth) -> &'static str {
    let open = truth.mic == Mic::Open;
    if truth.session == Session::Saving {
        KEPT_FINISHING
    } else if open && truth.session == Session::Recording {
        KEPT_RECORDING
    } else if open && truth.dictating {
        KEPT_DICTATION
    } else if open {
        KEPT_IN_MEMORY
    } else {
        KEPT_NOTHING
    }
}

/// The presence for this truth and these claims, with `seq` left at 0 for
/// the ledger to number.
fn derive(truth: CaptureTruth, claims: &[PresenceClaim]) -> ShellPresence {
    let open = truth.mic == Mic::Open;
    let (state, title, action) = if truth.mic == Mic::Failed {
        (
            PresenceState::NeedsYou,
            TITLE_MIC_UNAVAILABLE,
            Some(OPEN_AUDIO_SETTINGS),
        )
    } else if open && truth.session == Session::Recording {
        (PresenceState::Capture, TITLE_RECORDING, None)
    } else if open && truth.dictating {
        (PresenceState::Capture, TITLE_DICTATING, None)
    } else if claims.contains(&PresenceClaim::SpeechFailed) {
        (
            PresenceState::NeedsYou,
            TITLE_SPEECH_FAILED,
            Some(RETRY_SPEECH),
        )
    } else if open && claims.contains(&PresenceClaim::SpeechLoading) {
        (PresenceState::RewindOn, TITLE_REWIND_ON, None)
    } else if open {
        (PresenceState::RewindOn, TITLE_READY, None)
    } else {
        (PresenceState::Idle, TITLE_IDLE, None)
    };
    let detail = if state == PresenceState::NeedsYou {
        None
    } else if truth.session == Session::Saving {
        Some(DETAIL_SAVING)
    } else if claims.contains(&PresenceClaim::SpeechLoading) {
        Some(DETAIL_SETTING_UP)
    } else {
        None
    };
    ShellPresence {
        seq: 0,
        state,
        title,
        detail,
        kept: kept(truth),
        action,
    }
}

struct Lease {
    claims: Vec<PresenceClaim>,
    expires_at: Instant,
}

struct Ledger {
    lease: Option<Lease>,
    last_generation: u64,
    current: ShellPresence,
}

impl Ledger {
    fn new() -> Self {
        Self {
            lease: None,
            last_generation: 0,
            current: ShellPresence {
                seq: 0,
                state: PresenceState::Idle,
                title: TITLE_IDLE,
                detail: None,
                kept: KEPT_NOTHING,
                action: None,
            },
        }
    }

    /// Replaces the claim set. Commands can land out of order, so a claim
    /// whose generation isn't newer than the last one accepted is dropped.
    /// An empty set releases the lease.
    fn claim(&mut self, generation: u64, claims: Vec<PresenceClaim>, now: Instant) {
        if generation <= self.last_generation {
            return;
        }
        self.last_generation = generation;
        self.lease = (!claims.is_empty()).then(|| Lease {
            claims,
            expires_at: now + CLAIM_TTL,
        });
    }

    fn update(&mut self, truth: CaptureTruth, now: Instant) -> Option<ShellPresence> {
        let claims = match &self.lease {
            Some(lease) if now < lease.expires_at => lease.claims.as_slice(),
            _ => &[],
        };
        let next = ShellPresence {
            seq: self.current.seq,
            ..derive(truth, claims)
        };
        if next == self.current {
            return None;
        }
        self.current = ShellPresence {
            seq: next.seq + 1,
            ..next
        };
        Some(self.current)
    }
}

/// Managed state. The capture poll loop in `lib.rs` is the only caller of
/// [`PresenceHub::update`] and the only emitter, so `seq` order is emit
/// order. Edge sites call [`PresenceHub::signal_edge`] to wake it at once
/// instead of waiting for the next poll.
pub struct PresenceHub {
    ledger: Mutex<Ledger>,
    edge: Notify,
}

pub type PresenceHubState = Arc<PresenceHub>;

impl PresenceHub {
    pub fn new() -> Self {
        Self {
            ledger: Mutex::new(Ledger::new()),
            edge: Notify::new(),
        }
    }

    pub fn signal_edge(&self) {
        self.edge.notify_one();
    }

    pub async fn edge(&self) {
        self.edge.notified().await;
    }

    pub fn update(&self, truth: CaptureTruth) -> Option<ShellPresence> {
        self.lock().update(truth, Instant::now())
    }

    pub fn current(&self) -> ShellPresence {
        self.lock().current
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Ledger> {
        self.ledger.lock().expect("presence ledger poisoned")
    }
}

impl Default for PresenceHub {
    fn default() -> Self {
        Self::new()
    }
}

/// Wakes the presence loop after a capture edge. No-op before setup manages
/// the hub.
pub fn signal_edge(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(hub) = app.try_state::<PresenceHubState>() {
        hub.signal_edge();
    }
}

#[tauri::command]
#[specta::specta]
pub fn get_shell_presence(hub: tauri::State<'_, PresenceHubState>) -> ShellPresence {
    hub.current()
}

/// Replaces the main window's leased claims. `generation` must increase on
/// every call; the window renews the same set on a heartbeat while it is
/// non-empty.
#[tauri::command]
#[specta::specta]
pub fn claim_shell_presence(
    hub: tauri::State<'_, PresenceHubState>,
    generation: u64,
    claims: Vec<PresenceClaim>,
) {
    hub.lock().claim(generation, claims, Instant::now());
    hub.signal_edge();
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: CaptureTruth = CaptureTruth {
        mic: Mic::Closed,
        session: Session::None,
        dictating: false,
    };
    const REWIND: CaptureTruth = CaptureTruth {
        mic: Mic::Open,
        ..IDLE
    };

    type Title = (PresenceState, &'static str, Option<&'static str>);

    fn state(truth: CaptureTruth, claims: &[PresenceClaim]) -> PresenceState {
        derive(truth, claims).state
    }

    #[test]
    fn kept_follows_mic_truth_and_ignores_claims() {
        use PresenceClaim::*;
        let recording = CaptureTruth {
            session: Session::Recording,
            ..REWIND
        };
        let cases: [(CaptureTruth, &[PresenceClaim], &str); 8] = [
            (IDLE, &[], KEPT_NOTHING),
            (REWIND, &[], KEPT_IN_MEMORY),
            (REWIND, &[SpeechFailed], KEPT_IN_MEMORY),
            (recording, &[], KEPT_RECORDING),
            (
                CaptureTruth {
                    dictating: true,
                    ..REWIND
                },
                &[],
                KEPT_DICTATION,
            ),
            (
                CaptureTruth {
                    session: Session::Saving,
                    ..IDLE
                },
                &[],
                KEPT_FINISHING,
            ),
            // A failed mic saves nothing, even mid-recording.
            (
                CaptureTruth {
                    mic: Mic::Failed,
                    ..recording
                },
                &[],
                KEPT_NOTHING,
            ),
            (
                CaptureTruth {
                    session: Session::Recording,
                    ..IDLE
                },
                &[SpeechLoading],
                KEPT_NOTHING,
            ),
        ];
        for (truth, claims, want) in cases {
            assert_eq!(derive(truth, claims).kept, want, "{truth:?} {claims:?}");
        }
    }

    #[test]
    fn only_needs_you_carries_an_action() {
        use PresenceClaim::*;
        let mic_failed = CaptureTruth {
            mic: Mic::Failed,
            ..IDLE
        };
        assert_eq!(derive(mic_failed, &[]).action, Some(OPEN_AUDIO_SETTINGS));
        assert_eq!(derive(REWIND, &[SpeechFailed]).action, Some(RETRY_SPEECH));
        for (truth, claims) in [
            (IDLE, &[][..]),
            (REWIND, &[SpeechLoading][..]),
            (
                CaptureTruth {
                    session: Session::Recording,
                    ..REWIND
                },
                &[SpeechFailed][..],
            ),
        ] {
            let words = derive(truth, claims);
            assert_ne!(words.state, PresenceState::NeedsYou);
            assert_eq!(words.action, None, "{truth:?} {claims:?}");
        }
    }

    #[test]
    fn precedence_needs_you_over_capture_over_rewind_over_idle() {
        use PresenceClaim::*;
        use PresenceState::*;
        let recording = CaptureTruth {
            session: Session::Recording,
            ..REWIND
        };
        let dictating = CaptureTruth {
            dictating: true,
            ..REWIND
        };
        let mic_failed = CaptureTruth {
            mic: Mic::Failed,
            ..recording
        };

        assert_eq!(state(IDLE, &[]), Idle);
        assert_eq!(state(REWIND, &[]), RewindOn);
        assert_eq!(state(recording, &[]), Capture);
        assert_eq!(state(dictating, &[]), Capture);
        assert_eq!(state(mic_failed, &[]), NeedsYou);
        assert_eq!(state(REWIND, &[SpeechFailed]), NeedsYou);
        assert_eq!(state(IDLE, &[SpeechFailed]), NeedsYou);
        assert_eq!(state(REWIND, &[SpeechLoading]), RewindOn);
        // Live capture outranks a claim: a stale failure claim never hides
        // an open microphone.
        assert_eq!(state(recording, &[SpeechFailed]), Capture);
        assert_eq!(state(dictating, &[SpeechFailed]), Capture);
    }

    #[test]
    fn capture_needs_an_open_mic() {
        let closed_but_running = CaptureTruth {
            session: Session::Recording,
            dictating: true,
            ..IDLE
        };
        assert_eq!(state(closed_but_running, &[]), PresenceState::Idle);
    }

    #[test]
    fn words_cover_every_state_and_detail() {
        use PresenceClaim::*;
        let saving = CaptureTruth {
            session: Session::Saving,
            ..REWIND
        };
        let cases: [(CaptureTruth, &[PresenceClaim], Title); 10] = [
            (IDLE, &[], (PresenceState::Idle, TITLE_IDLE, None)),
            (
                IDLE,
                &[SpeechLoading],
                (PresenceState::Idle, TITLE_IDLE, Some(DETAIL_SETTING_UP)),
            ),
            (REWIND, &[], (PresenceState::RewindOn, TITLE_READY, None)),
            (
                REWIND,
                &[SpeechLoading],
                (
                    PresenceState::RewindOn,
                    TITLE_REWIND_ON,
                    Some(DETAIL_SETTING_UP),
                ),
            ),
            (
                saving,
                &[],
                (PresenceState::RewindOn, TITLE_READY, Some(DETAIL_SAVING)),
            ),
            (
                saving,
                &[SpeechLoading],
                (
                    PresenceState::RewindOn,
                    TITLE_REWIND_ON,
                    Some(DETAIL_SAVING),
                ),
            ),
            (
                CaptureTruth {
                    session: Session::Recording,
                    ..REWIND
                },
                &[],
                (PresenceState::Capture, TITLE_RECORDING, None),
            ),
            (
                CaptureTruth {
                    dictating: true,
                    ..saving
                },
                &[],
                (PresenceState::Capture, TITLE_DICTATING, Some(DETAIL_SAVING)),
            ),
            (
                CaptureTruth {
                    mic: Mic::Failed,
                    ..saving
                },
                &[],
                (PresenceState::NeedsYou, TITLE_MIC_UNAVAILABLE, None),
            ),
            (
                REWIND,
                &[SpeechFailed],
                (PresenceState::NeedsYou, TITLE_SPEECH_FAILED, None),
            ),
        ];
        for (truth, claims, want) in cases {
            let w = derive(truth, claims);
            assert_eq!((w.state, w.title, w.detail), want, "{truth:?} {claims:?}");
        }
    }

    #[test]
    fn claim_expires_without_heartbeat() {
        let mut ledger = Ledger::new();
        let t0 = Instant::now();
        ledger.claim(1, vec![PresenceClaim::SpeechFailed], t0);
        assert_eq!(
            ledger.update(REWIND, t0).map(|p| p.state),
            Some(PresenceState::NeedsYou)
        );

        // Renewed inside the TTL: still held.
        let renew = t0 + CLAIM_TTL / 2;
        ledger.claim(2, vec![PresenceClaim::SpeechFailed], renew);
        assert_eq!(ledger.update(REWIND, t0 + CLAIM_TTL), None);

        // No renewal: the claim lapses and presence recomputes.
        let lapsed = ledger.update(REWIND, renew + CLAIM_TTL).unwrap();
        assert_eq!(lapsed.state, PresenceState::RewindOn);
    }

    #[test]
    fn stale_generation_is_ignored() {
        let mut ledger = Ledger::new();
        let now = Instant::now();
        ledger.claim(10, vec![], now);
        ledger.claim(9, vec![PresenceClaim::SpeechFailed], now);
        assert_eq!(
            ledger.update(REWIND, now).map(|p| p.state),
            Some(PresenceState::RewindOn)
        );
        ledger.claim(10, vec![PresenceClaim::SpeechFailed], now);
        assert_eq!(ledger.update(REWIND, now), None);
    }

    #[test]
    fn seq_increases_only_on_change() {
        let mut ledger = Ledger::new();
        let now = Instant::now();
        assert_eq!(ledger.update(IDLE, now), None);
        assert_eq!(ledger.current.seq, 0);

        let dictating = CaptureTruth {
            dictating: true,
            ..REWIND
        };
        // A dictation shorter than one poll still yields its own edges when
        // the start and stop each wake the loop.
        let seqs: Vec<(u32, PresenceState)> = [REWIND, dictating, dictating, REWIND, IDLE]
            .into_iter()
            .filter_map(|truth| ledger.update(truth, now))
            .map(|p| (p.seq, p.state))
            .collect();
        assert_eq!(
            seqs,
            vec![
                (1, PresenceState::RewindOn),
                (2, PresenceState::Capture),
                (3, PresenceState::RewindOn),
                (4, PresenceState::Idle),
            ]
        );
    }
}
