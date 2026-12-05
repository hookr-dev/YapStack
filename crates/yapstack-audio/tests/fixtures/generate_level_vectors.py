"""Writes level-vectors.json, the cross-language contract for audio levels.

An independent implementation of the level rules in
crates/yapstack-audio/src/levels.rs, in double precision. The Rust and
Swift tests load the JSON and must match it within `tolerance`.

    python3 crates/yapstack-audio/tests/fixtures/generate_level_vectors.py

Synthetic signals, so every implementation can rebuild the exact samples:
- {"amplitude": a, "samples": n} is a square wave +a, -a, +a, ... (RMS = a).
- {"ramp": [a, b], "samples": n} rises linearly from a to b, sample i being
  a + (b - a) * i / (n - 1), all positive.
"""

import json
import math
import os

FLOOR_DB = -60.0
ATTACK_SECS = 0.060
RELEASE_SECS = 0.180
UI_RATE_HZ = 15


def level(amplitude):
    if amplitude <= 0.0:
        return 0.0
    db = 20.0 * math.log10(amplitude)
    return min(1.0, max(0.0, (db - FLOOR_DB) / -FLOOR_DB))


def synth(segment):
    n = segment["samples"]
    if "ramp" in segment:
        a, b = segment["ramp"]
        return [a + (b - a) * i / (n - 1) for i in range(n)]
    a = segment["amplitude"]
    return [a if i % 2 == 0 else -a for i in range(n)]


def rms(samples):
    return math.sqrt(sum(s * s for s in samples) / len(samples)) if samples else 0.0


def envelope(frames):
    out, current = [], 0.0
    for frame in frames:
        target = level(rms(synth(frame)))
        tau = ATTACK_SECS if target > current else RELEASE_SECS
        current += (target - current) * (1.0 - math.exp(-(frame["samples"] / frame["sample_rate"]) / tau))
        out.append(current)
    return out


def summary(segments, bins):
    samples = [s for seg in segments for s in synth(seg)]
    n, peaks = len(samples), [0.0] * bins
    for b in range(bins):
        lo, hi = b * n // bins, (b + 1) * n // bins
        peaks[b] = level(max((abs(s) for s in samples[lo:hi]), default=0.0))
    return peaks


TICK_48K = 48000 // UI_RATE_HZ

amplitudes = [0.0, 1e-4, 0.001, 0.00316, 0.01, 0.1, 0.25, 0.5, 1.0, 1.5]

envelope_cases = [
    {
        "name": "silence, speech, silence at the UI rate",
        "frames": [{"amplitude": a, "samples": TICK_48K, "sample_rate": 48000}
                   for a in [0.0] * 3 + [0.3] * 6 + [0.0] * 8],
    },
    {
        "name": "uneven frames at 16 kHz",
        "frames": [{"amplitude": a, "samples": n, "sample_rate": 16000}
                   for a, n in [(0.05, 160), (0.5, 1600), (0.5, 480), (0.02, 1067), (0.0, 320), (0.8, 160)]],
    },
    {
        "name": "a ramp frame, then above full scale, then below the floor",
        "frames": [{"ramp": [0.0, 0.4], "samples": 3200, "sample_rate": 48000},
                   {"amplitude": 2.0, "samples": 3200, "sample_rate": 48000},
                   {"amplitude": 0.0005, "samples": 3200, "sample_rate": 48000}],
    },
]

summary_cases = [
    {"name": "even split", "bins": 4,
     "segments": [{"amplitude": 0.01, "samples": 100}, {"amplitude": 0.1, "samples": 100},
                  {"amplitude": 1.0, "samples": 100}, {"amplitude": 0.0, "samples": 100}]},
    {"name": "uneven split", "bins": 3,
     "segments": [{"amplitude": 0.5, "samples": 5}, {"amplitude": 0.05, "samples": 5}]},
    {"name": "ramp across bins", "bins": 5, "segments": [{"ramp": [0.0, 1.0], "samples": 1000}]},
    {"name": "more bins than samples", "bins": 6, "segments": [{"amplitude": 0.25, "samples": 4}]},
]

vectors = {
    "constants": {
        "floor_db": FLOOR_DB,
        "attack_secs": ATTACK_SECS,
        "release_secs": RELEASE_SECS,
        "ui_rate_hz": UI_RATE_HZ,
    },
    "tolerance": 1e-5,
    "level_from_amplitude": [{"amplitude": a, "level": level(a)} for a in amplitudes],
    "envelope": [dict(case, levels=envelope(case["frames"])) for case in envelope_cases],
    "waveform_summary": [dict(case, peaks=summary(case["segments"], case["bins"])) for case in summary_cases],
}

path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "level-vectors.json")
with open(path, "w") as f:
    json.dump(vectors, f, indent=2)
    f.write("\n")
