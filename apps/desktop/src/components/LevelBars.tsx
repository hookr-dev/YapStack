import { useEffect, useState } from "react";
import { EVENTS, listenEvent } from "@/lib/events";
import { cn } from "@/lib/utils";

const BAR_HEIGHT = 18;
const BAR_WIDTH = 3;

/** The live mic level as a ripple of `count` bars in the current text colour:
 *  the newest level sits in the middle bar and older ones move outward,
 *  tapering toward the ends. Moves only while Rust streams `audio-level`.
 *  Whole-pixel bars, so they stay crisp at 100% scale. */
export function LevelBars({ count, className }: { count: number; className?: string }) {
  const center = (count - 1) / 2;
  // An even count has two middle bars; both show the newest level.
  const depth = Math.floor(center) + 1;
  const [history, setHistory] = useState<number[]>(() => Array(depth).fill(0));

  useEffect(() => {
    const unlisten = listenEvent(EVENTS.AUDIO_LEVEL, ({ source, level }) => {
      if (source === "mic") setHistory((h) => [level, ...h.slice(0, depth - 1)]);
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [depth]);

  return (
    <span className={cn("flex items-center gap-0.5", className)} style={{ height: BAR_HEIGHT }} aria-hidden>
      {Array.from({ length: count }, (_, i) => {
        const age = Math.floor(Math.abs(i - center));
        const taper = 1 - (age / count) * 0.9;
        // Silence rests as a round dot, as tall as the bar is wide.
        const height = Math.max(BAR_WIDTH, (history[age] ?? 0) * taper * BAR_HEIGHT);
        return (
          <i
            key={i}
            data-testid="level-bar"
            className="rounded-full bg-current transition-[height] duration-[95ms] ease-(--ease-state) motion-reduce:transition-none"
            style={{ width: BAR_WIDTH, height: `${height.toFixed(2)}px` }}
          />
        );
      })}
    </span>
  );
}
