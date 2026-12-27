import { NoteDetailView } from "@/components/NoteDetailView";
import type { DbSegment } from "@/lib/db";
import type { DuplicateLines } from "@/lib/types";
import { EmitOnMount } from "./EmitOnMount";
import { seededLibrary, type Library } from "./library";
import type { GalleryState } from "./states";

const SESSION = "ses-standup";

const SAID: [DbSegment["source"], string][] = [
  ["System", "Let's start with the release blockers from last week."],
  ["Mic", "Let's start with the release blockers from last week."],
  ["System", "The settings search is merged, the sync fix is in review."],
  ["Mic", "The settings search is merged, the sync fix is in review."],
  ["Mic", "I can take the review this afternoon."],
  ["System", "Can we ship the alpha on Thursday?"],
  ["Mic", "Can we ship the alpha on Thursday?"],
  ["Mic", "Yes, if the canary build passes tonight."],
  ["System", "Great, then the download page has to change on Wednesday."],
  ["Mic", "Great, then the download page has to change on Wednesday."],
  ["System", "And someone should record a short demo."],
  ["Mic", "And someone should record a short demo."],
];

const isCopy = (i: number) => SAID[i][0] === "Mic" && SAID[i - 1]?.[1] === SAID[i][1];
const copies = SAID.flatMap((_, i) => (isCopy(i) ? [`copied-${i}`] : []));

function library(now: number, hidden: boolean): Library {
  const seeded = seededLibrary(now);
  const base = seeded.segments[0];
  return {
    ...seeded,
    sessions: seeded.sessions.map((s) =>
      s.id === SESSION ? { ...s, total_segments: SAID.length } : s,
    ),
    segments: SAID.map(([source, text], i) => ({
      ...base,
      id: `copied-${i}`,
      source,
      text,
      audio_offset_seconds: (isCopy(i) ? i - 1 : i) * 6 + (isCopy(i) ? 0.1 : 0),
      chunk_index: i,
      auto_hidden_by: hidden && isCopy(i) ? "duplicate:1" : null,
    })),
  };
}

function state(
  id: string,
  label: string,
  found: DuplicateLines | Error,
  { hidden = false, review = false } = {},
): GalleryState {
  return {
    id,
    label,
    width: 1100,
    height: 640,
    library: (now) => library(now, hidden),
    commands: () => ({ backend_ready: true, find_duplicate_lines: found }),
    store: () => {
      const { sessions, segments } = library(Date.now(), hidden);
      return {
        sessions,
        selectedSessionId: SESSION,
        viewSession: sessions.find((s) => s.id === SESSION) ?? null,
        viewSessionSegments: segments,
      };
    },
    render: () => (
      <div className="flex h-screen bg-background text-foreground">
        <NoteDetailView />
        {review && <EmitOnMount everyMs={100} run={pressReview} />}
      </div>
    ),
  };
}

/** The preview is only reachable by pressing the button. */
function pressReview() {
  for (const button of document.querySelectorAll("button")) {
    if (button.textContent === "Review") button.click();
  }
}

const offer: DuplicateLines = { copies, offered: true, partlyCopied: 1, hidden: [] };

export const COPIED_LINE_STATES: GalleryState[] = [
  state("copied-lines-offer", "Offer", offer),
  state("copied-lines-review", "Preview before hiding", offer, { review: true }),
  state(
    "copied-lines-hidden",
    "Hidden",
    { copies: [], offered: false, partlyCopied: 1, hidden: [{ run: "duplicate:1", lines: copies.length }] },
    { hidden: true },
  ),
  state("copied-lines-failed", "Couldn't check", new Error("disk I/O error")),
];
