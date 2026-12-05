//! Checks the level helpers against the shared vectors the Swift twin also
//! loads. Regenerate them with `tests/fixtures/generate_level_vectors.py`.

use std::time::Instant;

use serde_json::Value;
use yapstack_audio::levels::{
    level_from_amplitude, rms, waveform_summary, LevelEnvelope, ATTACK_SECS, FLOOR_DB,
    RELEASE_SECS, UI_RATE_HZ,
};
use yapstack_audio::AudioRingBuffer;

fn vectors() -> Value {
    serde_json::from_str(include_str!("fixtures/level-vectors.json")).unwrap()
}

fn f(v: &Value) -> f32 {
    v.as_f64().unwrap() as f32
}

fn synth(segment: &Value) -> Vec<f32> {
    let n = segment["samples"].as_u64().unwrap() as usize;
    if let Some(ramp) = segment.get("ramp") {
        let (a, b) = (ramp[0].as_f64().unwrap(), ramp[1].as_f64().unwrap());
        return (0..n)
            .map(|i| (a + (b - a) * i as f64 / (n - 1) as f64) as f32)
            .collect();
    }
    let a = f(&segment["amplitude"]);
    (0..n).map(|i| if i % 2 == 0 { a } else { -a }).collect()
}

fn assert_close(actual: &[f32], expected: &Value, tolerance: f32, case: &str) {
    let expected: Vec<f32> = expected.as_array().unwrap().iter().map(f).collect();
    assert_eq!(actual.len(), expected.len(), "{case}: length");
    for (i, (a, e)) in actual.iter().zip(&expected).enumerate() {
        assert!((a - e).abs() <= tolerance, "{case}[{i}]: {a} vs {e}");
    }
}

#[test]
fn constants_match_the_vectors() {
    let c = &vectors()["constants"];
    assert_eq!(f(&c["floor_db"]), FLOOR_DB);
    assert_eq!(f(&c["attack_secs"]), ATTACK_SECS);
    assert_eq!(f(&c["release_secs"]), RELEASE_SECS);
    assert_eq!(c["ui_rate_hz"].as_u64().unwrap(), u64::from(UI_RATE_HZ));
}

#[test]
fn amplitude_mapping_matches_the_vectors() {
    let v = vectors();
    let tolerance = f(&v["tolerance"]);
    for case in v["level_from_amplitude"].as_array().unwrap() {
        let amplitude = f(&case["amplitude"]);
        let level = level_from_amplitude(amplitude);
        assert!(
            (level - f(&case["level"])).abs() <= tolerance,
            "amplitude {amplitude}: {level}"
        );
    }
}

#[test]
fn envelope_matches_the_vectors() {
    let v = vectors();
    let tolerance = f(&v["tolerance"]);
    for case in v["envelope"].as_array().unwrap() {
        let mut envelope = LevelEnvelope::new();
        let levels: Vec<f32> = case["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|frame| {
                let samples = synth(frame);
                let secs = samples.len() as f32 / f(&frame["sample_rate"]);
                envelope.update(rms(&samples), secs)
            })
            .collect();
        assert_close(
            &levels,
            &case["levels"],
            tolerance,
            case["name"].as_str().unwrap(),
        );
    }
}

#[test]
fn waveform_summary_matches_the_vectors() {
    let v = vectors();
    let tolerance = f(&v["tolerance"]);
    for case in v["waveform_summary"].as_array().unwrap() {
        let samples: Vec<f32> = case["segments"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(synth)
            .collect();
        let bins = case["bins"].as_u64().unwrap() as usize;
        let peaks = waveform_summary(samples.iter().copied(), samples.len(), bins);
        assert_close(
            &peaks,
            &case["peaks"],
            tolerance,
            case["name"].as_str().unwrap(),
        );
    }
}

#[test]
fn ring_buffer_summary_reads_the_window_in_place_across_the_wrap() {
    let ring = AudioRingBuffer::new(1000, 16000, 1);
    let samples: Vec<f32> = (0..2500).map(|i| ((i % 97) as f32) / 100.0).collect();
    ring.write(&samples);

    let window = 800;
    let expected = waveform_summary(samples[2500 - window..].iter().copied(), window, 16);
    assert_eq!(ring.waveform_summary(window, 16), expected);
}

#[test]
fn ring_buffer_summary_pads_missing_history_with_silence() {
    let ring = AudioRingBuffer::new(1000, 16000, 1);
    ring.write(&[1.0; 250]);
    assert_eq!(ring.waveform_summary(1000, 4), vec![0.0, 0.0, 0.0, 1.0]);
}

/// Cost of the helpers at realistic sizes. Run with
/// `cargo test --release -p yapstack-audio --test level_vectors -- --ignored --nocapture`.
#[test]
#[ignore = "microbenchmark"]
fn microbench() {
    const RUNS: u32 = 50;
    let tick: Vec<f32> = (0..48000 / UI_RATE_HZ as usize)
        .map(|i| (i as f32 * 0.01).sin() * 0.3)
        .collect();
    let mut envelope = LevelEnvelope::new();
    let start = Instant::now();
    for _ in 0..RUNS * 100 {
        std::hint::black_box(envelope.update(rms(std::hint::black_box(&tick)), 1.0 / 15.0));
    }
    let per_tick = start.elapsed() / (RUNS * 100);

    // Five minutes of 48 kHz stereo Rewind, reduced to 120 bins.
    let window = 5 * 60 * 48000 * 2;
    let ring = AudioRingBuffer::new(window, 48000, 2);
    ring.write(&vec![0.25; window]);
    let mut times: Vec<_> = (0..RUNS)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(ring.waveform_summary(window, 120));
            start.elapsed()
        })
        .collect();
    times.sort();
    println!(
        "envelope tick (3200 samples): {per_tick:?}; summary of {window} samples: median {:?}, min {:?}, max {:?} over {RUNS} runs",
        times[times.len() / 2],
        times[0],
        times[times.len() - 1],
    );
}
