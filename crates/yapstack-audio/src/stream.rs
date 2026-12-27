use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cpal::traits::DeviceTrait;
use cpal::{SampleFormat, StreamConfig, SupportedStreamConfig};
use tracing::error;

use crate::capture_times::CaptureClock;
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
fn capture_age(timestamp: &cpal::InputStreamTimestamp) -> Option<Duration> {
    timestamp
        .callback
        .duration_since(&timestamp.capture)
        .filter(|age| *age < Duration::from_secs(1))
}

/// When the first sample of this delivery was captured, in nanoseconds of the
/// clock every stream on this system is stamped with. `None` when the timestamp
/// can't be right.
///
/// macOS: cpal's `callback` is the `mHostTime` Core Audio passes with the audio,
/// the time its first frame was acquired. cpal's `capture` is that minus one
/// device buffer, so it is too early by an amount that differs per device.
/// Windows: `capture` is WASAPI's time for the first frame, and `callback` is
/// read just after, which is what makes a bad `capture` recognisable.
fn first_sample_time(timestamp: &cpal::InputStreamTimestamp) -> Option<u64> {
    let first = if cfg!(target_os = "macos") {
        timestamp.callback
    } else {
        capture_age(timestamp)?;
        timestamp.capture
    };
    let since_clock_start = first.duration_since(&cpal::StreamInstant::new(0, 0))?;
    u64::try_from(since_clock_start.as_nanos())
        .ok()
        .filter(|&nanos| nanos > 0)
}

/// What one stream's audio callback does with each delivery.
struct StreamWriter {
    buffer: Arc<AudioRingBuffer>,
    clock: CaptureClock,
}

impl StreamWriter {
    fn new(buffer: &Arc<AudioRingBuffer>) -> Self {
        Self {
            buffer: Arc::clone(buffer),
            clock: CaptureClock::default(),
        }
    }

    /// `write` stores the `len` samples and returns the first one's position.
    fn deliver(
        &mut self,
        len: usize,
        info: &cpal::InputCallbackInfo,
        write: impl FnOnce(&AudioRingBuffer) -> usize,
    ) {
        let timestamp = info.timestamp();
        self.buffer.begin_delivery(len, capture_age(&timestamp));
        let pos = write(&self.buffer);
        self.clock.delivered(
            self.buffer.capture_time_log(),
            pos,
            len,
            first_sample_time(&timestamp),
        );
    }
}

