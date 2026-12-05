import type { ShellPresence } from "@/lib/tauri";

/// One value per presence the Rust words table can produce. The words are
/// tested in Rust (`commands/presence.rs`); renderer tests use these to
/// check every status surface shows whatever the payload carries.
export const PRESENCE_FIXTURES: Record<string, ShellPresence> = {
  "Rewind paused": {
    seq: 1,
    state: "idle",
    title: "Rewind paused",
    detail: null,
    kept: "Nothing is being saved",
    action: null,
  },
  "Rewind paused, setting up": {
    seq: 1,
    state: "idle",
    title: "Rewind paused",
    detail: "Setting up…",
    kept: "Nothing is being saved",
    action: null,
  },
  Ready: {
    seq: 1,
    state: "rewind_on",
    title: "Ready",
    detail: null,
    kept: "Keeping recent sound in memory · nothing saved",
    action: null,
  },
  "Ready, saving": {
    seq: 1,
    state: "rewind_on",
    title: "Ready",
    detail: "Saving…",
    kept: "Finishing your recording",
    action: null,
  },
  "Rewind on, setting up": {
    seq: 1,
    state: "rewind_on",
    title: "Rewind on",
    detail: "Setting up…",
    kept: "Keeping recent sound in memory · nothing saved",
    action: null,
  },
  Recording: {
    seq: 1,
    state: "capture",
    title: "Recording",
    detail: null,
    kept: "Saving to your recording",
    action: null,
  },
  Dictating: {
    seq: 1,
    state: "capture",
    title: "Dictating",
    detail: null,
    kept: "Saving this dictation",
    action: null,
  },
  "Microphone unavailable": {
    seq: 1,
    state: "needs_you",
    title: "Microphone unavailable",
    detail: null,
    kept: "Nothing is being saved",
    action: { kind: "open_audio_settings", label: "Open settings" },
  },
  "Speech recognition didn't load": {
    seq: 1,
    state: "needs_you",
    title: "Speech recognition didn't load",
    detail: null,
    kept: "Keeping recent sound in memory · nothing saved",
    action: { kind: "retry_speech", label: "Retry" },
  },
};

/// Gate G-J: terms that never show in a default (non-Advanced) view.
export const BANNED_TERMS =
  /\b(parakeet|tdt|nvidia|fluidaudio|onnx|engine|cpu|gpu|webgpu|neural engine|core ml|coreml|int8|buffer|backfill|chunks?|diarization|kbps|cadence)\b/i;
