import { SPEECH_MODEL_HOST } from "./transcription-copy";

/// Analytics is described with these constants on every surface that
/// mentions it, so the stated default can't drift between them.
export const ANALYTICS_LABEL = "Share anonymous usage analytics";
export const ANALYTICS_SUMMARY =
  "Anonymous product events only. Never your words or audio.";
export const ANALYTICS_DEFAULT = "On by default. You can turn it off any time.";
export const ANALYTICS_DETAIL =
  "Anonymous product events only — never transcripts, audio, note content, or file names. Turning this off stops new events immediately; events already queued this session may still be sent within about a minute. This choice stays on this device and is never synced.";

export const LEAVES_TITLE = "What leaves this computer";
export const LEAVES_SPEECH =
  "On this computer. Your audio isn't sent anywhere to be transcribed.";
export const LEAVES_MODEL = `Downloaded once from ${SPEECH_MODEL_HOST}, like any download.`;
export const LEAVES_AI =
  "Sent to the provider you chose, only for the features you turn on.";
export const LEAVES_AGENTS =
  "Only if you let them read your library. A connected app may send what it reads to its AI provider.";
export const LEAVES_SYNC =
  "End-to-end encrypted, only if you set up sync. Your Relay can't read it.";
