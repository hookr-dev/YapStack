import { NoteDetailView } from "@/components/NoteDetailView";
import { SearchCommand } from "@/components/SearchCommand";
import type { DbSegment } from "@/lib/db";
import type { SessionStats, WithoutStats } from "@/lib/types";
import { seededLibrary, type Library } from "./library";
import type { GalleryState } from "./states";
import { appWindow } from "./stats-states";

const SESSION = "ses-standup";
const STRETCH_AT = 1_104;

const SAID: [DbSegment["source"], number, string][] = [
  ["System", 1_052, "The last thing is the help pages. How far along are they?"],
  ["Mic", STRETCH_AT, "The help pages are written, and I read them once more this morning."],
  ["Mic", 1_111, "Two steps in the setup guide still name the old button, so I'll fix those today."],
  ["Mic", 1_124, "After that they only need new pictures, which take about an hour."],
  ["Mic", 1_137, "So they can go out with the release if nobody finds anything else."],
  ["System", 1_156, "Good. Then let's keep Thursday."],
  ["System", 1_163, "I'll tell the support team."],
];

const TALK: SessionStats = {
  kind: "talk",
  share: 0.081,
  timesSpoken: 11,
  parts: [false, true, false, true, true, false, false, true, false],
  lastPart: 0.64,
  longest: { start: STRETCH_AT, seconds: 48 },
  usual: { low: 0.18, high: 0.34 },
};

function library(now: number, only?: DbSegment["source"]): Library {
  const seeded = seededLibrary(now);
  const base = seeded.segments[0];
  const said = SAID.filter(([source]) => !only || source === only);
  return {
    ...seeded,
    sessions: seeded.sessions.map((s) =>
      s.id === SESSION ? { ...s, duration_seconds: 2_592, shown_segments: said.length } : s,
    ),
    segments: said.map(([source, at, text], i) => ({
      ...base,
      id: `said-${i}`,
      source,
      text,
      audio_offset_seconds: at,
      chunk_index: i,
    })),
  };
}

function state(
  id: string,
  label: string,
  stats: SessionStats | WithoutStats | Error | (() => Promise<never>),
  { open = true, only, ...over }: Partial<GalleryState> & { open?: boolean; only?: DbSegment["source"] } = {},
): GalleryState {
  const answer = typeof stats === "string" ? { kind: "without", reason: stats } : stats;
  return {
    id,
    label,
    width: 1_280,
    height: 800,
    library: (now) => library(now, only),
    commands: () => ({
      backend_ready: true,
      get_session_stats: answer,
      find_duplicate_lines: {
        copies: stats === "copiedLines" ? ["said-1", "said-2"] : [],
        offered: false,
        partlyCopied: 0,
      },
    }),
    store: () => {
      const { sessions, segments } = library(Date.now(), only);
      return {
        enginePhase: "ready",
        currentView: "note-detail",
        sessions,
        selectedSessionId: SESSION,
        sessionStatsFor: open ? SESSION : null,
        viewSession: sessions.find((s) => s.id === SESSION) ?? null,
        viewSessionSegments: segments,
        viewSessionParts: [
          {
            id: "part",
            session_id: SESSION,
            part_index: 0,
            file_path: "/recordings/standup.mp3",
            format: "mp3",
            duration_seconds: 2_592,
            sample_rate: 16_000,
            created_at: sessions[0].created_at,
          },
        ],
      };
    },
    render: appWindow(undefined, <NoteDetailView />),
    ...over,
  };
}

const narrow = { width: 800, height: 600 };

export const SESSION_STATS_STATES: GalleryState[] = [
  state("session-stats-closed", "Closed", TALK, { open: false }),
  state("session-stats-open", "Open", TALK),
  state("session-stats-narrow", "Narrowest window", TALK, narrow),
  state("session-stats-copied-lines", "Copied lines", "copiedLines"),
  state("session-stats-partly-copied", "Copied lines that can't be hidden", "copiesWithoutShare"),
  state("session-stats-iphone", "iPhone recording", "oneTrack", { only: "Mic" }),
  state("session-stats-one-side", "Only your side", "onlyYou", { only: "Mic" }),
  state("session-stats-listened", "Only listened", "noneFromYou", { only: "System" }),
  state("session-stats-short", "Too short", "short", narrow),
  state("session-stats-loading", "Loading", () => new Promise<never>(() => {})),
  state("session-stats-failed", "Couldn't load", new Error("disk I/O error")),
  state("session-stats-palette", "Command palette", TALK, {
    open: false,
    render: appWindow(<SearchCommand open onOpenChange={() => {}} />, <NoteDetailView />),
  }),
];
