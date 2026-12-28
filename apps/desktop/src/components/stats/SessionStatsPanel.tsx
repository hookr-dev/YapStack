import { useEffect, useRef, useState, type ReactNode } from "react";
import { X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { getSessionStats, type DbSegment } from "@/lib/db";
import type { SessionStats, UsualShare, WithoutStats } from "@/lib/types";
import { cn } from "@/lib/utils";
import { useAppStore } from "@/stores/appStore";
import { percent, usualRange } from "./format";

/// Why there are no stats, and what they need where that isn't plain from it.
const WITHOUT: Record<WithoutStats, [why: string, needs?: string]> = {
  notRecorded: ["Stats are for finished recordings."],
  nothingSaid: ["The transcript shows no speech."],
  oneTrack: [
    "This was recorded on an iPhone, which keeps everyone's voice in one track.",
    "Stats need your voice and the other side recorded separately.",
  ],
  onlyYou: ["Only your side was recorded.", "Stats compare your side with everyone else's."],
  onlyOthers: [
    "Only the other side was recorded.",
    "Stats compare your side with everyone else's.",
  ],
  // Not "you didn't speak": they may have hidden or deleted what they said.
  noneFromYou: [
    "The transcript shows no speech from you.",
    "Stats compare your side with everyone else's.",
  ],
  noneFromOthers: [
    "The transcript shows no speech from anyone else.",
    "Stats compare your side with everyone else's.",
  ],
  short: ["Stats need a call of 10 minutes or more."],
  littleSpeech: ["Stats need 5 minutes of speech or more."],
  copiedLines: [
    "Some lines marked as yours came from the speakers.",
    "Your share isn't shown until they're hidden.",
  ],
  copiesWithoutShare: [
    "Some lines marked as yours came from the speakers.",
    "Your share can't be worked out.",
  ],
};

/// Worked out again whenever the lines change: hiding one, or a synced edit, can
/// change the share. The old one stays until the new one is in.
function useSessionStats(sessionId: string, segments: DbSegment[]) {
  const [found, setFound] = useState<{ sessionId: string; stats: SessionStats | "failed" }>();
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let current = true;
    getSessionStats(sessionId).then(
      (stats) => current && setFound({ sessionId, stats }),
      (e) => {
        console.error("Failed to load session stats:", e);
        if (current) setFound({ sessionId, stats: "failed" });
      },
    );
    return () => {
      current = false;
    };
  }, [sessionId, segments, attempt]);
  return {
    stats: found?.sessionId === sessionId ? found.stats : null,
    retry: () => setAttempt((n) => n + 1),
  };
}

/// The user's own part in a finished recording, beside its transcript.
export function SessionStatsPanel({
  id,
  sessionId,
  segments,
  onReview,
  onClose,
  className,
}: {
  id: string;
  sessionId: string;
  segments: DbSegment[];
  /// Starts the review of copied lines, when there are some to review.
  onReview?: () => void;
  onClose: () => void;
  className?: string;
}) {
  const { stats, retry } = useSessionStats(sessionId, segments);
  // Opened from another page or the palette, the keyboard would be nowhere. The
  // header's button keeps it, being what closes the panel again.
  const headingRef = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (document.activeElement === document.body) headingRef.current?.focus();
  }, []);

  let body: ReactNode;
  if (stats === "failed") {
    body = (
      <div className="flex flex-col items-start gap-3">
        <p role="alert">Couldn&apos;t load these stats</p>
        <Button variant="outline" size="xs" onClick={retry}>
          Try again
        </Button>
      </div>
    );
  } else if (!stats) {
    body = <Loading />;
  } else if (stats.kind === "without") {
    const [why, needs] = WITHOUT[stats.reason];
    body = (
      <div className="flex flex-col items-start gap-3">
        <p>{why}</p>
        {needs && <p className="text-xs text-muted-foreground">{needs}</p>}
        {stats.reason === "copiedLines" && onReview && (
          <Button variant="outline" size="xs" onClick={onReview}>
            Review copied lines
          </Button>
        )}
      </div>
    );
  } else {
    body = <Share share={stats.share} usual={stats.usual} />;
  }

  return (
    <aside
      id={id}
      aria-labelledby={`${id}-title`}
      className={cn("flex min-h-0 min-w-0 flex-col", className)}
    >
      <div className="flex shrink-0 items-center justify-between border-b py-1.5 pr-1.5 pl-4">
        <h2
          ref={headingRef}
          id={`${id}-title`}
          tabIndex={-1}
          className="text-xs font-medium outline-none"
        >
          Session stats
        </h2>
        <Button variant="quiet" size="icon-xs" aria-label="Close session stats" onClick={onClose}>
          <X />
        </Button>
      </div>
      <ScrollArea className="min-h-0 flex-1">
        <div className="p-4 text-sm">{body}</div>
      </ScrollArea>
    </aside>
  );
}

function Loading() {
  return (
    <div role="status" className="flex flex-col gap-6">
      <span className="sr-only">Loading session stats</span>
      {["h-16", "h-8"].map((height) => (
        <div
          key={height}
          className={`${height} animate-pulse rounded-md bg-muted/50 motion-reduce:animate-none`}
        />
      ))}
    </div>
  );
}

function Share({ share, usual }: { share: number; usual: UsualShare | null }) {
  const setListFilter = useAppStore((s) => s.setListFilter);
  const navigateTo = useAppStore((s) => s.navigateTo);
  return (
    <div className="flex flex-col gap-4 text-xs">
      <div>
        <p className="mb-1.5 flex items-baseline justify-between text-muted-foreground">
          <span className="text-lg font-semibold text-foreground tabular-nums">
            You {percent(share)}
          </span>
          <span>Everyone else</span>
        </p>
        <div aria-hidden="true" className="h-3 overflow-hidden rounded-full border border-chart-5">
          <div className="h-full bg-chart-5" style={{ width: `${share * 100}%` }} />
        </div>
        <p className="mt-2 text-muted-foreground">
          Your side includes anyone near your microphone.
        </p>
      </div>
      {usual && (
        <p>
          <button
            type="button"
            className="rounded-sm text-left underline decoration-border underline-offset-4 outline-none transition-colors hover:decoration-current focus-visible:ring-[3px] focus-visible:ring-ring/50"
            onClick={() => {
              setListFilter({ type: "stats", focus: "usualShare" });
              navigateTo("note-list");
            }}
          >
            Your usual in other calls is {usualRange(usual)}
          </button>
        </p>
      )}
    </div>
  );
}
