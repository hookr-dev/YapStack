use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cpal::traits::DeviceTrait;
use cpal::{ErrorKind, SampleFormat, StreamConfig, SupportedStreamConfig};
use tracing::{error, warn};

use crate::error::AudioError;
use crate::ring_buffer::AudioRingBuffer;

/// Wrapper around `cpal::Stream` that implements `Send`.
///
/// `cpal::Stream` is marked `!Send` as a cross-platform safety measure.
/// We gate this wrapper to platforms where the audio backend is known to
/// be safe for single-owner cross-thread moves:
///
/// - **macOS (CoreAudio):** Stream handle is a `CFTypeRef` — thread-safe
///   for ownership transfer. Callbacks run on a dedicated Core Audio thread.
/// - **Windows (WASAPI):** COM-based, initialized with `COINIT_MULTITHREADED`.
///   The WASAPI stream object supports cross-thread ownership.
/// - **Linux (ALSA):** `snd_pcm_t` handle is safe to move between threads
///   when not accessed concurrently (single-owner pattern).
///
/// Invariants:
/// - Single owner: held by `MicrophoneCapture` or `SystemAudioCapture`
/// - Never accessed concurrently — only moved and dropped
/// - Audio callbacks run on OS-managed threads, separate from ownership
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(crate) struct SendStream(#[allow(dead_code)] cpal::Stream);

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
compile_error!(
    "SendStream requires platform-specific safety audit. \
     See stream.rs for required invariants before adding a new target."
);

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl SendStream {
    pub(crate) fn new(stream: cpal::Stream) -> Self {
        Self(stream)
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
// SAFETY: See struct-level documentation for per-platform justification.
// Single-owner, never concurrently accessed. Only moved and dropped.
unsafe impl Send for SendStream {}

/// How long ago the first sample of this delivery was captured. `None` when the
/// timestamps make no sense: WASAPI can flag one as wrong, and cpal drops the flag.
fn capture_age(info: &cpal::InputCallbackInfo) -> Option<Duration> {
    let timestamp = info.timestamp();
    timestamp
        .callback
        .checked_duration_since(timestamp.capture)
        .filter(|age| *age < Duration::from_secs(1))
}

/// Whether the stream stopped or must be rebuilt. The rest are notices about a
/// stream that is still delivering audio.
fn ends_stream(kind: ErrorKind) -> bool {
    !matches!(
        kind,
        ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
    )
}

/// cpal's error callback. Setting `stream_error` restarts the stream, so only
/// errors that end it do. Overruns are logged on the 1st, 2nd, 4th, 8th... one:
/// they come in bursts, on the audio thread, while the machine is overloaded.
fn stream_error_handler(
    label: &'static str,
    stream_error: &Arc<AtomicBool>,
) -> impl FnMut(cpal::Error) + Send + 'static {
    let stream_error = Arc::clone(stream_error);
    let mut overruns = 0u64;
    move |err| {
        if ends_stream(err.kind()) {
            error!("{} stream error: {}", label, err);
            stream_error.store(true, Ordering::Release);
        } else if err.kind() == ErrorKind::Xrun {
            overruns += 1;
            if overruns.is_power_of_two() {
                warn!("{} stream lost some audio ({} so far)", label, overruns);
            }
        } else {
            warn!("{} stream notice: {}", label, err);
        }
    }
}

/// Builds a cpal input stream for any device + sample format combination,
/// writing audio data into the given ring buffer.
pub(crate) fn build_capture_stream(
    device: &cpal::Device,
    supported: &SupportedStreamConfig,
    stream_config: StreamConfig,
    buffer: &Arc<AudioRingBuffer>,
    error_label: &'static str,
    stream_error: &Arc<AtomicBool>,
) -> Result<cpal::Stream, AudioError> {
    let stream = match supported.sample_format() {
        SampleFormat::F32 => {
            let buf = Arc::clone(buffer);
            device.build_input_stream(
                stream_config,
                move |data: &[f32], info: &cpal::InputCallbackInfo| {
                    buf.begin_delivery(data.len(), capture_age(info));
                    buf.write(data);
                },
                stream_error_handler(error_label, stream_error),
                None,
            )
        }
        SampleFormat::I16 => {
            let buf = Arc::clone(buffer);
            device.build_input_stream(
                stream_config,
                move |data: &[i16], info: &cpal::InputCallbackInfo| {
                    buf.begin_delivery(data.len(), capture_age(info));
                    buf.write_i16(data);
                },
                stream_error_handler(error_label, stream_error),
                None,
            )
        }
        SampleFormat::U16 => {
            let buf = Arc::clone(buffer);
            device.build_input_stream(
                stream_config,
                move |data: &[u16], info: &cpal::InputCallbackInfo| {
                    buf.begin_delivery(data.len(), capture_age(info));
                    buf.write_u16(data);
                },
                stream_error_handler(error_label, stream_error),
                None,
            )
        }
        format => {
            return Err(AudioError::UnsupportedFormat(format!("{:?}", format)));
        }
    };
    stream.map_err(AudioError::stream_build)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flagged_after(kinds: &[ErrorKind]) -> bool {
        let flag = Arc::new(AtomicBool::new(false));
        let mut handler = stream_error_handler("test", &flag);
        for kind in kinds {
            handler(cpal::Error::new(*kind));
        }
        flag.load(Ordering::Acquire)
    }

    #[test]
    fn notices_about_a_running_stream_do_not_restart_it() {
        assert!(!flagged_after(&[
            ErrorKind::Xrun,
            ErrorKind::Xrun,
            ErrorKind::RealtimeDenied,
            ErrorKind::DeviceChanged,
        ]));
    }

    #[test]
    fn errors_that_end_the_stream_restart_it() {
        for kind in [
            ErrorKind::DeviceNotAvailable,
            ErrorKind::StreamInvalidated,
            ErrorKind::PermissionDenied,
            ErrorKind::BackendError,
            ErrorKind::Other,
        ] {
            assert!(flagged_after(&[ErrorKind::Xrun, kind]), "{kind:?}");
        }
    }
}
