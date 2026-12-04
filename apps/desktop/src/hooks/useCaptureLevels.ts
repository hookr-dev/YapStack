import { useEffect, useState } from "react";
import { commands } from "@/lib/tauri";

export interface CaptureLevels {
  mic: number | null;
  system: number | null;
}

/// RMS of the last 200 ms of each source, polled every 100 ms while mounted.
export function useCaptureLevels(): CaptureLevels {
  const [levels, setLevels] = useState<CaptureLevels>({
    mic: null,
    system: null,
  });

  useEffect(() => {
    let cancelled = false;
    const timer = window.setInterval(async () => {
      try {
        const r = await commands.peekCaptureEnergy(0.2);
        if (!cancelled && r.status === "ok") {
          setLevels({ mic: r.data.mic_rms, system: r.data.system_rms });
        }
      } catch {
        /* probe fails while capture is setting up; ignore */
      }
    }, 100);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  return levels;
}
