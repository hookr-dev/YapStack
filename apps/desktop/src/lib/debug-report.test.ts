import { describe, expect, it } from "vitest";
import { formatDebugReport, type DebugReportInput } from "./debug-report";

// Output of the status popover's "Copy debug info" before it moved to
// Diagnostics. Support scripts read these lines; never edit them to make a
// test pass.
const PINNED_LIVE_SESSION = `Phase: Rewind on — Live transcription active
Engine: Parakeet / TDT v3 + Diarization   Accel: webgpu [fallback: no adapter] [partial] (parakeet-tdt-v3-int8)
Capture source: Mixed
Mic device: MacBook Pro Microphone
Mic active: true   System active: true
Mic buffer: 272.2s / 300s @ 48000Hz x1
Sys buffer: 150.0s / 300s @ 48000Hz x2
Live: active=true phase=Running backfill=true
Session: 0b7c1d2e-aaaa-bbbb-cccc-1234567890ab (02:05, 42 segments)
Chunks: 61   Audio: 122.4s   Lag: 1.2s   Drain backlog: 2× / 3.5s`;

const PINNED_FAILED = `Phase: Engine error — model load failed
Engine: Parakeet / TDT v3
Capture source: Mic Only
Mic device: (default)
Mic active: false   System active: false
Mic buffer: n/a
Sys buffer: n/a
Live: active=false phase=- backfill=false
Session: (none)
Chunks: n/a
Engine error: model load failed
Capture error: device disconnected`;

const LIVE_SESSION: DebugReportInput = {
  presence: {
    seq: 4,
    state: "capture",
    title: "Recording",
    detail: null,
    kept: "Saving to your recording",
    action: null,
  },
  enginePhase: "ready",
  preparingModel: false,
  engineError: null,
  modelDownloadProgress: null,
  captureStatus: {
    state: "Capturing",
    mic_active: true,
    system_audio_active: true,
    error_message: null,
    mic_device_name: null,
  },
  selectedEngine: "Parakeet",
  diarizationEnabled: true,
  loadedEngineInfo: {
    engine: "Parakeet",
    accel: "webgpu",
    modelDir: "/models/parakeet-tdt-v3-int8/",
    accelFallback: "no adapter",
    accelPartial: true,
  },
  sourceLabel: "Mixed",
  deviceName: "MacBook Pro Microphone",
  bufferInfo: {
    mic: ring(272.2, 300.4, 1),
    system: ring(150, 300, 2),
  },
  liveActive: true,
  livePhase: "Running",
  backfillActive: true,
  activeSessionId: "0b7c1d2e-aaaa-bbbb-cccc-1234567890ab",
  elapsedMs: 125_400,
  segmentCount: 42,
  liveStatus: {
    phase: "Running",
    chunks_processed: 61,
    total_audio_seconds: 122.4,
    error_message: null,
    session_id: "0b7c1d2e-aaaa-bbbb-cccc-1234567890ab",
    effective_start_epoch_ms: null,
    lag_seconds: 1.2,
    live_drain_backlog_chunks: 2,
    live_drain_backlog_seconds: 3.5,
    source_kind: "session",
    transcription_complete: null,
  },
};

const FAILED: DebugReportInput = {
  presence: null,
  enginePhase: "error",
  preparingModel: false,
  engineError: "model load failed",
  modelDownloadProgress: null,
  captureStatus: {
    state: "Error",
    mic_active: false,
    system_audio_active: false,
    error_message: "device disconnected",
    mic_device_name: null,
  },
  selectedEngine: "Parakeet",
  diarizationEnabled: false,
  loadedEngineInfo: null,
  sourceLabel: "Mic Only",
  deviceName: null,
  bufferInfo: null,
  liveActive: false,
  livePhase: null,
  backfillActive: false,
  activeSessionId: null,
  elapsedMs: 0,
  segmentCount: 0,
  liveStatus: null,
};

function ring(available: number, capacity: number, channels: number) {
  return {
    capacity_samples: capacity * 48_000,
    samples_written: available * 48_000,
    available_samples: available * 48_000,
    capacity_seconds: capacity,
    available_seconds: available,
    sample_rate: 48_000,
    channels,
  };
}

describe("formatDebugReport", () => {
  it.each([
    ["a live session", LIVE_SESSION, PINNED_LIVE_SESSION],
    ["a failed setup", FAILED, PINNED_FAILED],
  ])("keeps every pinned line for %s", (_name, input, pinned) => {
    const lines = new Set(formatDebugReport(input).split("\n"));
    for (const line of pinned.split("\n")) {
      expect(lines).toContain(line);
    }
  });

  it("adds the presence words", () => {
    expect(formatDebugReport(LIVE_SESSION)).toContain(
      "Status: capture — Recording — Saving to your recording",
    );
  });
});
