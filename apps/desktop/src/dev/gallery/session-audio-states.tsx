import { NoteDetailView } from "@/components/NoteDetailView";
import type { DbAudioPart } from "@/lib/db";
import type { AudioPartPrepare, SyncStatus } from "@/lib/sync";
import { seededLibrary, type Library } from "./library";
import type { GalleryState } from "./states";
import { appWindow } from "./stats-states";
import { status } from "./sync-states";

const SESSION = "ses-standup";
const [SELF, OTHER] = status().roster.map((d) => d.fingerprint);

const PART: DbAudioPart = {
  id: "part-0",
  session_id: SESSION,
  part_index: 0,
  file_path: "/recordings/standup.0.wav",
  format: "wav",
  duration_seconds: 1_820,
  sample_rate: 16_000,
  created_at: "2026-12-01 09:00:00",
};

function library(now: number, recordedBy: string): Library {
  const seeded = seededLibrary(now);
  return {
    ...seeded,
    sessions: seeded.sessions.map((s) =>
      s.id === SESSION ? { ...s, recording_device_id: recordedBy } : s,
    ),
  };
}

function state(
  id: string,
  label: string,
  recordedBy: string,
  answer: AudioPartPrepare,
  {
    sync = {},
    here = [false],
    ...over
  }: Partial<GalleryState> & { sync?: Partial<SyncStatus>; here?: boolean[] } = {},
): GalleryState {
  return {
    id: `session-audio-${id}`,
    label,
    width: 1_280,
    height: 800,
    library: (now) => library(now, recordedBy),
    commands: () => ({
      backend_ready: true,
      audio_files_exist: here,
      audio_prepare_part: answer,
      find_duplicate_lines: { copies: [], offered: false, partlyCopied: 0 },
    }),
    store: () => {
      const { sessions, segments } = library(Date.now(), recordedBy);
      return {
        enginePhase: "ready",
        currentView: "note-detail",
        sessions,
        selectedSessionId: SESSION,
        viewSession: sessions.find((s) => s.id === SESSION) ?? null,
        viewSessionSegments: segments.filter((s) => s.session_id === SESSION),
        viewSessionParts: here.map((_, i) => ({ ...PART, id: `part-${i}`, part_index: i })),
        syncStatus: status(sync),
      };
    },
    render: appWindow(undefined, <NoteDetailView />),
    drive: () => shows("[aria-label='Audio unavailable']"),
    ...over,
  };
}

/** The row stays empty for a moment, so that a quick answer doesn't flash. */
async function shows(selector: string) {
  while (!document.querySelector(selector)) {
    await new Promise((r) => setTimeout(r, 20));
  }
}

const narrow = { width: 800, height: 600 };
const partly = { here: [true, false] };
const waiting: AudioPartPrepare = { state: "not_on_server" };
const keyMissing: AudioPartPrepare = { state: "key_missing" };
const retry = { drive: () => shows("[aria-label='Retry fetch']") };

export const SESSION_AUDIO_STATES: GalleryState[] = [
  state("missing", "Missing", SELF, { state: "missing" }),
  state("missing-narrow", "Missing, narrowest window", SELF, { state: "missing" }, narrow),
  state("partly-missing", "Partly missing", SELF, { state: "missing" }, partly),
  state("partly-missing-narrow", "Partly missing, narrowest window", SELF, { state: "missing" }, { ...partly, ...narrow }),
  state("own", "Recorded here, not proven missing", SELF, waiting),
  state("own-narrow", "Recorded here, narrowest window", SELF, waiting, narrow),
  state("other", "Recorded on another device", OTHER, waiting),
  state("other-narrow", "Recorded on another device, narrowest window", OTHER, waiting, narrow),
  state("sync-off", "Recorded on another device, sync off", OTHER, waiting, { sync: { syncEnabled: false } }),
  state("key-missing", "Its key isn't on this computer", OTHER, keyMissing, retry),
  state("key-missing-narrow", "Its key isn't on this computer, narrowest window", OTHER, keyMissing, { ...retry, ...narrow }),
];
