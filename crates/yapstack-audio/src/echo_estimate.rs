//! Measures how much of the system audio is in the mic, and how late.
//!
//! Not real-time: it allocates and takes a few tens of milliseconds.

use realfft::num_complex::Complex32;
use realfft::RealFftPlanner;

/// Both tracks are compared at this rate. Speech and laptop speakers have
/// little above 8 kHz.
const RATE: usize = 16_000;
/// Delays looked for. Negative ones are the user's own voice coming back in the
/// system audio.
const MIN_DELAY: isize = -(RATE as isize) / 5;
const MAX_DELAY: isize = RATE as isize / 2;
/// Hum, rumble and what little is left near half the rate are ignored.
const BAND_HZ: std::ops::Range<usize> = 150..7_500;

/// Sound can't reach the mic before it is played, so an echo's true delay is
/// above zero. This much below zero still counts as one, because the capture
/// times it is measured from may be off: 1 ms of jitter in each track. That is
/// an expected figure, not yet measured on devices. A larger error turns a very
/// short echo into [`EchoCheck::MicInSystemAudio`], which leaves the user's
/// audio alone.
const NEGATIVE_MARGIN_SECONDS: f32 = 0.002;

/// Long enough to keep two thirds of a frame shared at the largest delay.
const SEARCH_FRAME: usize = 16_384;
/// Long enough to hold most of a room's reverberation.
const SHARE_FRAME: usize = 4_096;
/// System audio quieter than this (-70 dBFS) counts as silence.
const SILENCE_POWER: f32 = 1e-7;
const MIN_ACTIVE_FRAMES: usize = 3;

