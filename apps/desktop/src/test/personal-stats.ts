import type { PersonalStats, StatsDay, StatsPeriod } from "@/lib/types";

const pad = (n: number) => String(n).padStart(2, "0");
const iso = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

/** Monday 30 November to Wednesday 23 December 2026: three full weeks and three
 *  days of a fourth. Empty but for `days`, given as `date: [dictations, words, level]`. */
export function personalStats(
  days: Record<string, [number, number, number]> = {},
  over: Partial<PersonalStats> = {},
): PersonalStats {
  const all = Array.from({ length: 24 }, (_, i): StatsDay => {
    const date = iso(new Date(2026, 10, 30 + i));
    const [dictations, words, level] = days[date] ?? [0, 0, 0];
    return {
      date,
      dictations,
      words,
      level,
      startUtc: `${date} 06:00:00`,
      endUtc: `${iso(new Date(2026, 10, 31 + i))} 06:00:00`,
    };
  });
  const recordings = over.recordings ?? [];
  const period = (from: number): StatsPeriod => {
    const span = all.slice(from);
    const recorded = recordings.filter((r) => r.date >= span[0].date);
    return {
      start: span[0].date,
      days: span.length,
      dictations: span.reduce((n, d) => n + d.dictations, 0),
      words: span.reduce((n, d) => n + d.words, 0),
      activeDays: span.filter((d) => d.dictations > 0).length,
      recordings: recorded.length,
      recordedSeconds: recorded.reduce((n, r) => n + r.seconds, 0),
    };
  };
  return {
    hasDictations: Object.keys(days).length > 0,
    hasRecordings: recordings.length > 0,
    thisWeek: period(21),
    fourWeeks: period(0),
    days: all,
    pace: { wordsPerMinute: null, dictations: 0 },
    recordings,
    ...over,
  };
}
