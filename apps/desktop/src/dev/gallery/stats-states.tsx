import { DndContext } from "@dnd-kit/core";
import type { ReactNode } from "react";
import { AppSidebar } from "@/components/AppSidebar";
import { NoteCardList } from "@/components/NoteCardList";
import { SearchCommand } from "@/components/SearchCommand";
import { TitleBar } from "@/components/TitleBar";
import type { DbDictationHistory, DbSession } from "@/lib/db";
import type { CallStats, PersonalStats, StatsDay } from "@/lib/types";
import type { ListFilter } from "@/stores/appStore";
import { isoDay, statsFor } from "@/test/personal-stats";
import { DAY, EMPTY_LIBRARY, MINUTE, dbTime, dictation, session, type Library } from "./library";
import type { GalleryState } from "./states";

const SAID = [
  "The second version reads better. Keep the opening line and cut the last paragraph.",
  "Add a short example to the first section so it's clear what changes.",
  "Move the review to Thursday and let everyone know the room has changed.",
  "Can you check whether the export includes the older sessions as well?",
];

const TITLES = ["Quarterly planning", "Support handover", "Onboarding notes", "Roadmap review", "Interview: design lead", "Release check", "Pricing workshop with the whole team and two guests"];

/** Four weeks up to today with `per(daysAgo)` dictations of 90 words each. */
function sampleStats(
  per: (ago: number) => number,
  recordings: PersonalStats["recordings"],
  wordsPerMinute: number | null,
): PersonalStats {
  const now = new Date();
  const back = (now.getDay() + 6) % 7;
  const days: StatsDay[] = [];
  for (let ago = back + 21; ago >= 0; ago--) {
    const at = (n: number) => new Date(now.getFullYear(), now.getMonth(), now.getDate() - n);
    const dictations = per(ago);
    days.push({
      date: isoDay(at(ago)),
      dictations,
      words: dictations * 90,
      level: 0,
      startUtc: dbTime(at(ago).getTime()),
      endUtc: dbTime(at(ago - 1).getTime()),
    });
  }
  const busiest = Math.max(...days.map((d) => d.words), 1);
  for (const d of days) d.level = Math.ceil((d.words * 3) / busiest);
  return {
    ...statsFor(days, recordings),
    pace: { wordsPerMinute, dictations: wordsPerMinute === null ? 3 : 100 },
  };
}

const VARIED = [9, 0, 4, 22, 31, 14, 6, 0, 18, 27, 2, 12, 25, 8];
const varied = (ago: number) => VARIED[ago % VARIED.length];

function recordings() {
  return Array.from({ length: 13 }, (_, i) => ({
    id: `ses-stats-${i}`,
    title: TITLES[i % TITLES.length],
    date: isoDay(new Date(Date.now() - i * 1.5 * DAY)),
    seconds: 1_260 + ((i * 700) % 2_400),
  }));
}

const full = () => sampleStats(varied, recordings(), 158);
/** As `full`, once an iPhone has joined and before every dictation names its device. */
const devices = (): PersonalStats => {
  const stats = full();
  const split = (period: PersonalStats["fourWeeks"], unknown: number) => {
    const known = period.words - unknown;
    const iphone = Math.round(known * 0.3);
    return {
      ...period,
      devices: [
        { device: "mac" as const, words: known - iphone },
        { device: "iphone" as const, words: iphone },
        ...(unknown > 0 ? [{ device: null, words: unknown }] : []),
      ],
      timedDictations: unknown > 0 ? period.dictations - 12 : period.dictations,
    };
  };
  return { ...stats, thisWeek: split(stats.thisWeek, 0), fourWeeks: split(stats.fourWeeks, 4_230) };
};
const early = () => sampleStats((ago) => (ago < 2 ? 2 - ago : 0), [], null);

const CALLS: CallStats = {
  usual: { low: 0.18, high: 0.34 },
  usualCalls: 14,
  // The third session has no share, and the fourth has copied lines.
  calls: [
    { id: "ses-stats-0", share: 0.27 },
    { id: "ses-stats-1", share: 0.08 },
    { id: "ses-stats-3", share: null },
    { id: "ses-stats-4", share: 0.22 },
    { id: "ses-stats-5", share: 0.31 },
    { id: "ses-stats-6", share: 0.19 },
  ],
};

