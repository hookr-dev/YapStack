import { useEffect, useState } from "react";
import { useAppStore } from "@/stores/appStore";

/** Changes at local midnight. Checked each minute because a timer set for
 *  midnight runs late after the computer sleeps. */
function useToday(): string {
  const [today, setToday] = useState(() => new Date().toDateString());
  useEffect(() => {
    const timer = setInterval(() => setToday(new Date().toDateString()), 60_000);
    return () => clearInterval(timer);
  }, []);
  return today;
}

/** The person's own stats, reloaded while mounted whenever the lists they are
 *  worked out from change: a new dictation, a finished recording, a deletion, a
 *  sync batch, or a new day. */
export function usePersonalStats() {
  const stats = useAppStore((s) => s.personalStats);
  const error = useAppStore((s) => s.personalStatsError);
  const reload = useAppStore((s) => s.loadPersonalStats);
  const dictations = useAppStore((s) => s.dictationHistory);
  const sessions = useAppStore((s) => s.sessions);
  const syncAppliedSeq = useAppStore((s) => s.syncAppliedSeq);
  const today = useToday();

  useEffect(() => {
    void reload();
  }, [reload, dictations, sessions, syncAppliedSeq, today]);

  return { stats, error, reload };
}
