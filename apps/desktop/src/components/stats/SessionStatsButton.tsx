import { useEffect, useState, type ReactNode } from "react";
import { ChartNoAxesColumn } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useAfterClose } from "@/hooks/useAfterClose";
import { getSessionStats, type DbSegment } from "@/lib/db";
import type { SessionStats, UsualShare, WithoutStats } from "@/lib/types";
import { useAppStore } from "@/stores/appStore";
import { percent, usualRange } from "./format";

/// Why there is no share, by what was recorded: in a meeting in person, everyone is
/// on the microphone.
const WITHOUT: Record<WithoutStats, string> = {
  notRecorded: "Stats are for finished recordings.",
  nothingSaid: "The transcript shows no speech.",
  oneTrack: "An iPhone records everyone in one track, so your share can't be worked out.",
  onlyYou: "Only the microphone was recorded, so there's nothing to compare it with.",
  onlyOthers: "Only the computer's sound was recorded, so there's no share to show.",
  // "Shows", because lines may have been hidden or deleted.
  noneFromYou: "The transcript shows no speech from the microphone.",
  noneFromOthers: "The transcript shows no speech from the computer.",
  short: "Your share needs a call of 10 minutes or more.",
  littleSpeech: "Your share needs 5 minutes of speech or more.",
  copiedLines:
    "The microphone picked up the speakers, so your share isn't shown until you hide those lines.",
  copiesWithoutShare: "The microphone picked up the speakers, so your share can't be worked out.",
};

/// Worked out again whenever the lines change: hiding one, or a synced edit, can
/// change the share. The old one stays until the new one is in.
function useSessionStats(sessionId: string, segments: DbSegment[]) {
  const [stats, setStats] = useState<SessionStats | "failed" | null>(null);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let current = true;
    getSessionStats(sessionId).then(
      (found) => current && setStats(found),
      (e) => {
        console.error("Failed to load session stats:", e);
        if (current) setStats("failed");
      },
    );
    return () => {
      current = false;
    };
  }, [sessionId, segments, attempt]);
  return { stats, retry: () => setAttempt((n) => n + 1) };
}

interface Props {
  sessionId: string;
  segments: DbSegment[];
  /// Starts the review of copied lines, when there are some to review.
  onReview?: () => void;
}

/// A finished recording's length and line count, which open the user's own part in
/// it. Give it the session's id as its key: open belongs to one session.
export function SessionStatsButton({ summary, onReview, ...props }: Props & { summary: string }) {
  const [open, setOpen] = useState(false);
  const { afterClose, onCloseAutoFocus } = useAfterClose();
  useEffect(() => {
    const handler = () => setOpen(true);
    window.addEventListener("yapstack:open-session-stats", handler);
    return () => window.removeEventListener("yapstack:open-session-stats", handler);
  }, []);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <Tooltip>
        <TooltipTrigger asChild>
          <PopoverTrigger asChild>
            <Button
              variant="ghost"
              size="xs"
              className="gap-1.5 font-normal text-muted-foreground aria-expanded:bg-accent aria-expanded:text-accent-foreground"
            >
              <span className="sr-only">Session stats: </span>
              {summary}
              <ChartNoAxesColumn />
            </Button>
          </PopoverTrigger>
        </TooltipTrigger>
        <TooltipContent aria-hidden="true">Session stats</TooltipContent>
      </Tooltip>
      <PopoverContent
        align="end"
        aria-label="Session stats"
        className="text-xs"
        onCloseAutoFocus={onCloseAutoFocus}
      >
        <Stats
          {...props}
          onReview={
            onReview &&
            (() => {
              afterClose(onReview);
              setOpen(false);
            })
          }
        />
      </PopoverContent>
    </Popover>
  );
}

function Stats({ sessionId, segments, onReview }: Props) {
  const { stats, retry } = useSessionStats(sessionId, segments);
  if (!stats) return <Loading />;
  if (stats === "failed") {
    return (
      <WithAction
        action={
          <Button variant="outline" size="xs" onClick={retry}>
            Try again
          </Button>
        }
      >
        <p role="alert">Couldn&apos;t load these stats</p>
      </WithAction>
    );
  }
  if (stats.kind === "share") {
    return <Share sessionId={sessionId} share={stats.share} usual={stats.usual} />;
  }
  return (
    <WithAction
      action={
        stats.reason === "copiedLines" &&
        onReview && (
          <Button variant="outline" size="xs" onClick={onReview}>
            Review copied lines
          </Button>
        )
      }
    >
      <p>{WITHOUT[stats.reason]}</p>
    </WithAction>
  );
}

function WithAction({ action, children }: { action: ReactNode; children: ReactNode }) {
  return (
    <div className="flex flex-col items-start gap-3">
      {children}
      {action}
    </div>
  );
}

function Loading() {
  return (
    <div role="status">
      <span className="sr-only">Loading session stats</span>
      <div className="h-16 animate-pulse rounded-md bg-muted/50 motion-reduce:animate-none" />
    </div>
  );
}

function Share({
  sessionId,
  share,
  usual,
}: {
  sessionId: string;
  share: number;
  usual: UsualShare | null;
}) {
  const listFilter = useAppStore((s) => s.listFilter);
  const setListFilter = useAppStore((s) => s.setListFilter);
  const navigateTo = useAppStore((s) => s.navigateTo);
  return (
    <div className="flex flex-col gap-4">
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
              setListFilter({
                type: "stats",
                focus: "usualShare",
                backTo: listFilter,
                backToSession: sessionId,
              });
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