/// How far the best delay must stand out from the others. Over 60 synthetic
/// pairs of each kind, unrelated tracks reached 6 when the user spoke and 10 when
/// both held music.
const MIN_CLARITY: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EchoCheck {
    /// Too little system audio to tell; needs about 3 s of it.
    NotEnoughSystemAudio,
    /// No delay stood out. Not proof that there is no echo: under the user's own
    /// voice, 10 s of recorded speech gave away 62 of 100 echoes at -20 dB.
    /// Longer stretches find more (98 of 100 in 60 s), with no more false ones.
    NoneDetected,
    /// The strongest match is system audio that comes *after* the mic: the system
    /// track is carrying the user's own voice, as with mic monitoring or a call
    /// that sends it back. Taking the system audio out of the mic would take the
    /// user out.
    ///
    /// Only the measured delay tells this from an echo. A return within
    /// [`NEGATIVE_MARGIN_SECONDS`] looks like an echo, and so does any return
    /// that is quicker than a delay the mic doesn't report.
    MicInSystemAudio {
        /// How much later than the mic the system track has the user's voice.
        lag_seconds: f32,
        /// As [`Echo::clarity`].
        clarity: f32,
    },
    Echo(Echo),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Echo {
    /// How much later than its matched position the system audio is in the mic.
    /// Speaker and room delay, plus whatever the devices didn't report.
    pub delay_seconds: f32,
    /// Part of the mic's power that is system audio, 0 to 1. Falls while the
    /// user talks too.
    pub mic_share: f32,
    /// Power of the system audio in the mic over its power in the system track.
    /// Stays about the same while the user talks.
    pub leak_gain: f32,
    /// How far the delay stands out from every other, in standard deviations.
    pub clarity: f32,
}

/// Looks for `system` in `mic`: mono samples of the same stretch of time, such
/// as a range and its [`crate::capture_times::matching_stretch`]. The rates may
/// differ, because each track is laid over the same stretch.
pub fn check_for_echo(mic: &[f32], mic_rate: u32, system: &[f32]) -> EchoCheck {
    let len = (mic.len() as u64 * RATE as u64 / mic_rate.max(1) as u64) as usize;
    let mic = resample_to_len(mic, len);
    let system = resample_to_len(system, len);

    let Some((delay, clarity)) = find_delay(&mic, &system) else {
        return EchoCheck::NotEnoughSystemAudio;
    };
    if clarity < MIN_CLARITY {
        return EchoCheck::NoneDetected;
    }
    let delay_seconds = delay as f32 / RATE as f32;
    if delay_seconds < -NEGATIVE_MARGIN_SECONDS {
        return EchoCheck::MicInSystemAudio {
            lag_seconds: -delay_seconds,
            clarity,
        };
    }
    let (mic_share, leak_gain) = measure_share(&mic, &system, delay);
    EchoCheck::Echo(Echo {
        delay_seconds,
        mic_share,
        leak_gain,
        clarity,
    })
}

/// Generalised cross-correlation: the delay at which the most frequencies agree,
/// so that loud ones don't decide it alone. Returns it with its clarity, or
/// `None` with too little system audio.
fn find_delay(mic: &[f32], system: &[f32]) -> Option<(isize, f32)> {
    // Centres the search range on zero, so both ends share as much audio.
    let centre = (MIN_DELAY + MAX_DELAY) / 2;
    let reach = (MAX_DELAY - centre) as usize;
    let spectra = Spectra::collect(mic, system, centre, SEARCH_FRAME);
    if spectra.frames < MIN_ACTIVE_FRAMES {
        return None;
    }

    // Keeps bins that hold next to nothing from counting as much as the rest.
    let floor = 1e-3 * mean(&spectra.mic) * mean(&spectra.system);
    let mut weighted = vec![Complex32::default(); SEARCH_FRAME / 2 + 1];
    for bin in band(SEARCH_FRAME) {
        let power = spectra.mic[bin] * spectra.system[bin];
        weighted[bin] = spectra.cross[bin] / (power + floor).sqrt().max(f32::MIN_POSITIVE);
    }
    let inverse = RealFftPlanner::<f32>::new().plan_fft_inverse(SEARCH_FRAME);
    let mut correlation = inverse.make_output_vec();
    inverse
        .process(&mut weighted, &mut correlation)
        .expect("buffers come from the plan");

    let at = |lag: isize| correlation[lag.rem_euclid(SEARCH_FRAME as isize) as usize].abs();
    let lags = -(reach as isize)..=reach as isize;
    let best = lags.clone().max_by(|&a, &b| at(a).total_cmp(&at(b)))?;
    // A real echo is spread over a few milliseconds by the room.
    let beside = RATE as isize / 50;
    let others = lags.filter(|lag| (lag - best).abs() > beside);
    let (sum, count) = others.fold((0.0, 0), |(sum, n), lag| (sum + at(lag).powi(2), n + 1));
    let spread = (sum / count as f32).sqrt();
    Some((best + centre, at(best) / spread.max(f32::MIN_POSITIVE)))
}

/// Share of the mic's power that follows the system audio at `delay`, and that
/// power over the system audio's.
fn measure_share(mic: &[f32], system: &[f32], delay: isize) -> (f32, f32) {
    let spectra = Spectra::collect(mic, system, delay, SHARE_FRAME);
    let (mut leaked, mut mic_power, mut system_power) = (0.0, 0.0, 0.0);
    for bin in band(SHARE_FRAME) {
        // Each frame agrees with itself by chance alone. Leaving those terms
        // out makes unrelated audio average to zero.
        let agreement = spectra.cross[bin].norm_sqr() - spectra.chance[bin];
        let pairs = spectra.system[bin].powi(2) - spectra.system_squared[bin];
        if pairs > 0.0 {
            leaked += agreement / pairs * spectra.system[bin];
        }
        mic_power += spectra.mic[bin];
        system_power += spectra.system[bin];
    }
    let of = |power: f32| (leaked / power.max(f32::MIN_POSITIVE)).max(0.0);
    (of(mic_power).min(1.0), of(system_power))
}

/// Per-frequency sums over every frame in which the system audio isn't silent.
struct Spectra {
    frames: usize,
    cross: Vec<Complex32>,
    mic: Vec<f32>,
    system: Vec<f32>,
    chance: Vec<f32>,
    system_squared: Vec<f32>,
}

impl Spectra {
    /// Pairs each system frame with the mic `delay` samples later.
    fn collect(mic: &[f32], system: &[f32], delay: isize, frame: usize) -> Self {
        let bins = frame / 2 + 1;
        let mut sums = Self {
            frames: 0,
            cross: vec![Complex32::default(); bins],
            mic: vec![0.0; bins],
            system: vec![0.0; bins],
            chance: vec![0.0; bins],
            system_squared: vec![0.0; bins],
        };
        let forward = RealFftPlanner::<f32>::new().plan_fft_forward(frame);
        let window: Vec<f32> = (0..frame)
            .map(|i| {
                (std::f32::consts::PI * i as f32 / frame as f32)
                    .sin()
                    .powi(2)
            })
            .collect();
        let mut input = forward.make_input_vec();
        let mut mic_bins = forward.make_output_vec();
        let mut system_bins = forward.make_output_vec();
        let mut transform = |samples: &[f32], bins: &mut [Complex32]| {
            for ((out, sample), weight) in input.iter_mut().zip(samples).zip(&window) {
                *out = sample * weight;
            }
            forward
                .process(&mut input, bins)
                .expect("buffers come from the plan");
        };

        let mut start = (-delay).max(0) as usize;
        loop {
            let mic_start = start.saturating_add_signed(delay);
            let (Some(system), Some(mic)) = (
                system.get(start..start + frame),
                mic.get(mic_start..mic_start + frame),
            ) else {
                return sums;
            };
            start += frame / 2;
            if system.iter().map(|s| s * s).sum::<f32>() / (frame as f32) < SILENCE_POWER {
                continue;
            }
            transform(system, &mut system_bins);
            transform(mic, &mut mic_bins);
            sums.frames += 1;
            for bin in 0..bins {
                let (m, s) = (mic_bins[bin], system_bins[bin]);
                sums.cross[bin] += m * s.conj();
                sums.mic[bin] += m.norm_sqr();
                sums.system[bin] += s.norm_sqr();
                sums.chance[bin] += m.norm_sqr() * s.norm_sqr();
                sums.system_squared[bin] += s.norm_sqr().powi(2);
            }
        }
    }
}

fn band(frame: usize) -> std::ops::Range<usize> {
    BAND_HZ.start * frame / RATE..BAND_HZ.end * frame / RATE
}

fn mean(values: &[f32]) -> f32 {
    values.iter().sum::<f32>() / values.len() as f32
}

/// Lays `samples` over exactly `len` samples of the same duration. The shared
/// resampler takes whole-number rates and drops its tail; this takes the ratio
/// the two lengths give, which is what keeps drifting clocks in step.
fn resample_to_len(samples: &[f32], len: usize) -> Vec<f32> {
    /// Zero crossings of the filter on each side, and table steps between two.
    const REACH: usize = 12;
    const STEPS: usize = 256;

    let step = samples.len() as f64 / len.max(1) as f64;
    let cutoff = (0.95 / step).min(1.0);
    let kernel: Vec<f32> = (0..=REACH * STEPS + 1)
        .map(|i| {
            let x = std::f64::consts::PI * i as f64 / STEPS as f64;
            let sinc = if i == 0 { 1.0 } else { x.sin() / x };
            let window = (x / (2 * REACH) as f64).cos().powi(2);
            (sinc * window * cutoff) as f32
        })
        .collect();
    let half = REACH as f64 / cutoff;
    (0..len)
        .map(|n| {
            let centre = n as f64 * step;
            let first = (centre - half).ceil().max(0.0) as usize;
            let last = ((centre + half).floor() as usize + 1).min(samples.len());
            samples[first.min(last)..last]
                .iter()
                .enumerate()
                .map(|(i, sample)| {
                    let x = ((first + i) as f64 - centre).abs() * cutoff * STEPS as f64;
                    let (index, part) = (x as usize, x.fract() as f32);
                    sample * (kernel[index] + part * (kernel[index + 1] - kernel[index]))
                })
                .sum()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    struct Noise(u32);

    impl Noise {
        /// Uniform in -1..1.
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
        }
    }

    /// Speech-like sound: syllables with a gliding pitch and three resonances,
    /// unvoiced ones, and pauses. RMS about -26 dBFS.
    fn speech(seed: u32, rate: usize, seconds: usize) -> Vec<f32> {
        let mut noise = Noise(seed.wrapping_mul(2_654_435_761) | 1);
        let mut out = Vec::new();
        let base = 130.0 + 60.0 * noise.next();
        while out.len() < rate * seconds {
            let len = (rate as f32 * (0.16 + 0.08 * noise.next())) as usize;
            let kind = noise.next();
            let resonances = [500.0, 1_500.0, 2_700.0].map(|f| f * (1.0 + 0.4 * noise.next()));
            let glide = 0.2 * noise.next();
            let mut state = [[0.0f32; 2]; 3];
            let mut phase = 0.0f32;
            for i in 0..len {
                let at = i as f32 / len as f32;
                phase += base * (1.0 + glide * at) / rate as f32;
                let source = if kind < -0.6 {
                    0.0
                } else if kind < -0.2 {
                    0.3 * noise.next()
                } else {
                    let pulse = if phase >= 1.0 { 1.0 } else { 0.0 };
                    phase = phase.fract();
                    pulse + 0.02 * noise.next()
                };
                let sound: f32 = resonances
                    .iter()
                    .zip(&mut state)
                    .map(|(f, s)| {
                        let radius = (-std::f32::consts::PI * 90.0 / rate as f32).exp();
                        let y = source + 2.0 * radius * (TAU * f / rate as f32).cos() * s[0]
                            - radius * radius * s[1];
                        *s = [y, s[0]];
                        y
                    })
                    .sum();
                out.push(sound * (std::f32::consts::PI * at).sin());
            }
        }
        out.truncate(rate * seconds);
        at_level(out, 0.05)
    }

    /// Chords that change with each beat, over a steady drum.
    fn music(seed: u32, rate: usize, seconds: usize) -> Vec<f32> {
        // No two songs share a tempo: 100 to 140 beats a minute.
        let beat = rate * 60 / (100 + seed as usize * 7 % 41);
        let mut noise = Noise(seed.wrapping_mul(2_654_435_761) | 1);
        let mut out = vec![0.0f32; rate * seconds];
        for bar in out.chunks_mut(beat) {
            let root = 110.0 * 2f32.powf(((noise.next() + 1.0) * 6.0).floor() / 12.0);
            for (i, sample) in bar.iter_mut().enumerate() {
                let t = i as f32 / rate as f32;
                for note in [1.0, 1.26, 1.5, 2.0] {
                    for harmonic in 1..=6 {
                        let f = root * note * harmonic as f32;
                        *sample += (TAU * f * t).sin() * (-3.0 * t).exp() / harmonic as f32;
                    }
                }
                *sample += 3.0 * noise.next() * (-60.0 * t).exp();
            }
        }
        at_level(out, 0.05)
    }

    fn at_level(mut samples: Vec<f32>, rms: f32) -> Vec<f32> {
        let gain = rms / crate::levels::rms(samples.iter().copied()).max(f32::MIN_POSITIVE);
        samples.iter_mut().for_each(|s| *s *= gain);
        samples
    }

    /// `sound` after a speaker and a small room, `delay_ms` later and `gain`
    /// times as loud: a direct path and 150 ms of fading reflections.
    fn through_room(sound: &[f32], rate: usize, delay_ms: f32, gain: f32) -> Vec<f32> {
        let mut noise = Noise(77);
        let mut paths = vec![(0, 1.0)];
        for i in 1..60 {
            let after = i as f32 * 0.0025 * (1.0 + 0.3 * noise.next());
            let level = 0.5 * noise.next() * (-after / 0.04).exp();
            paths.push(((after * rate as f32) as isize, level));
        }
        let delay = (delay_ms / 1e3 * rate as f32).round() as isize;
        let mut low = 0.0;
        let wet: Vec<f32> = (0..sound.len() as isize)
            .map(|n| {
                let heard: f32 = paths
                    .iter()
                    .filter_map(|(after, level)| {
                        let at = usize::try_from(n - delay - after).ok()?;
                        Some(level * sound.get(at)?)
                    })
                    .sum();
                low += 0.6 * (heard - low);
                low
            })
            .collect();
        at_level(wet, gain * crate::levels::rms(sound.iter().copied()))
    }

    fn add(a: &[f32], b: &[f32]) -> Vec<f32> {
        a.iter().zip(b).map(|(a, b)| a + b).collect()
    }

    fn room_noise(len: usize) -> Vec<f32> {
        let mut noise = Noise(5);
        (0..len).map(|_| 0.0005 * noise.next()).collect()
    }

    fn echo(mic: &[f32], rate: usize, system: &[f32]) -> Echo {
        match check_for_echo(mic, rate as u32, system) {
            EchoCheck::Echo(echo) => echo,
            other => panic!("expected an echo, got {other:?}"),
        }
    }

    #[test]
    fn finds_the_delay_of_speech_and_music() {
        const R: usize = 16_000;
        let mut worst = 0.0f32;
        let mut least_clear = f32::MAX;
        for (name, system) in [("speech", speech(1, R, 10)), ("music", music(1, R, 10))] {
            for delay_ms in [-1.0, 0.0, 12.0, 28.0, 125.0, 300.0, 500.0] {
                let mic = add(
                    &through_room(&system, R, delay_ms, 0.1),
                    &room_noise(system.len()),
                );
                let found = echo(&mic, R, &system);
                worst = worst.max((found.delay_seconds * 1e3 - delay_ms).abs());
                least_clear = least_clear.min(found.clarity);
                println!("{name} {delay_ms} ms: {found:?}");
                assert!(found.mic_share > 0.7, "{name} {delay_ms}: {found:?}");
            }
        }
        println!("worst delay error {worst:.2} ms, least clear {least_clear:.1}");
        assert!(worst < 1.0, "off by {worst} ms");
    }

    #[test]
    fn the_users_own_voice_coming_back_is_not_an_echo() {
        const R: usize = 16_000;
        let user = add(&speech(9, R, 10), &room_noise(R * 10));
        let other = speech(31, R, 10);
        for lag_ms in [3.0, 10.0, 100.0, 187.0, 200.0] {
            let returned = through_room(&user, R, lag_ms, 0.5);
            for system in [&returned, &add(&returned, &other)] {
                let check = check_for_echo(&user, R as u32, system);
                let EchoCheck::MicInSystemAudio { lag_seconds, .. } = check else {
                    panic!("{lag_ms} ms: {check:?}");
                };
                assert!((lag_seconds * 1e3 - lag_ms).abs() < 1.0, "{check:?}");
            }
        }
    }

    #[test]
    fn finds_none_on_headphones() {
        const R: usize = 16_000;
        let mut clearest = [0.0f32; 3];
        for seed in 1..=8 {
            let user = add(&speech(seed + 50, R, 10), &room_noise(R * 10));
            let song = music(seed, R, 10);
            for (case, mic, system) in [
                (0, &user, &speech(seed, R, 10)),
                (1, &user, &song),
                (2, &music(seed + 20, R, 10), &song),
            ] {
                let (_, clarity) = find_delay(mic, system).unwrap();
                clearest[case] = clearest[case].max(clarity);
                let check = check_for_echo(mic, R as u32, system);
                assert_eq!(
                    check,
                    EchoCheck::NoneDetected,
                    "case {case} seed {seed}: {clarity}"
                );
            }
        }
        println!("clearest unrelated delay, speech/music/two songs: {clearest:.1?}");
    }

    #[test]
    fn hears_a_faint_echo_under_the_user() {
        const R: usize = 16_000;
        let system = speech(8, R, 10);
        let user = add(&speech(70, R, 10), &room_noise(R * 10));
        for gain in [0.2, 0.1, 0.05, 0.02] {
            let mic = add(&user, &through_room(&system, R, 40.0, gain));
            let check = check_for_echo(&mic, R as u32, &system);
            println!("echo at {:.0} dB: {check:?}", 20.0 * gain.log10());
            if gain >= 0.1 {
                let EchoCheck::Echo(found) = check else {
                    panic!("missed an echo at gain {gain}");
                };
                assert!((found.delay_seconds - 0.040).abs() < 0.001, "{found:?}");
            }
        }
    }

    #[test]
    fn the_leak_gain_holds_while_the_user_talks_over_it() {
        const R: usize = 16_000;
        for (name, system) in [("speech", speech(3, R, 10)), ("music", music(3, R, 10))] {
            let leak = through_room(&system, R, 40.0, 0.2);
            let quiet = add(&leak, &room_noise(leak.len()));
            let user: Vec<f32> = speech(60, R, 10).iter().map(|s| s * 0.4).collect();
            let alone = echo(&quiet, R, &system);
            let both = echo(&add(&quiet, &user), R, &system);
            println!("{name} alone {alone:?}\n{name} both {both:?}");
            assert!((both.delay_seconds - 0.040).abs() < 0.001, "{both:?}");
            assert!(both.mic_share < alone.mic_share - 0.3);
            let change = both.leak_gain / alone.leak_gain;
            assert!((0.6..1.7).contains(&change), "leak gain moved {change}x");
        }
    }

    #[test]
    fn unmatched_rates_and_drifting_clocks_are_laid_over_each_other() {
        const R: usize = 48_000;
        let system = speech(4, R, 10);
        let heard = through_room(&system, R, 30.0, 0.2);
        // The mic at 44.1 kHz on a clock 100 ppm fast.
        let mic = resample_to_len(&heard, 441_044);
        let found = echo(&mic, 44_100, &system);
        assert!((found.delay_seconds - 0.030).abs() < 0.001, "{found:?}");
        assert!(found.mic_share > 0.7, "{found:?}");
    }

    #[test]
    fn silence_or_a_short_stretch_is_not_enough_to_tell() {
        const R: usize = 16_000;
        let user = speech(5, R, 10);
        for (mic, system) in [
            (&user[..], &vec![0.0; user.len()][..]),
            (&user[..R], &user[..R]),
            (&[][..], &[][..]),
        ] {
            assert_eq!(
                check_for_echo(mic, R as u32, system),
                EchoCheck::NotEnoughSystemAudio
            );
        }
    }

    #[test]
    fn a_steady_tone_in_both_tracks_is_not_an_echo() {
        const R: usize = 16_000;
        let tone: Vec<f32> = (0..R * 10)
            .map(|n| 0.05 * (TAU * 440.0 * n as f32 / R as f32).sin())
            .collect();
        let check = check_for_echo(&through_room(&tone, R, 40.0, 0.5), R as u32, &tone);
        println!("{check:?}");
        assert_eq!(check, EchoCheck::NoneDetected);
    }
}
