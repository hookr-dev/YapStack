//! When the password storage may be read, and when a read may ask the person.
//!
//! On a Mac each read of the keychain can bring up a system prompt: to allow the app, or to
//! unlock the keychain. The status poll and the start of sync read on their own, so without this
//! a person who clicked Deny would be asked again every few seconds.

use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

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

/// Why a read gave no answer.
pub(super) struct ReadError {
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
    /// Reads may ask the person.
    Open,
    /// The last read that was allowed to ask failed in a way that passes. Reads don't ask.
    Waiting { next: Instant, pause: Duration },
    /// The person refused. Nothing is read until they ask for it.
    Refused,
}

pub(super) struct Gate(Mutex<(State, bool)>);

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
        Self(Mutex::new((State::Open, false)))
    }

    fn lock(&self) -> MutexGuard<'_, (State, bool)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The turn, or `None` if it isn't free soon.
    fn lock_soon(&self) -> Option<MutexGuard<'_, (State, bool)>> {
        let until = Instant::now() + QUIET_TURN;
        loop {
            match self.0.try_lock() {
                Ok(turn) => return Some(turn),
                Err(TryLockError::Poisoned(e)) => return Some(e.into_inner()),
                Err(TryLockError::WouldBlock) if Instant::now() >= until => return None,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    }

    /// Runs `read`, telling it whether it may ask the person. One read at a time: the others wait
    /// for the answer to a prompt instead of bringing up their own.
    pub(super) fn read<T>(
        &self,
        read: impl FnOnce(bool) -> Result<T, ReadError>,
    ) -> Result<T, String> {
        let quiet = QUIET.try_with(|quiet| *quiet).unwrap_or(false);
        let mut gate = if quiet {
            self.lock_soon()
                .ok_or("another read is waiting for the person")?
        } else {
            self.lock()
        };
        let may_ask = match gate.0 {
            State::Refused => return Err("the person refused it earlier".into()),
            State::Waiting { next, .. } if Instant::now() < next => {
                return Err("it couldn't be read a moment ago".into());
            }
            State::Waiting { .. } => false,
            State::Open => !quiet,
        };
        let answer = read(may_ask);
        let wait = |pause| State::Waiting {
            next: Instant::now() + pause,
            pause,
        };
        gate.0 = match (&answer, gate.0) {
            (Ok(_), State::Waiting { next, .. }) => State::Waiting {
                next,
                pause: FIRST_PAUSE,
            },
            (Err(_), State::Waiting { pause, .. }) => wait(longer(pause)),
            (Err(e), State::Open) if may_ask && e.passes => wait(FIRST_PAUSE),
            (Err(_), State::Open) if may_ask => State::Refused,
            (_, state) => state,
        };
        gate.1 |= answer.is_err();
        answer.map_err(|e| e.text)
    }

    /// Keeps reads out while something is written: a read that may not ask switches prompts off
    /// for the whole app.
    #[cfg(any(test, all(not(debug_assertions), target_os = "macos")))]
    pub(super) fn writing(&self) -> impl Drop + '_ {
        self.lock()
    }

    /// The person asked for something that needs the storage, so it may ask them again. Says
    /// whether a read failed since the last time.
    pub(super) fn person_asks(&self) -> bool {
        std::mem::replace(&mut *self.lock(), (State::Open, false)).1
    }

    /// How long until the storage is read again by itself, or `None` after a refusal.
    pub(super) fn next_read(&self) -> Option<Duration> {
        match self.lock().0 {
            State::Open => Some(Duration::ZERO),
            State::Waiting { next, .. } => Some(next.saturating_duration_since(Instant::now())),
            State::Refused => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fails(passes: bool) -> Result<(), ReadError> {
        Err(ReadError {
            passes,
            text: "no".into(),
        })
    }

    #[test]
    fn a_refusal_is_final_until_the_person_asks() {
        let gate = Gate::new();
        gate.read(|may_ask| {
            assert!(may_ask);
            fails(false)
        })
        .unwrap_err();
        assert!(gate.next_read().is_none());
        std::thread::sleep(LONGEST_PAUSE);
        gate.read::<()>(|_| panic!("read again after a refusal"))
            .unwrap_err();
        assert!(gate.person_asks());
        gate.read(|may_ask| {
            assert!(may_ask);
            Ok(())
        })
        .unwrap();
        assert!(!gate.person_asks());
    }

    #[test]
    fn an_error_that_passes_is_read_again_without_asking_and_less_and_less_often() {
        let gate = Gate::new();
        gate.read(|_| fails(true)).unwrap_err();
        for pause in [1, 2, 4, 4].map(|n| FIRST_PAUSE * n) {
            gate.read::<()>(|_| panic!("read before the pause was over"))
                .unwrap_err();
            let wait = gate.next_read().unwrap();
            assert!(wait <= pause && wait > pause / 2, "{wait:?} of {pause:?}");
            std::thread::sleep(wait);
            // Even an error that looks like a refusal: nobody was asked.
            gate.read(|may_ask| {
                assert!(!may_ask);
                fails(false)
            })
            .unwrap_err();
        }
        std::thread::sleep(LONGEST_PAUSE);
        for _ in 0..2 {
            gate.read(|may_ask| {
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
            gate.read(|may_ask| {
                assert!(!may_ask);
                fails(false)
            })
        })
        .unwrap_err();
        gate.read(|may_ask| {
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
                gate.read(move |_| {
                    asked.send(()).unwrap();
                    clicked.recv().unwrap();
                    fails(false)
                })
            });
            prompt.recv().unwrap();
            let started = Instant::now();
            quietly(|| gate.read::<()>(|_| panic!("read during a prompt"))).unwrap_err();
            assert!(started.elapsed() < Duration::from_secs(1));
            let second = s.spawn(|| gate.read::<()>(|_| panic!("asked a second time")));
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
            s.spawn(|| gate.read::<()>(|_| panic!("on purpose")))
                .join()
                .unwrap_err();
        });
        gate.read(|_| Ok(())).unwrap();
        quietly(|| gate.read(|_| Ok(()))).unwrap();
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
}
