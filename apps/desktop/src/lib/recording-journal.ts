import { formatElapsed } from "./utils";
import type {
  AudioSourceLabel,
  CaptureSourceDto,
  RecordingJournalEntry,
  RecordingJournalEvent,
  StopReason,
} from "./types";

export type { RecordingJournalEntry, RecordingJournalEvent };

export type JournalSession = {
  id: string;
  startedMs: number;
  /** Longest time-since-start any entry reports: the recording's length so far. */
  lengthMs: number;
  entries: RecordingJournalEntry[];
};

const SOURCE_PHRASE: Record<CaptureSourceDto, string> = {
  MicOnly: "your mic",
  SystemOnly: "computer sound",
  Mixed: "your mic + computer sound",
};

const INPUT_NAME: Record<AudioSourceLabel, string> = {
  Mic: "Microphone",
  System: "Computer sound",
};

const STOP_PHRASE: Record<StopReason, string> = {
  requested: "Recording stopped",
  device_lost: "Recording ended: an audio device was lost",
  engine_failed: "Recording ended: transcription stopped working",
};

function seconds(s: number): string {
  return s >= 60 ? formatElapsed(s * 1000) : `${Math.round(s)} s`;
}

function onDevice(device: string | null): string {
  return device ?? "another device";
}

/** The plain phrase for one journal event. */
export function journalPhrase(event: RecordingJournalEvent): string {
  switch (event.kind) {
    case "started":
      return `Recording ${event.part_index > 0 ? "resumed" : "started"} (${SOURCE_PHRASE[event.source]})`;
    case "rewind_saved":
      return `Saved the last ${seconds(event.seconds)} from Rewind`;
    case "device_switched":
      return `${INPUT_NAME[event.input]} switched to ${onDevice(event.device)}`;
    case "device_kept":
      return `${INPUT_NAME[event.input]} stayed on ${onDevice(event.device)} after a device change`;
    case "stream_restarted":
      return `${INPUT_NAME[event.input]} went silent, restarted it (try ${event.attempt})`;
    case "restart_failed":
      return event.gave_up
        ? `${INPUT_NAME[event.input]} couldn't be restarted, gave up`
        : `${INPUT_NAME[event.input]} couldn't be restarted (try ${event.attempt})`;
    case "fell_behind":
      return `Transcription fell behind (${seconds(event.seconds)} of audio waiting)`;
    case "chunk_failed":
      return "A stretch of audio couldn't be transcribed";
    case "stopped":
      return STOP_PHRASE[event.reason];
    case "audio_saved":
      return `Audio saved as ${event.format.toUpperCase()} (${seconds(event.seconds)}, encoded in ${(event.encode_ms / 1000).toFixed(1)} s)`;
    case "audio_save_failed":
      return "The audio file couldn't be saved";
    case "no_audio":
      return "No audio was recorded, so no file was saved";
    case "interrupted":
      return "Recording ended unexpectedly: the app quit or crashed";
  }
}

/** Events worth a second look when someone reads the log for a problem. */
export function isJournalProblem(event: RecordingJournalEvent): boolean {
  switch (event.kind) {
    case "stream_restarted":
    case "restart_failed":
    case "fell_behind":
    case "chunk_failed":
    case "audio_save_failed":
    case "no_audio":
    case "interrupted":
      return true;
    case "stopped":
      return event.reason !== "requested";
    default:
      return false;
  }
}

/** Group journal entries by session, most recent session first. */
export function groupJournalSessions(
  entries: RecordingJournalEntry[],
): JournalSession[] {
  const byId = new Map<string, JournalSession>();
  for (const entry of entries) {
    const session = byId.get(entry.session_id);
    if (session) {
      session.entries.push(entry);
      session.lengthMs = Math.max(session.lengthMs, entry.elapsed_ms ?? 0);
    } else {
      byId.set(entry.session_id, {
        id: entry.session_id,
        startedMs: entry.ts_ms,
        lengthMs: entry.elapsed_ms ?? 0,
        entries: [entry],
      });
    }
  }
  return [...byId.values()].sort((a, b) => b.startedMs - a.startedMs);
}

function clock(ms: number): string {
  return new Date(ms).toLocaleTimeString(undefined, {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

export function journalClock(entry: RecordingJournalEntry): string {
  return clock(entry.ts_ms);
}

export function journalOffset(entry: RecordingJournalEntry): string {
  return entry.elapsed_ms == null ? "" : `+${formatElapsed(entry.elapsed_ms)}`;
}

export function journalSessionLabel(session: JournalSession): string {
  const day = new Date(session.startedMs).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
  return `${day} · ${formatElapsed(session.lengthMs)}`;
}

/** The text Copy puts on the clipboard: session id, then one line per event. */
export function formatJournalSession(session: JournalSession): string {
  const lines = session.entries.map((e) => {
    const date = new Date(e.ts_ms).toLocaleDateString(undefined, {
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
    });
    return `${date} ${journalClock(e)}  ${journalOffset(e).padEnd(9)} ${journalPhrase(e.event)}`;
  });
  return [`Recording log · session ${session.id}`, ...lines].join("\n");
}
