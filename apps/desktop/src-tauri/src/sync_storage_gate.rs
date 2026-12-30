//! When the password storage may be used, and when that may ask the person.
//!
//! On a Mac each use of the keychain can bring up a system prompt: to allow the app, or to
//! unlock the keychain. A write does too, because it reads first. The status poll and the start
//! of sync read on their own, so without this a person who clicked Deny would be asked again
//! every few seconds.

use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use yapstack_sync_client::cache::STORAGE_UNREADABLE;

/// The sync commands that the app calls by itself, or that need no storage. Every other one is
/// something the person did, so it may ask them again after a refusal: a new command does,
/// unless it is added here.
const NOT_THE_PERSON: [&str; 14] = [
    // Polled, or called when a screen opens or closes.
    "sync_status",
    "sync_pair_status",
    "sync_pair_new_status",
    "sync_pair_identity_check",
    "sync_paired_question",
    "sync_pairing_offered",
    "sync_recovery_code_status",
    "sync_pair_cancel",
    "sync_pair_new_cancel",
    "sync_cancel_recovery_code",
    // Need no storage.
    "sync_probe",
    "sync_refused_device_list",
    // Uses the sign-in in memory, on the main thread.
    "sync_retry_crypto_quarantine",
    // Asks by itself, after looking whether anything failed.
    "sync_try_storage_again",
];

fn is_the_person(command: &str) -> bool {
    command.starts_with("sync_") && !NOT_THE_PERSON.contains(&command)
}

/// Before a command runs. The one place that decides whether it counts as the person asking.
pub(super) fn before_command(command: &str) {
    if is_the_person(command) {
        GATE.person_asks();
    }
}

/// How long to wait before reading again by itself. The wait doubles up to [`LONGEST_PAUSE`].
pub(super) const FIRST_PAUSE: Duration = if cfg!(test) {
    Duration::from_millis(50)
} else {
    Duration::from_secs(5)
};
const LONGEST_PAUSE: Duration = if cfg!(test) {
    Duration::from_millis(200)
} else {
    Duration::from_secs(600)
};

pub(super) fn longer(pause: Duration) -> Duration {
    (pause * 2).min(LONGEST_PAUSE)
}

/// Why the storage gave no answer.
pub(super) struct StorageError {
    /// It can pass by itself. Anything else counts as the person's refusal.
    pub(super) passes: bool,
    pub(super) text: String,
}

/// Whether a keychain error can pass by itself. These are the ones that mean no prompt could be
/// shown, or that there is no keychain yet. Deny and Cancel give -128 or -25293, and the second
/// has other causes too, so every other code counts as a refusal.
#[cfg(any(test, all(not(debug_assertions), target_os = "macos")))]
pub(super) fn keychain_error_passes(code: i32) -> bool {
    const NOT_AVAILABLE: i32 = -25291;
    const INTERACTION_NOT_ALLOWED: i32 = -25308;
    const INTERACTION_REQUIRED: i32 = -25315;
    const IN_DARK_WAKE: i32 = -25320;
    const SERVICE_NOT_AVAILABLE: i32 = -67585;
    matches!(
        code,
        NOT_AVAILABLE
            | INTERACTION_NOT_ALLOWED
            | INTERACTION_REQUIRED
            | IN_DARK_WAKE
            | SERVICE_NOT_AVAILABLE
    )
}

#[derive(Clone, Copy)]
enum State {
    /// The storage may ask the person.
    Open,
    /// The last use that was allowed to ask failed in a way that passes. Nothing asks.
    Waiting { next: Instant, pause: Duration },
    /// The person refused. The storage isn't used until they ask for it.
    Refused,
}

struct Now {
    state: State,
    /// Something failed since the person last asked.
    failed: bool,
    /// The last error in the log, so that a poll doesn't repeat it.
    logged: Option<String>,
}

pub(super) struct Gate {
    /// Held while the storage is used, so also while a prompt is open.
    turn: Mutex<()>,
    /// Never held for long.
    now: Mutex<Now>,
}

/// The gate of this app's password storage.
pub(super) static GATE: Gate = Gate::new();

