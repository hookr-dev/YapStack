//! Live levels and the Rewind waveform for the surfaces that draw audio.
//!
//! The live stream runs only while a level-drawing surface is on screen.
//! Each surface reports itself from the place that shows or hides it, and the
//! ticker exits when the last one goes away, so nothing runs while idle. It
//! reads the capture ring buffers through their write positions, never
//! touching the capture callback.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Emitter, Manager};
use yapstack_audio::levels::{LevelEnvelope, UI_RATE_HZ};
use yapstack_audio::SharedAudioRingBuffer;

use super::audio::AudioManagerState;
use super::error::CommandError;

pub const AUDIO_LEVEL_EVENT: &str = "audio-level";

/// A surface that draws the live level while it is visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelSurface {
    DictationOverlay,
    TrayPanel,
    /// The ambient notch or pill, while its face draws live levels.
    Ambient,
}

impl LevelSurface {
    fn bit(self) -> u8 {
        match self {
            Self::DictationOverlay => 1,
            Self::TrayPanel => 2,
            Self::Ambient => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LevelSource {
    Mic,
    System,
}

/// Payload of [`AUDIO_LEVEL_EVENT`]: one source's smoothed level, sampled at
/// [`UI_RATE_HZ`]. `seq` counts up per source while the stream runs.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct AudioLevel {
    pub source: LevelSource,
    pub level: f32,
    pub seq: u32,
}

/// Which surfaces are visible, and whether the ticker is running.
#[derive(Default)]
pub struct LevelStream(Mutex<Demand>);

#[derive(Default)]
struct Demand {
    visible: u8,
    running: bool,
}

/// Records that `surface` was shown or hidden, starting the ticker on the
/// first visible surface.
pub fn set_surface_visible(app: &AppHandle, surface: LevelSurface, visible: bool) {
    let stream = app.state::<LevelStream>();
    let Ok(mut demand) = stream.0.lock() else {
        return;
    };
    if visible {
        demand.visible |= surface.bit();
    } else {
        demand.visible &= !surface.bit();
    }
    if demand.visible != 0 && !demand.running {
        demand.running = true;
        tauri::async_runtime::spawn(tick(app.clone()));
    }
}

/// Exits once no surface is visible. Checking and clearing `running` under
/// the same lock as [`set_surface_visible`] means a surface shown during the
/// exit always finds either this ticker still running or none.
async fn tick(app: AppHandle) {
    let mut interval = tokio::time::interval(Duration::from_secs(1) / UI_RATE_HZ);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let audio = app.state::<AudioManagerState>().inner().clone();
    let mut meters = [
        Meter::new(LevelSource::Mic),
        Meter::new(LevelSource::System),
    ];
    loop {
        interval.tick().await;
        {
            let stream = app.state::<LevelStream>();
            let Ok(mut demand) = stream.0.lock() else {
                return;
            };
            if demand.visible == 0 {
                demand.running = false;
                return;
            }
        }
        let buffers = {
            let manager = audio.lock().await;
            let status = manager.status();
            [
                manager.mic_buffer().filter(|_| status.mic_active).cloned(),
                manager
                    .system_buffer()
                    .filter(|_| status.system_audio_active)
                    .cloned(),
            ]
        };
        for (meter, buffer) in meters.iter_mut().zip(buffers) {
            if let Some(level) = meter.read(buffer) {
                let _ = app.emit(AUDIO_LEVEL_EVENT, level);
            }
        }
    }
}

/// One source's envelope and read position in its current ring buffer.
struct Meter {
    source: LevelSource,
    buffer: Option<SharedAudioRingBuffer>,
    read_pos: usize,
    envelope: LevelEnvelope,
    seq: u32,
}

impl Meter {
    fn new(source: LevelSource) -> Self {
        Self {
            source,
            buffer: None,
            read_pos: 0,
            envelope: LevelEnvelope::new(),
            seq: 0,
        }
    }

    /// Folds in what the source captured since the last tick. A new buffer
    /// (capture restarted) starts from its current position and a fresh
    /// envelope; no buffer (source stopped) emits nothing.
    fn read(&mut self, buffer: Option<SharedAudioRingBuffer>) -> Option<AudioLevel> {
        let Some(buffer) = buffer else {
            self.buffer = None;
            return None;
        };
        let write_pos = buffer.samples_written();
        if !self
            .buffer
            .as_ref()
            .is_some_and(|b| Arc::ptr_eq(b, &buffer))
        {
            self.read_pos = write_pos;
            self.envelope = LevelEnvelope::new();
            self.buffer = Some(buffer);
            return None;
        }
        let fresh = write_pos.saturating_sub(self.read_pos);
        let rms = buffer.rms_energy_since(self.read_pos, fresh).unwrap_or(0.0);
        let samples_per_sec = buffer.sample_rate() as f32 * f32::from(buffer.channels());
        let secs = if fresh == 0 {
            1.0 / UI_RATE_HZ as f32
        } else {
            fresh as f32 / samples_per_sec
        };
        self.read_pos = write_pos;
        self.seq = self.seq.wrapping_add(1);
        Some(AudioLevel {
            source: self.source,
            level: self.envelope.update(rms, secs),
            seq: self.seq,
        })
    }
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct RewindWaveformDto {
    /// Peak levels (0..1), oldest first. Mic and system audio merge by
    /// taking the louder of the two in each bin.
    pub bins: Vec<f32>,
    /// Seconds of audio the bins span.
    pub seconds: f32,
}

/// Bin counts above this are wider than any strip draws.
const MAX_WAVEFORM_BINS: u32 = 2048;

/// The audio Rewind holds, reduced to `bins` peak levels for a waveform.
/// Empty when nothing has been captured.
#[tauri::command]
#[specta::specta]
pub async fn get_rewind_waveform(
    state: tauri::State<'_, AudioManagerState>,
    bins: u32,
) -> Result<RewindWaveformDto, CommandError> {
    if bins == 0 || bins > MAX_WAVEFORM_BINS {
        return Err(CommandError::InvalidInput {
            message: format!("bins must be between 1 and {MAX_WAVEFORM_BINS}, got {bins}"),
        });
    }
    let buffers: Vec<SharedAudioRingBuffer> = {
        let manager = state.lock().await;
        [manager.mic_buffer(), manager.system_buffer()]
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    };
    tauri::async_runtime::spawn_blocking(move || rewind_waveform(&buffers, bins as usize))
        .await
        .map_err(|e| CommandError::Internal {
            message: e.to_string(),
        })
}

/// Each buffer covers the same span, the longest any of them holds, so bin
/// `i` is the same moment in every source.
fn rewind_waveform(buffers: &[SharedAudioRingBuffer], bins: usize) -> RewindWaveformDto {
    let seconds = buffers
        .iter()
        .map(|b| b.info().available_seconds)
        .fold(0.0f32, f32::max);
    if seconds <= 0.0 {
        return RewindWaveformDto {
            bins: Vec::new(),
            seconds,
        };
    }
    let mut merged = vec![0.0f32; bins];
    for buffer in buffers {
        let window =
            (seconds * buffer.sample_rate() as f32 * f32::from(buffer.channels())) as usize;
        for (bin, level) in merged.iter_mut().zip(buffer.waveform_summary(window, bins)) {
            *bin = bin.max(level);
        }
    }
    RewindWaveformDto {
        bins: merged,
        seconds,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapstack_audio::AudioRingBuffer;

    fn ring(sample_rate: u32, samples: &[f32]) -> SharedAudioRingBuffer {
        let ring = Arc::new(AudioRingBuffer::new(
            sample_rate as usize * 10,
            sample_rate,
            1,
        ));
        ring.write(samples);
        ring
    }

    #[test]
    fn meter_starts_at_the_write_position_then_reports_each_tick() {
        let buffer = ring(16000, &[1.0; 1600]);
        let mut meter = Meter::new(LevelSource::Mic);
        assert!(meter.read(Some(buffer.clone())).is_none());

        buffer.write(&[0.5; 1600]);
        let first = meter.read(Some(buffer.clone())).unwrap();
        assert_eq!(first.seq, 1);
        assert!(first.level > 0.0);

        let silent = meter.read(Some(buffer)).unwrap();
        assert_eq!(silent.seq, 2);
        assert!(silent.level < first.level, "no new audio decays the level");
    }

    #[test]
    fn meter_restarts_on_a_new_buffer_and_goes_quiet_without_one() {
        let mut meter = Meter::new(LevelSource::System);
        meter.read(Some(ring(16000, &[])));
        assert!(meter.read(None).is_none());
        assert!(meter.read(Some(ring(16000, &[0.3; 160]))).is_none());
    }

    #[test]
    fn rewind_waveform_aligns_sources_of_different_lengths_at_the_newest_audio() {
        let long = ring(1000, &[0.0; 4000]);
        let short = ring(2000, &[1.0; 2000]);
        let waveform = rewind_waveform(&[long, short], 4);
        assert_eq!(waveform.seconds, 4.0);
        assert_eq!(waveform.bins, vec![0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn rewind_waveform_is_empty_before_anything_is_captured() {
        let waveform = rewind_waveform(&[ring(16000, &[])], 8);
        assert!(waveform.bins.is_empty());
        assert_eq!(waveform.seconds, 0.0);
    }
}
