import { useEffect, useState } from "react";
import { EVENTS, listenEvent } from "@/lib/events";
import { cn } from "@/lib/utils";

const REST_SCALE = 0.18;

/** The live mic level as a ripple of `count` bars in the current text colour:
 *  the newest level sits in the middle bar and older ones move outward,
 *  tapering toward the ends. Moves only while Rust streams `audio-level`. */
export function LevelBars({ count, className }: { count: number; className?: string }) {
  const center = (count - 1) / 2;
  const depth = Math.ceil(center) + 1;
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
    <span className={cn("flex h-[18px] items-center gap-[2.5px]", className)} aria-hidden>
      {Array.from({ length: count }, (_, i) => {
        const age = Math.round(Math.abs(i - center));
        const taper = 1 - (age / count) * 0.9;
        const scale = Math.max(REST_SCALE, (history[age] ?? 0) * taper);
        return (
          <i
            key={i}
            data-testid="level-bar"
            className="h-full w-[2.5px] rounded-full bg-current transition-transform duration-[70ms] ease-linear motion-reduce:transition-none"
            style={{ transform: `scaleY(${scale.toFixed(3)})` }}
          />
        );
      })}
    </span>
  );
}
