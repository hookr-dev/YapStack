//! Stand-in for the audio devices, so tests can fail and recover streams
//! without opening a microphone or the system-audio loopback.

use std::sync::Mutex;

use crate::error::AudioError;

struct State {
    default_id: String,
    failing_opens: usize,
    opens: Vec<Option<String>>,
}

/// One side's devices (microphones or outputs). Every open succeeds, on the
/// asked-for device or else the default, unless told to fail.
pub struct FakeDevices(Mutex<State>);

impl FakeDevices {
    pub fn new(default_id: &str) -> Self {
        Self(Mutex::new(State {
            default_id: default_id.to_string(),
            failing_opens: 0,
            opens: Vec::new(),
        }))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().expect("fake devices poisoned")
    }

    pub fn set_default(&self, id: &str) {
        self.state().default_id = id.to_string();
    }

    pub fn default_id(&self) -> String {
        self.state().default_id.clone()
    }

    /// Makes the next `count` opens fail, in place of any set before.
    pub fn fail_next_opens(&self, count: usize) {
        self.state().failing_opens = count;
    }

    /// The device each open so far asked for, `None` being the default.
    pub fn opens(&self) -> Vec<Option<String>> {
        self.state().opens.clone()
    }

    pub(crate) fn open(&self, device_id: Option<&str>) -> Result<String, AudioError> {
        let mut state = self.state();
        state.opens.push(device_id.map(str::to_string));
        if state.failing_opens > 0 {
            state.failing_opens -= 1;
            return Err(AudioError::StreamBuild("Illegal operation".into()));
        }
        Ok(device_id.unwrap_or(&state.default_id).to_string())
    }
}
