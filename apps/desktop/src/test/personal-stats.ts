import type { PersonalStats, StatsDay, StatsPeriod } from "@/lib/types";

const pad = (n: number) => String(n).padStart(2, "0");
export const isoDay = (d: Date) =>
  `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

/** Stats that add up for `days`, all from a Mac and 30 seconds each. `days` begin on the Monday three weeks before this one. */
export function statsFor(
  days: StatsDay[],
  recordings: PersonalStats["recordings"] = [],
): PersonalStats {
  const period = (from: number): StatsPeriod => {
    const span = days.slice(from);
    const recorded = recordings.filter((r) => r.date >= span[0].date);
    const dictations = span.reduce((n, d) => n + d.dictations, 0);
    const words = span.reduce((n, d) => n + d.words, 0);
    return {
      start: span[0].date,
      dictations,
      words,
      dictatedSeconds: dictations * 30,
      timedDictations: dictations,
      devices: words > 0 ? [{ device: "mac", words }] : [],
      recordings: recorded.length,
      recordedSeconds: recorded.reduce((n, r) => n + r.seconds, 0),
    };
  };
  const fourWeeks = period(0);
  return {
    hasDictations: fourWeeks.dictations > 0,
    hasRecordings: recordings.length > 0,
    thisWeek: period(21),
    fourWeeks,
    days,
    pace: { wordsPerMinute: null, dictations: 0 },
    recordings,
  };
}

/** Monday 30 November to Wednesday 23 December 2026: three full weeks and three
 *  days of a fourth. Empty but for `days`, given as `date: [dictations, words, level]`. */
export function personalStats(
  days: Record<string, [number, number, number]> = {},
  over: Partial<PersonalStats> = {},
): PersonalStats {
  const all = Array.from({ length: 24 }, (_, i): StatsDay => {
    const date = isoDay(new Date(2026, 10, 30 + i));
    const [dictations, words, level] = days[date] ?? [0, 0, 0];
    return {
      date,
      dictations,
      words,
      level,
      startUtc: `${date} 06:00:00`,
      endUtc: `${isoDay(new Date(2026, 10, 31 + i))} 06:00:00`,
    };
  });
  return { ...statsFor(all, over.recordings), ...over };
}
