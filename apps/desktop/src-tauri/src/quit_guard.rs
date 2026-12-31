//! Quitting asks first only while it could lose a recording: when a session
//! is recording or still saving. Every quit (⌘Q, the tray menu, the panel)
//! arrives as `RunEvent::ExitRequested`, so this is the one place that
//! decides. Once the user confirms, the app waits for the session to finish
//! saving and then quits by itself.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Emitter, ExitRequestApi, Listener, Manager};

use crate::commands::presence::Session;

/// Rust asks the main window to confirm a quit.
pub const CONFIRM_EVENT: &str = "app:confirm-quit";
/// The main window says the user confirmed; quit once nothing is saving.
pub const CONFIRMED_EVENT: &str = "app:quit-confirmed";

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Allow,
    Ask,
    Wait,
}

fn decide(busy: bool, confirmed: bool) -> Decision {
    match (busy, confirmed) {
        (false, _) => Decision::Allow,
        (true, false) => Decision::Ask,
        (true, true) => Decision::Wait,
    }
}

#[derive(Default)]
pub struct QuitGuard {
    busy: AtomicBool,
    confirmed: AtomicBool,
}

impl QuitGuard {
    /// Records the session truth the presence loop just read, and finishes a
    /// confirmed quit once the session is done saving.
    pub fn observe(&self, app: &AppHandle, session: Session) {
        let busy = session != Session::None;
        self.busy.store(busy, Ordering::SeqCst);
        if !busy && self.confirmed.load(Ordering::SeqCst) {
            app.exit(0);
        }
    }

    /// Whether a session is recording or saving.
    #[cfg(feature = "sync")]
    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    fn confirm(&self, app: &AppHandle) {
        self.confirmed.store(true, Ordering::SeqCst);
        if !self.busy.load(Ordering::SeqCst) {
            app.exit(0);
        }
    }

    /// Returns whether the exit may go ahead.
    pub fn on_exit_requested(&self, app: &AppHandle, api: &ExitRequestApi) -> bool {
        let decision = decide(
            self.busy.load(Ordering::SeqCst),
            self.confirmed.load(Ordering::SeqCst),
        );
        match decision {
            Decision::Allow => return true,
            Decision::Ask => {
                crate::show_main_window(app);
                let _ = app.emit(CONFIRM_EVENT, ());
            }
            Decision::Wait => {}
        }
        api.prevent_exit();
        false
    }
}

pub fn install(app: &AppHandle) {
    let handle = app.clone();
    app.listen_any(CONFIRMED_EVENT, move |_| {
        handle.state::<QuitGuard>().confirm(&handle);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_only_while_a_session_is_recording_or_saving() {
        assert_eq!(decide(false, false), Decision::Allow);
        assert_eq!(decide(true, false), Decision::Ask);
    }

    #[test]
    fn a_confirmed_quit_waits_for_saving_then_goes_through() {
        assert_eq!(decide(true, true), Decision::Wait);
        assert_eq!(decide(false, true), Decision::Allow);
    }
}
