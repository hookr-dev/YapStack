import { useEffect, useState } from "react";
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

/** The person's own stats, reloaded while mounted whenever the lists they are
 *  worked out from change: a new dictation, a finished recording, a deletion, a
 *  sync batch, a new day, or another time zone. */
export function usePersonalStats() {
  const stats = useAppStore((s) => s.personalStats);
  const error = useAppStore((s) => s.personalStatsError);
  const reload = useAppStore((s) => s.loadPersonalStats);
  const dictations = useAppStore((s) => s.dictationHistory);
  const sessions = useAppStore((s) => s.sessions);
  const syncAppliedSeq = useAppStore((s) => s.syncAppliedSeq);
  const day = useLocalDay();

  useEffect(() => {
    void reload();
  }, [reload, dictations, sessions, syncAppliedSeq, day]);

  return { stats, error, reload };
}

/** The user's share of their recent calls, kept up to date in the same way.
 *  Separate because it reads transcripts, and the rest shouldn't wait for it. */
export function useCallStats() {
  const stats = useAppStore((s) => s.callStats);
  const error = useAppStore((s) => s.callStatsError);
  const reload = useAppStore((s) => s.loadCallStats);
  const sessions = useAppStore((s) => s.sessions);
  const syncAppliedSeq = useAppStore((s) => s.syncAppliedSeq);
  const day = useLocalDay();

  useEffect(() => {
    void reload();
  }, [reload, sessions, syncAppliedSeq, day]);

  return { stats, error, reload };
}
