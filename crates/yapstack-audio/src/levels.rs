//! Turns audio into the 0..1 levels and waveforms every level-drawing
//! surface shows. The iPhone app mirrors these constants and functions in
//! Swift; `tests/fixtures/level-vectors.json` is the contract both sides
//! test against, so change the two together.

/// Quietest level drawn above zero, in dBFS. Levels map linearly from here
/// to 0 dBFS.
pub const FLOOR_DB: f32 = -60.0;
/// Seconds for the envelope to cover 63% of a rise.
pub const ATTACK_SECS: f32 = 0.060;
/// Seconds for the envelope to cover 63% of a fall.
pub const RELEASE_SECS: f32 = 0.180;
/// How often a live level is sampled for display.
pub const UI_RATE_HZ: u32 = 15;

/// Maps a linear amplitude (an RMS or a peak, 1.0 = full scale) to 0..1:
/// `FLOOR_DB` and below are 0, 0 dBFS and above are 1, linear in dB between.
pub fn level_from_amplitude(amplitude: f32) -> f32 {
    if amplitude <= 0.0 || amplitude.is_nan() {
        return 0.0;
    }
    let db = 20.0 * amplitude.log10();
    ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
}

/// Root mean square of `samples`, or 0 when empty.
pub fn rms(samples: impl IntoIterator<Item = f32>) -> f32 {
    let (sum, count) = samples
        .into_iter()
        .fold((0.0f64, 0usize), |(sum, count), s| {
            (sum + f64::from(s) * f64::from(s), count + 1)
        });
    if count == 0 {
        return 0.0;
    }
    (sum / count as f64).sqrt() as f32
}

/// A smoothed live level. Each frame's RMS moves the level toward that
/// frame's mapped level with a one-pole filter: the attack time constant
/// while rising, the release one while falling. Starts at 0.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LevelEnvelope {
    level: f32,
}

impl LevelEnvelope {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one frame: its RMS and how many seconds of audio it covers.
    /// Returns the new level.
    pub fn update(&mut self, rms: f32, frame_secs: f32) -> f32 {
        let target = level_from_amplitude(rms);
        let tau = if target > self.level {
            ATTACK_SECS
        } else {
            RELEASE_SECS
        };
        let alpha = 1.0 - (-frame_secs.max(0.0) / tau).exp();
        self.level += (target - self.level) * alpha;
        self.level
    }
}

/// Reduces `len` samples to `bins` peak levels, in one pass over `samples`
/// and one allocation (the result). Bin `i` covers samples
/// `[i * len / bins, (i + 1) * len / bins)` and holds the mapped level of the
/// largest absolute sample in it. When `len < bins`, bins without a sample
/// are 0. `samples` must yield exactly `len` items.
pub fn waveform_summary(
    samples: impl IntoIterator<Item = f32>,
    len: usize,
    bins: usize,
) -> Vec<f32> {
    let mut peaks = vec![0.0f32; bins];
    if bins == 0 || len == 0 {
        return peaks;
    }
    let mut bin = 0;
    let mut bin_end = next_edge(0, len, bins);
    for (index, sample) in samples.into_iter().enumerate() {
        while index >= bin_end {
            bin += 1;
            bin_end = next_edge(bin, len, bins);
        }
        let magnitude = sample.abs();
        if magnitude > peaks[bin] {
            peaks[bin] = magnitude;
        }
    }
    for peak in &mut peaks {
        *peak = level_from_amplitude(*peak);
    }
    peaks
}

/// One past the last sample index of bin `bin`.
fn next_edge(bin: usize, len: usize, bins: usize) -> usize {
    (bin + 1) * len / bins
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_is_linear_in_db_between_the_floor_and_full_scale() {
        assert_eq!(level_from_amplitude(0.0), 0.0);
        assert_eq!(level_from_amplitude(1.0), 1.0);
        assert_eq!(level_from_amplitude(4.0), 1.0);
        assert_eq!(level_from_amplitude(0.0001), 0.0);
        assert!((level_from_amplitude(0.1) - 2.0 / 3.0).abs() < 1e-6);
        assert!((level_from_amplitude(0.001) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn envelope_rises_faster_than_it_falls() {
        let frame = 1.0 / UI_RATE_HZ as f32;
        let mut env = LevelEnvelope::new();
        let rise = env.update(1.0, frame);
        let mut env = LevelEnvelope { level: 1.0 };
        let fall = 1.0 - env.update(0.0, frame);
        assert!(rise > fall, "rise {rise} should beat fall {fall}");
    }

    #[test]
    fn summary_bins_cover_every_sample_once() {
        let samples: Vec<f32> = (0..10).map(|i| if i == 9 { 1.0 } else { 0.0 }).collect();
        let peaks = waveform_summary(samples.iter().copied(), samples.len(), 3);
        assert_eq!(peaks, vec![0.0, 0.0, 1.0]);
    }

    #[test]
    fn summary_with_more_bins_than_samples_leaves_gaps_silent() {
        let peaks = waveform_summary([1.0, 1.0], 2, 4);
        assert_eq!(peaks, vec![0.0, 1.0, 0.0, 1.0]);
    }
}