/// Builds a cpal input stream for any device + sample format combination,
/// writing audio data into the given ring buffer.
pub(crate) fn build_capture_stream(
    device: &cpal::Device,
    supported: &SupportedStreamConfig,
    stream_config: &StreamConfig,
    buffer: &Arc<AudioRingBuffer>,
    error_label: &'static str,
    stream_error: &Arc<AtomicBool>,
) -> Result<cpal::Stream, AudioError> {
    let stream = match supported.sample_format() {
        SampleFormat::F32 => {
            let mut writer = StreamWriter::new(buffer);
            let err_flag = Arc::clone(stream_error);
            device.build_input_stream(
                stream_config,
                move |data: &[f32], info: &cpal::InputCallbackInfo| {
                    writer.deliver(data.len(), info, |buf| buf.write(data));
                },
                move |err| {
                    error!("{} stream error: {}", error_label, err);
                    err_flag.store(true, Ordering::Release);
                },
                None,
            )?
        }
        SampleFormat::I16 => {
            let mut writer = StreamWriter::new(buffer);
            let err_flag = Arc::clone(stream_error);
            device.build_input_stream(
                stream_config,
                move |data: &[i16], info: &cpal::InputCallbackInfo| {
                    writer.deliver(data.len(), info, |buf| buf.write_i16(data));
                },
                move |err| {
                    error!("{} stream error: {}", error_label, err);
                    err_flag.store(true, Ordering::Release);
                },
                None,
            )?
        }
        SampleFormat::U16 => {
            let mut writer = StreamWriter::new(buffer);
            let err_flag = Arc::clone(stream_error);
            device.build_input_stream(
                stream_config,
                move |data: &[u16], info: &cpal::InputCallbackInfo| {
                    writer.deliver(data.len(), info, |buf| buf.write_u16(data));
                },
                move |err| {
                    error!("{} stream error: {}", error_label, err);
                    err_flag.store(true, Ordering::Release);
                },
                None,
            )?
        }
        format => {
            return Err(AudioError::UnsupportedFormat(format!("{:?}", format)));
        }
    };
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture_times::{matching_stretch, NoMatch};
    use cpal::{InputCallbackInfo, InputStreamTimestamp, StreamInstant};

    const MS: u64 = 1_000_000;

    fn instant(nanos: u64) -> StreamInstant {
        StreamInstant::new(
            (nanos / 1_000_000_000) as i64,
            (nanos % 1_000_000_000) as u32,
        )
    }

    /// What cpal 0.17.3 reports for audio whose first frame was captured at
    /// `first`, on the platform the test runs on.
    fn stamped(first: u64) -> InputCallbackInfo {
        InputCallbackInfo::new(if cfg!(target_os = "macos") {
            InputStreamTimestamp {
                callback: instant(first),
                capture: instant(first - 11 * MS),
            }
        } else {
            InputStreamTimestamp {
                callback: instant(first + 10 * MS),
                capture: instant(first),
            }
        })
    }

    #[test]
    fn the_first_samples_time_comes_from_the_field_that_holds_it() {
        let first = 90_000 * 1_000 * MS + 123;
        assert_eq!(first_sample_time(&stamped(first).timestamp()), Some(first));
        let never = InputStreamTimestamp {
            callback: instant(0),
            capture: instant(0),
        };
        assert_eq!(first_sample_time(&never), None);
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn a_capture_time_far_from_its_callback_is_rejected() {
        for (capture, callback) in [(1, 90_000_000), (90_000_000, 1), (90_000, 91_000)] {
            let timestamp = InputStreamTimestamp {
                callback: instant(callback * MS),
                capture: instant(capture * MS),
            };
            assert_eq!(first_sample_time(&timestamp), None);
        }
    }

    #[test]
    fn deliveries_in_any_format_carry_their_time_into_the_buffer() {
        const START: u64 = 90_000_000 * MS;
        // Longer than the integer formats' scratch buffer.
        const FRAMES: usize = 960;
        let mic = Arc::new(AudioRingBuffer::with_duration(10.0, 48_000, 1));
        let system = Arc::new(AudioRingBuffer::with_duration(10.0, 48_000, 2));
        let mut mic_writer = StreamWriter::new(&mic);
        let mut system_writer = StreamWriter::new(&system);
        for n in 0..200 {
            let at = START + n * 20 * MS;
            mic_writer.deliver(FRAMES, &stamped(at), |b| b.write_i16(&[9; FRAMES]));
            system_writer.deliver(FRAMES * 2, &stamped(at + 100 * MS), |b| {
                b.write_u16(&[9; FRAMES * 2])
            });
        }
        let matched = matching_stretch(
            &mic.capture_times(),
            48_000..96_000,
            &system.capture_times(),
        );
        assert_eq!(matched.unwrap().range, 86_400..182_400);

        // A restarted stream writes on in the same buffer, with a new writer.
        let restarted = mic.samples_written();
        let mut mic_writer = StreamWriter::new(&mic);
        for n in 200..250 {
            mic_writer.deliver(FRAMES, &stamped(START + n * 20 * MS + 3 * MS), |b| {
                b.write(&[0.1; FRAMES])
            });
        }
        assert_eq!(
            matching_stretch(
                &mic.capture_times(),
                restarted - 48_000..restarted + 9_600,
                &system.capture_times()
            ),
            Err(NoMatch::Interrupted)
        );
    }
}
