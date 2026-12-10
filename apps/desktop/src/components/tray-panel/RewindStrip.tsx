import { useState, type KeyboardEvent, type PointerEvent } from "react";
import { Button } from "@/components/ui/button";
import { formatTime } from "@/lib/utils";

/** Bars the strip draws, and so the bins it asks Rust for. */
export const REWIND_BINS = 72;

/** How far back a recording starts: a number of seconds, or as far back as
 *  Rewind holds when it starts. */
export type StartPoint = number | "all";

/** Oldest first, the order the strip reads. */
const PRESETS: { at: StartPoint; label: string }[] = [
  { at: "all", label: "All" },
  { at: 300, label: "5 min" },
  { at: 120, label: "2 min" },
  { at: 60, label: "1 min" },
  { at: 30, label: "30 s" },
];

/** The latest start the strip offers; any later is just Record. */
const NEAREST = 5;
const STEP = 5;
const BIG_STEP = 30;
const SNAP_PX = 5;

const clamp01 = (x: number) => Math.min(1, Math.max(0, x));

export interface RewindStripProps {
  /** Peak levels, oldest first, spanning `seconds`. */
  bins: number[];
  seconds: number;
  /** Seconds Rewind holds right now. */
  kept: number;
  onStart: (at: StartPoint) => void;
}

/** The Rewind buffer drawn as the audio it is, and a slider over it: pick
 *  where a recording starts, see the part it keeps lit, then Start. */
export function RewindStrip({ bins, seconds, kept, onStart }: RewindStripProps) {
  const [picked, setPicked] = useState<StartPoint>(30);
  /** The preset a pointer or focus is on, lit as a preview of what it keeps. */
  const [hot, setHot] = useState<StartPoint | null>(null);
  const at: StartPoint = picked === "all" || picked >= kept ? "all" : picked;
  const ago = (p: StartPoint) => (p === "all" ? kept : p);
  const span = seconds > 0 ? seconds : kept;
  const x = (p: StartPoint) => clamp01(1 - ago(p) / span);
  const bars = bins.length > 0 ? bins : Array<number>(REWIND_BINS).fill(0);
  const label = at === "all" ? `all ${formatTime(kept)}` : `${formatTime(at)} ago`;

  const presets = PRESETS.filter((p) => p.at === "all" || p.at < kept).map((p) =>
    p.at === "all" ? { ...p, label: `All ${formatTime(kept)}` } : p,
  );
  // A preset that drops out under the pointer never fires its leave, so only a shown one previews.
  const preview = presets.some((p) => p.at === hot) ? hot : null;
  const lit = x(preview ?? at);

  const pick = (back: number) => setPicked(Math.max(NEAREST, Math.round(back)));

  /** A press near a preset's tick lands on it; a drag goes wherever the pointer is, so fine picks
   *  next to a preset stay reachable. */
  const point = (e: PointerEvent<HTMLDivElement>, snaps: boolean) => {
    const r = e.currentTarget.getBoundingClientRect();
    const f = clamp01((e.clientX - r.left) / r.width);
    const snap = snaps && presets.find((p) => Math.abs(x(p.at) - f) * r.width <= SNAP_PX);
    if (snap) setPicked(snap.at);
    else pick(span * (1 - f));
  };

  const step = (e: KeyboardEvent<HTMLDivElement>) => {
    const by = e.shiftKey ? BIG_STEP : STEP;
    const move = {
      ArrowLeft: () => pick(ago(at) + by),
      ArrowRight: () => pick(ago(at) - by),
      Home: () => setPicked("all"),
      End: () => pick(NEAREST),
    }[e.key];
    if (!move) return;
    e.preventDefault();
    move();
  };

  return (
    <div className="mt-2.5">
      <div className="mb-1.5 flex items-center justify-between text-xs text-muted-foreground">
        <Button variant="outline" size="xs" className="tabular-nums" onClick={() => onStart(at)}>
          {at === "all" ? `Start with ${label}` : `Start from ${label}`}
        </Button>
        <span className="tabular-nums">{formatTime(kept)} kept</span>
      </div>
      <div
        role="slider"
        tabIndex={0}
        aria-label="Start point"
        aria-valuemin={Math.min(NEAREST, Math.round(kept))}
        aria-valuemax={Math.round(kept)}
        aria-valuenow={Math.round(ago(at))}
        aria-valuetext={label}
        onPointerDown={(e) => {
          if (e.button !== 0) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          point(e, true);
        }}
        onPointerMove={(e) => {
          if (e.currentTarget.hasPointerCapture(e.pointerId)) point(e, false);
        }}
        onKeyDown={step}
        className="relative mr-[5px] flex h-[26px] cursor-ew-resize touch-none items-center gap-[1.5px] rounded-sm outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
      >
        {bars.map((level, i) => (
          <i
            key={i}
            data-lit={i / bars.length >= lit - 0.0001 || undefined}
            className="min-w-px flex-1 rounded-full bg-muted-foreground/35 transition-colors duration-[80ms] ease-linear data-[lit]:bg-foreground motion-reduce:transition-none"
            style={{ height: `${Math.round(Math.max(0.12, Math.min(1, level)) * 100)}%` }}
          />
        ))}
        <span
          aria-hidden
          className="pointer-events-none absolute -inset-y-0.5 w-0.5 -translate-x-1/2 rounded-full bg-foreground"
          style={{ left: `${x(at) * 100}%` }}
        />
        <span aria-hidden className="absolute inset-y-0.5 -right-[5px] w-[1.5px] rounded-full bg-foreground" />
      </div>
      <div aria-hidden className="relative mt-0.5 mr-[5px] h-1">
        {presets.map((p) => (
          <i
            key={p.label}
            data-hot={p.at === preview || undefined}
            className="absolute inset-y-0 w-px bg-muted-foreground data-[hot]:bg-foreground"
            style={{ left: `min(${x(p.at) * 100}%, 100% - 1px)` }}
          />
        ))}
      </div>
      <div role="group" aria-label="Start from" className="mt-1.5 flex rounded-lg border p-0.5">
        {presets.map((p) => (
          <button
            key={p.label}
            type="button"
            aria-label={`Start point ${p.label}`}
            aria-pressed={p.at === at}
            onClick={() => setPicked(p.at)}
            onPointerEnter={() => setHot(p.at)}
            onPointerLeave={() => setHot(null)}
            onFocus={() => setHot(p.at)}
            onBlur={() => setHot(null)}
            className="h-5 flex-1 rounded-md px-1 text-xs font-medium tabular-nums whitespace-nowrap text-muted-foreground outline-none transition-colors duration-150 hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 aria-pressed:bg-accent aria-pressed:text-accent-foreground motion-reduce:transition-none"
          >
            {p.label}
          </button>
        ))}
      </div>
    </div>
  );
}