/** Four weeks of dictations, more than the 200 Dictation History loads. */
function library(now: number): Library {
  const dictations: DbDictationHistory[] = [];
  for (let ago = 0; ago < 28; ago++) {
    for (let i = 0; i < varied(ago); i++) {
      const text = SAID[(ago + i) % SAID.length];
      dictations.push(
        dictation(`dic-${ago}-${i}`, ["Clean up", "Quick note", "Reply"][i % 3], ago * DAY + i * MINUTE, now, text, text),
      );
    }
  }
  const sessions: DbSession[] = recordings().map((r, i) => session(r.id, r.title, i * 1.5 * DAY, now));
  return { ...EMPTY_LIBRARY, dictation_history: dictations, sessions };
}

export function appWindow(extra?: ReactNode, main: ReactNode = <NoteCardList />): () => ReactNode {
  return () => (
    <DndContext>
      <div className="flex h-screen flex-col bg-background text-foreground select-none">
        <TitleBar />
        <div className="flex min-h-0 flex-1">
          <div className="w-1/5 shrink-0 border-r">
            <AppSidebar />
          </div>
          <main className="relative flex min-w-0 flex-1 flex-col">
            {main}
          </main>
        </div>
        {extra}
      </div>
    </DndContext>
  );
}

function state(
  id: string,
  label: string,
  stats: unknown,
  listFilter: ListFilter | (() => ListFilter) = { type: "stats" },
  over: Partial<GalleryState> = {},
  calls: unknown = CALLS,
): GalleryState {
  return {
    id,
    label,
    width: 1_280,
    height: 800,
    library,
    store: () => {
      const { dictation_history, sessions } = library(Date.now());
      return {
        enginePhase: "ready",
        listFilter: typeof listFilter === "function" ? listFilter() : listFilter,
        dictationHistory: dictation_history.slice(0, 200),
        sessions,
      };
    },
    commands: () => ({ backend_ready: true, get_personal_stats: stats, get_call_stats: calls }),
    render: appWindow(),
    ...over,
  };
}

const none = { library: () => EMPTY_LIBRARY, store: () => ({ listFilter: { type: "stats" as const } }) };

export const STATS_STATES: GalleryState[] = [
  state("stats-four-weeks", "Last 4 weeks", full),
  state("stats-share", "Usual share, from a session", full, { type: "stats", focus: "usualShare", backToSession: "ses-stats-1" }),
  state(
    "stats-share-early",
    "Fewer than ten calls",
    full,
    { type: "stats", focus: "usualShare" },
    {},
    { usual: null, usualCalls: 2, calls: CALLS.calls.slice(0, 2) },
  ),
  state(
    "stats-share-failed",
    "Shares couldn't load",
    full,
    { type: "stats", focus: "usualShare" },
    {},
    new Error("disk I/O error"),
  ),
  state("stats-this-week", "This week", full, { type: "stats", period: "thisWeek" }),
  state("stats-devices", "Two kinds of device", devices),
  state("stats-devices-this-week", "Two kinds of device this week", devices, {
    type: "stats",
    period: "thisWeek",
  }),
  state("stats-devices-narrow", "Two kinds of device in the narrowest window", devices, undefined, {
    width: 800,
    height: 600,
  }),
  state("stats-early", "First few days", early, { type: "stats", period: "thisWeek" }),
  state("stats-nothing", "Nothing yet", () => sampleStats(() => 0, [], null), undefined, none),
  state("stats-loading", "Loading", () => new Promise(() => {}), undefined, none),
  state("stats-failed", "Couldn't load", () => Promise.reject("disk I/O error"), undefined, none),
  state("stats-narrow", "Narrowest window", full, undefined, { width: 800, height: 600 }),
  state(
    "stats-share-narrow",
    "Shares in the narrowest window",
    full,
    { type: "stats", focus: "usualShare", allRecordings: true },
    { width: 800, height: 600 },
  ),
  state("stats-history", "Dictation history with this week", full, { type: "dictation" }),
  state("stats-history-day", "Dictation history from a day", full, () => ({
    type: "dictation",
    day: full().days.find((d) => d.dictations > 0),
    backTo: { type: "stats" },
  })),
  state("stats-palette", "Command palette", full, undefined, {
    render: appWindow(<SearchCommand open onOpenChange={() => {}} />),
  }),
];
