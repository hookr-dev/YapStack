import { useState, type PointerEvent } from "react";
import { formatTime } from "@/lib/utils";

/** Bars the strip draws, and so the bins it asks Rust for. */
export const REWIND_BINS = 72;

/** How far back a mark starts a recording: a number of seconds, or as far
 *  back as Rewind holds. */
export type StartPoint = number | "all";

/** Oldest on the left, like the strip, so each mark sits under its moment. */
const MARKS: { at: StartPoint; label: string }[] = [
  { at: "all", label: "All" },
  { at: 120, label: "2 min" },
  { at: 60, label: "1 min" },
  { at: 30, label: "30 s" },
];

const ago = (at: StartPoint, kept: number) => (at === "all" ? kept : at);

function caption(at: StartPoint) {
  if (at === "all") return "Start from as far back as possible";
  return `Start from ${MARKS.find((m) => m.at === at)!.label} ago`;
}

export interface RewindStripProps {
  /** Peak levels, oldest first, spanning `seconds`. */
  bins: number[];
  seconds: number;
  /** Seconds Rewind holds right now. */
  kept: number;
  onStart: (at: StartPoint) => void;
}

/** The Rewind buffer drawn as the audio it is. Pointing at the strip or a
 *  mark lights the part a recording would keep; each mark starts one. */
export function RewindStrip({ bins, seconds, kept, onStart }: RewindStripProps) {
  const [hot, setHot] = useState<StartPoint | null>(null);
  const reach = hot === null ? null : ago(hot, kept);
  const span = seconds > 0 ? seconds : kept;
  const bars = bins.length > 0 ? bins : Array<number>(REWIND_BINS).fill(0);
  const usable = (at: StartPoint) => kept > 0 && (at === "all" || at < kept);

  const point = (e: PointerEvent<HTMLDivElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    const secondsAgo = kept * (1 - Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)));
    const nearest = MARKS.filter((m) => usable(m.at)).reduce<StartPoint | null>(
      (best, m) =>
        best === null ||
        Math.abs(ago(m.at, kept) - secondsAgo) < Math.abs(ago(best, kept) - secondsAgo)
          ? m.at
          : best,
      null,
    );
    setHot(nearest);
  };

  return (
    <div className="mt-2.5">
      <div className="mb-[5px] flex items-baseline justify-between text-menu-meta text-muted-foreground">
        {hot === null ? (
          <span>Start from earlier</span>
        ) : (
          <span className="font-medium text-foreground">{caption(hot)}</span>
        )}
        <span className="tabular-nums">{formatTime(kept)} kept</span>
      </div>
      <div
        aria-hidden
        onPointerMove={point}
        onPointerLeave={() => setHot(null)}
        className="relative flex h-[26px] items-center gap-[1.5px] pr-[5px]"
      >
        {bars.map((level, i) => {
          const secondsAgo = span * (1 - i / bars.length);
          const lit = reach !== null && secondsAgo <= reach + 0.01;
          return (
            <i
              key={i}
              data-lit={lit || undefined}
              className="min-w-px flex-1 rounded-[1px] bg-foreground/20 transition-colors duration-[80ms] ease-linear data-[lit]:bg-foreground/85 motion-reduce:transition-none"
              style={{ height: `${Math.round(Math.max(0.12, Math.min(1, level)) * 100)}%` }}
            />
          );
        })}
        <span className="absolute inset-y-0.5 right-0 w-[1.5px] rounded-[1px] bg-foreground" />
      </div>
      <div className="-mx-1.5 mt-[3px] flex justify-between">
        {MARKS.map(({ at, label }) => (
          <button
            key={label}
            type="button"
            disabled={!usable(at)}
            aria-label={caption(at)}
            data-hot={hot === at || undefined}
            onPointerEnter={() => setHot(at)}
            onPointerLeave={() => setHot(null)}
            onFocus={() => setHot(at)}
            onBlur={() => setHot(null)}
            onClick={() => onStart(at)}
            className="h-6 min-w-[34px] rounded-[6px] px-1.5 text-menu-meta font-medium tabular-nums whitespace-nowrap text-muted-foreground outline-none transition-colors duration-[120ms] hover:bg-foreground/8 hover:text-foreground hover:duration-[80ms] focus-visible:ring-2 focus-visible:ring-ring active:bg-foreground/12 disabled:opacity-40 data-[hot]:bg-foreground/8 data-[hot]:text-foreground motion-reduce:transition-none"
          >
            {at === "all" ? `All ${formatTime(kept)}` : label}
          </button>
        ))}
      </div>
    </div>
  );
}
