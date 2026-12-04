import { useEffect, useState } from "react";
import { commands } from "@/lib/tauri";

export interface CaptureLevels {
  mic: number | null;
  system: number | null;
}

export interface CaptureLevelHistory {
  /// Oldest first; the last entry is the current level. A source that isn't
  /// capturing reads 0.
  mic: number[];
  system: number[];
}

/// Calls `onLevels` with the RMS of the last 200 ms of each source every
/// 100 ms until the returned stop function runs.
function pollCaptureLevels(onLevels: (levels: CaptureLevels) => void) {
  let stopped = false;
  const timer = window.setInterval(async () => {
    try {
      const r = await commands.peekCaptureEnergy(0.2);
      if (!stopped && r.status === "ok") {
        onLevels({ mic: r.data.mic_rms, system: r.data.system_rms });
      }
    } catch {
      /* probe fails while capture is setting up; ignore */
    }
  }, 100);
  return () => {
    stopped = true;
    window.clearInterval(timer);
  };
}

/// RMS of the last 200 ms of each source, polled every 100 ms while mounted.
export function useCaptureLevels(): CaptureLevels {
  const [levels, setLevels] = useState<CaptureLevels>({
    mic: null,
    system: null,
  });
  useEffect(() => pollCaptureLevels(setLevels), []);
  return levels;
}

/// The last `length` polled levels of each source, for drawing a short
/// rolling trace. Starts flat.
export function useCaptureLevelHistory(length: number): CaptureLevelHistory {
  const [history, setHistory] = useState<CaptureLevelHistory>(() => ({
    mic: Array<number>(length).fill(0),
    system: Array<number>(length).fill(0),
  }));
  useEffect(
    () =>
      pollCaptureLevels((levels) =>
        setHistory((h) => ({
          mic: [...h.mic.slice(1 - length), levels.mic ?? 0],
          system: [...h.system.slice(1 - length), levels.system ?? 0],
        })),
      ),
    [length],
  );
  return history;
}