tokio::task_local! {
    static QUIET: bool;
}

/// How long a read that may not ask waits for its turn. A read without a prompt takes a few
/// milliseconds; behind a prompt, it gives up.
const QUIET_TURN: Duration = Duration::from_millis(50);

/// Runs `read` so that its reads never ask the person, or wait while they are asked.
pub(super) fn quietly<T>(read: impl FnOnce() -> T) -> T {
    QUIET.sync_scope(true, read)
}

pub(super) async fn quietly_async<T>(read: impl std::future::Future<Output = T>) -> T {
    QUIET.scope(true, read).await
}

/// Lets `work` ask the person after all, inside [`quietly_async`].
pub(super) async fn asking<T>(work: impl std::future::Future<Output = T>) -> T {
    QUIET.scope(false, work).await
}

impl Gate {
    const fn new() -> Self {
        Self {
            turn: Mutex::new(()),
            now: Mutex::new(Now {
                state: State::Open,
                failed: false,
                logged: None,
            }),
        }
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn turn(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The turn, or `None` if it isn't free soon.
    fn turn_soon(&self) -> Option<MutexGuard<'_, ()>> {
        let until = Instant::now() + QUIET_TURN;
        loop {
            match self.turn.try_lock() {
                Ok(turn) => return Some(turn),
                Err(TryLockError::Poisoned(e)) => return Some(e.into_inner()),
                Err(TryLockError::WouldBlock) if Instant::now() >= until => return None,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    }

    /// Runs `work`, which reads or writes one entry, telling it whether it may ask the person.
    /// One at a time: the others wait for the answer to a prompt instead of bringing up their
    /// own, and `work` that may not ask switches prompts off for the whole app.
    ///
    /// The error is always [`STORAGE_UNREADABLE`], because it can reach the screen. What the
    /// storage said is in the log.
    pub(super) fn run<T>(
        &self,
        work: impl FnOnce(bool) -> Result<T, StorageError>,
    ) -> Result<T, String> {
        let unreadable = || STORAGE_UNREADABLE.to_string();
        let quiet = QUIET.try_with(|quiet| *quiet).unwrap_or(false);
        let _turn = if quiet {
            self.turn_soon().ok_or_else(unreadable)?
        } else {
            self.turn()
        };
        let may_ask = match self.now().state {
            State::Refused => return Err(unreadable()),
            State::Waiting { .. } => false,
            State::Open => !quiet,
        };
        let answer = work(may_ask);

        // The person may have asked meanwhile. That counts, unless this was a prompt.
        let mut now = self.now();
        let wait = |pause| State::Waiting {
            next: Instant::now() + pause,
            pause,
        };
        now.state = match (&answer, now.state) {
            (Ok(_), State::Waiting { next, .. }) => State::Waiting {
                next,
                pause: FIRST_PAUSE,
            },
            (Err(_), State::Waiting { next, pause }) if Instant::now() >= next => {
                wait(longer(pause))
            }
            (Err(e), State::Open) if may_ask && e.passes => wait(FIRST_PAUSE),
            (Err(_), State::Open) if may_ask => State::Refused,
            (_, state) => state,
        };
        answer.map_err(|e| {
            now.failed = true;
            if now.logged.as_ref() != Some(&e.text) {
                tracing::warn!(
                    passes = e.passes,
                    "sync: password storage failed: {}",
                    e.text
                );
                now.logged = Some(e.text);
            }
            unreadable()
        })
    }

    /// The person asked for something that needs the storage, so it may ask them again. Says
    /// whether anything failed since the last time. Doesn't wait for an open prompt.
    pub(super) fn person_asks(&self) -> bool {
        let mut now = self.now();
        now.state = State::Open;
        now.logged = None;
        std::mem::take(&mut now.failed)
    }

    /// Whether the person refused and hasn't asked for anything since.
    pub(super) fn refused(&self) -> bool {
        matches!(self.now().state, State::Refused)
    }

    /// How long until sync's start reads again by itself, or `None` after a refusal.
    pub(super) fn next_read(&self) -> Option<Duration> {
        match self.now().state {
            State::Open => Some(Duration::ZERO),
            State::Waiting { next, .. } => Some(next.saturating_duration_since(Instant::now())),
            State::Refused => None,
        }
    }

    /// As if a prompt were open.
    #[cfg(test)]
    pub(super) fn prompt_open(&self) -> impl Drop + '_ {
        self.turn()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fails(passes: bool) -> Result<(), StorageError> {
        Err(StorageError {
            passes,
            text: "no".into(),
        })
    }

    #[test]
    fn a_refusal_is_final_until_the_person_asks() {
        let gate = Gate::new();
        gate.run(|may_ask| {
            assert!(may_ask);
            fails(false)
        })
        .unwrap_err();
        assert!(gate.next_read().is_none());
        std::thread::sleep(LONGEST_PAUSE);
        gate.run::<()>(|_| panic!("read again after a refusal"))
            .unwrap_err();
        assert!(gate.person_asks());
        gate.run(|may_ask| {
            assert!(may_ask);
            Ok(())
        })
        .unwrap();
        assert!(!gate.person_asks());
    }

    #[test]
    fn an_error_that_passes_is_read_again_without_asking_and_less_and_less_often() {
        let gate = Gate::new();
        gate.run(|_| fails(true)).unwrap_err();
        for pause in [1, 2, 4, 4].map(|n| FIRST_PAUSE * n) {
            // Another read tries at once, and doesn't put off the one that waits.
            gate.run(|may_ask| {
                assert!(!may_ask);
                fails(true)
            })
            .unwrap_err();
            let wait = gate.next_read().unwrap();
            assert!(wait <= pause && wait > pause / 2, "{wait:?} of {pause:?}");
            std::thread::sleep(wait);
            // Even an error that looks like a refusal: nobody was asked.
            gate.run(|may_ask| {
                assert!(!may_ask);
                fails(false)
            })
            .unwrap_err();
        }
        std::thread::sleep(LONGEST_PAUSE);
        for _ in 0..2 {
            gate.run(|may_ask| {
                assert!(!may_ask);
                Ok(())
            })
            .unwrap();
        }
    }

    #[test]
    fn a_quiet_read_never_asks_and_its_failure_is_no_refusal() {
        let gate = Gate::new();
        quietly(|| {
            gate.run(|may_ask| {
                assert!(!may_ask);
                fails(false)
            })
        })
        .unwrap_err();
        gate.run(|may_ask| {
            assert!(may_ask);
            Ok(())
        })
        .unwrap();
        assert!(gate.person_asks());
    }

    #[test]
    fn while_the_person_is_asked_quiet_reads_give_up_and_others_wait_for_the_answer() {
        let gate = Gate::new();
        let (asked, prompt) = std::sync::mpsc::channel();
        let (answer, clicked) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let first = s.spawn(|| {
                gate.run(move |_| {
                    asked.send(()).unwrap();
                    clicked.recv().unwrap();
                    fails(false)
                })
            });
            prompt.recv().unwrap();
            let started = Instant::now();
            quietly(|| gate.run::<()>(|_| panic!("read during a prompt"))).unwrap_err();
            assert!(started.elapsed() < Duration::from_secs(1));
            let second = s.spawn(|| gate.run::<()>(|_| panic!("asked a second time")));
            std::thread::sleep(Duration::from_millis(50));
            assert!(!second.is_finished());
            answer.send(()).unwrap();
            first.join().unwrap().unwrap_err();
            second.join().unwrap().unwrap_err();
        });
    }

    #[test]
    fn a_read_that_panics_gives_its_turn_back() {
        let gate = Gate::new();
        std::thread::scope(|s| {
            s.spawn(|| gate.run::<()>(|_| panic!("on purpose")))
                .join()
                .unwrap_err();
        });
        gate.run(|_| Ok(())).unwrap();
        quietly(|| gate.run(|_| Ok(()))).unwrap();
    }

    #[test]
    fn only_errors_without_a_prompt_pass_by_themselves() {
        for code in [-25291, -25308, -25315, -25320, -67585] {
            assert!(keychain_error_passes(code), "{code}");
        }
        // Cancel, a failed or refused permission, a missing or broken keychain, and the unknown.
        for code in [-128, -25293, -60005, -60006, -25294, -25295, -36, 1] {
            assert!(!keychain_error_passes(code), "{code}");
        }
    }

    /// After one brief failure, the reads that follow at launch still get their answer.
    #[test]
    fn a_brief_failure_costs_the_next_read_nothing() {
        let gate = Gate::new();
        gate.run(|_| fails(true)).unwrap_err();
        assert_eq!(gate.run(|_| Ok(7)).unwrap(), 7);
    }

    #[test]
    fn nothing_but_the_one_sentence_leaves_the_gate() {
        let gate = Gate::new();
        let prompt = gate.prompt_open();
        let behind_a_prompt = quietly(|| gate.run(|_| Ok(())));
        drop(prompt);
        let mut errors = vec![behind_a_prompt];
        errors.push(gate.run(|_| fails(true)));
        errors.push(gate.run(|_| fails(true)));
        gate.person_asks();
        errors.push(gate.run(|_| fails(false)));
        errors.push(gate.run(|_| Ok(())));
        for e in errors {
            assert_eq!(e.unwrap_err(), STORAGE_UNREADABLE);
        }
    }

    /// It is called on the main thread, so it must not wait for the prompt.
    #[test]
    fn asking_while_a_prompt_is_open_does_not_wait_for_it() {
        let gate = Gate::new();
        gate.run(|_| {
            let started = Instant::now();
            gate.person_asks();
            assert!(started.elapsed() < Duration::from_secs(1));
            fails(false)
        })
        .unwrap_err();
        // They answered the prompt after that.
        assert!(gate.refused());

        // But an answer without a prompt doesn't undo what they asked for.
        gate.person_asks();
        gate.run(|_| fails(true)).unwrap_err();
        gate.run(|_| {
            gate.person_asks();
            fails(true)
        })
        .unwrap_err();
        gate.run(|may_ask| {
            assert!(may_ask);
            Ok(())
        })
        .unwrap();
    }

    /// Whoever adds a sync command decides here whether it is something the person did.
    #[test]
    fn every_sync_command_is_either_the_person_or_the_app() {
        const PERSON: [&str; 27] = [
            "sync_signup",
            "sync_login_begin",
            "sync_login_finish",
            "sync_recover",
            "sync_change_password",
            "sync_account_switch",
            "sync_enable",
            "sync_disable",
            "sync_sign_out",
            "sync_forget_account",
            "sync_accept_device_list",
            "sync_approve_device",
            "sync_decline_device",
            "sync_remove_device",
            "sync_dismiss_added_device",
            "sync_pair_start",
            "sync_pair_compare",
            "sync_pair_add_with_biometrics",
            "sync_pair_add_with_password",
            "sync_pair_read_code",
            "sync_pair_accept",
            "sync_pair_start_as_new_device",
            "sync_paired_yes",
            "sync_paired_no",
            "sync_make_recovery_code",
            "sync_activate_recovery_code",
            "sync_dismiss_recovery_code_notice",
        ];
        // They only use the sign-in in memory.
        const AUDIO: [&str; 8] = [
            "audio_enqueue_session",
            "audio_retry_failed_uploads",
            "audio_enqueue_dictation",
            "audio_prepare_part",
            "audio_cancel_part",
            "audio_release_part",
            "audio_cache_stats",
            "audio_cache_clear",
        ];
        let lib = include_str!("lib.rs");
        assert!(lib.contains("sync::noting_the_person("));
        let commands: Vec<&str> = lib
            .lines()
            .filter_map(|l| l.trim().strip_prefix("sync::")?.strip_suffix(','))
            .filter(|c| c.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
            .collect();
        assert!(commands.len() > 40, "{commands:?}");
        for command in commands {
            let person = PERSON.contains(&command);
            let app = NOT_THE_PERSON.contains(&command) || AUDIO.contains(&command);
            assert!(person != app, "{command}: list it as one of the two");
            assert_eq!(is_the_person(command), person, "{command}");
        }
        assert!(!is_the_person("get_personal_stats"));
    }
}
