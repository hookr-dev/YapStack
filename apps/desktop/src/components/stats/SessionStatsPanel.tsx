import { useEffect, useRef, useState, type ReactNode } from "react";
import { Pause, Play, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { getSessionStats, type DbSegment } from "@/lib/db";
import type { LongestStretch, SessionStats, SessionTalk, WithoutStats } from "@/lib/types";
import { cn, formatDuration, formatTime } from "@/lib/utils";
import { useAppStore } from "@/stores/appStore";
import { percent, usualRange } from "./format";
import { Mark, ShareBar } from "./marks";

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
/// change every figure. The old ones stay until the new ones are in.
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
  onPlay,
  onPause,
  onClose,
  className,
}: {
  id: string;
  sessionId: string;
  segments: DbSegment[];
  /// Starts the review of copied lines, when there are some to review.
  onReview?: () => void;
  /// Plays the recording from a time. Absent when its audio can't be played.
  onPlay?: (seconds: number) => void;
  onPause?: () => void;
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
    body = <Talk talk={stats} onPlay={onPlay} onPause={onPause} />;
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
      {["h-16", "h-12", "h-11", "h-11"].map((height, i) => (
        <div
          key={i}
          className={`${height} animate-pulse rounded-md bg-muted/50 motion-reduce:animate-none`}
        />
      ))}
    </div>
  );
}

function Talk({
  talk,
  onPlay,
  onPause,
}: {
  talk: SessionTalk;
  onPlay?: (seconds: number) => void;
  onPause?: () => void;
}) {
  const setListFilter = useAppStore((s) => s.setListFilter);
  const navigateTo = useAppStore((s) => s.navigateTo);
  const spokeIn = talk.parts.filter(Boolean).length;
  return (
    <div className="flex flex-col gap-6">
      <div>
        <p className="mb-1.5 flex items-baseline justify-between text-xs text-muted-foreground">
          <span className="text-lg font-semibold text-foreground tabular-nums">
            You {percent(talk.share)}
          </span>
          <span>Everyone else</span>
        </p>
        <ShareBar share={talk.share} className="h-3" />
        {talk.usual && (
          <p className="mt-2 text-xs">
            <button
              type="button"
              className="rounded-sm underline decoration-border underline-offset-4 outline-none transition-colors hover:decoration-current focus-visible:ring-[3px] focus-visible:ring-ring/50"
              onClick={() => {
                setListFilter({ type: "stats", focus: "usualShare" });
                navigateTo("note-list");
              }}
            >
              Your usual in other calls is {usualRange(talk.usual)}
            </button>
          </p>
        )}
      </div>
      <div>
        <p className="mb-1.5 text-xs">
          You spoke in{" "}
          <span className="font-semibold tabular-nums">
            {spokeIn} of {talk.parts.length}
          </span>{" "}
          five-minute parts
        </p>
        <div aria-hidden="true">
          <div className="flex gap-1">
            {talk.parts.map((spoke, i) => (
              <Mark
                key={i}
                level={spoke ? 3 : 0}
                className="h-3 min-w-0"
                style={{ flex: i === talk.parts.length - 1 ? talk.lastPart : 1 }}
              />
            ))}
          </div>
          <div className="mt-1 flex justify-between text-2xs/4 text-muted-foreground">
            <span>Start</span>
            <span>End</span>
          </div>
        </div>
      </div>
      <dl className="flex flex-col gap-6">
        <div>
          <dt className="text-xs text-muted-foreground">Times you spoke</dt>
          <dd className="text-lg font-semibold tabular-nums">
            {talk.timesSpoken.toLocaleString()}
          </dd>
        </div>
        {talk.longest && (
          <Longest stretch={talk.longest} onPlay={onPlay} onPause={onPause} />
        )}
      </dl>
    </div>
  );
}

function Longest({
  stretch: { start, seconds },
  onPlay,
  onPause,
}: {
  stretch: LongestStretch;
  onPlay?: (seconds: number) => void;
  onPause?: () => void;
}) {
  const playing = useAppStore(
    (s) => s.isPlaying && s.playbackTime >= start - 0.5 && s.playbackTime < start + seconds,
  );
  return (
    <div>
      <dt className="text-xs text-muted-foreground">Longest stretch</dt>
      <dd className="flex items-center justify-between gap-2">
        <span className="tabular-nums">
          <span className="text-lg font-semibold">{length(seconds)}</span>{" "}
          <span className="text-xs text-muted-foreground">at {formatTime(start)}</span>
        </span>
        {onPlay && (
          <Button
            variant="outline"
            size="xs"
            aria-label={playing ? "Pause longest stretch" : "Play longest stretch"}
            onClick={() => (playing ? onPause?.() : onPlay(start))}
          >
            {playing ? <Pause /> : <Play />}
            {playing ? "Pause" : "Play"}
          </Button>
        )}
      </dd>
    </div>
  );
}

function length(seconds: number): string {
  const whole = Math.max(1, Math.round(seconds));
  return whole < 60 ? `${whole} s` : formatDuration(whole);
}
