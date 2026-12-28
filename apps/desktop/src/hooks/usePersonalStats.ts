import { useEffect, useRef, useState } from "react";
import { useShallow } from "zustand/react/shallow";
import { useAppStore } from "@/stores/appStore";

function localDay(): string {
  const now = new Date();
  return `${now.toDateString()} ${now.getTimezoneOffset()}`;
}

/** Changes at local midnight and with the time zone. Checked each minute because a timer set for
 *  midnight runs late after the computer sleeps. */
function useLocalDay(): string {
  const [day, setDay] = useState(localDay);
  useEffect(() => {
    const timer = setInterval(() => setDay(localDay()), 60_000);
    return () => clearInterval(timer);
  }, []);
  return day;
}

/** Sync applies what it pulls in batches, seconds apart while it catches up or
 *  follows a recording on another device. */
const SYNC_WAIT_MS = 5_000;

/** Reloads on mount and whenever what the stats are worked out from changes: a
 *  finished recording, a deletion, a new day, or another time zone. A sync batch
 *  waits, so that those after it share its reload. */
function useReload(reload: () => Promise<void>, also?: unknown) {
  // Without the session being recorded, which changes with every line and counts
  // for nothing until it stops.
  const sessions = useAppStore(
    useShallow((s) => s.sessions.filter((row) => row.status === "completed")),
  );
  const syncAppliedSeq = useAppStore((s) => s.syncAppliedSeq);
  const day = useLocalDay();
  const seen = useRef(syncAppliedSeq);
  const waiting = useRef<ReturnType<typeof setTimeout>>(undefined);

  useEffect(() => {
    if (seen.current === syncAppliedSeq) {
      void reload();
      return;
    }
    seen.current = syncAppliedSeq;
    waiting.current ??= setTimeout(() => {
      waiting.current = undefined;
      void reload();
    }, SYNC_WAIT_MS);
  }, [reload, also, sessions, syncAppliedSeq, day]);

  useEffect(
    () => () => {
      clearTimeout(waiting.current);
      waiting.current = undefined;
    },
    [],
  );
}

/** The person's own stats, kept up to date while mounted. */
export function usePersonalStats() {
  const stats = useAppStore((s) => s.personalStats);
  const error = useAppStore((s) => s.personalStatsError);
  const reload = useAppStore((s) => s.loadPersonalStats);
  useReload(reload, useAppStore((s) => s.dictationHistory));
  return { stats, error, reload };
}

/** The user's share of their recent calls, kept up to date in the same way.
 *  Separate because it reads transcripts, and the rest shouldn't wait for it. */
export function useCallStats() {
  const stats = useAppStore((s) => s.callStats);
  const error = useAppStore((s) => s.callStatsError);
  const reload = useAppStore((s) => s.loadCallStats);
  useReload(reload);
  return { stats, error, reload };
}
