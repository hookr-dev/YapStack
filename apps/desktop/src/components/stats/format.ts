import type { UsualShare } from "@/lib/types";

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n.toLocaleString()} ${n === 1 ? one : many}`;
}

/** Local midnight-to-midnight day for a `YYYY-MM-DD` from the stats. */
export function localDay(date: string): Date {
  const [y, m, d] = date.split("-").map(Number);
  return new Date(y, m - 1, d);
}

export function shortDate(date: string): string {
  return localDay(date).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

/** A share from 0 to 1 as a whole number. Someone who spoke a little is never at
 *  0%, nor at 100% when others did. */
export function percent(share: number): string {
  if (share > 0 && share < 0.005) return "<1%";
  if (share < 1 && share >= 0.995) return ">99%";
  return `${Math.round(share * 100)}%`;
}

export function usualRange({ low, high }: UsualShare): string {
  const [from, to] = [low, high].map((share) => Math.round(share * 100));
  return from === to ? `${to}%` : `${from}–${to}%`;
}

export function minutes(seconds: number): string {
  if (seconds <= 0) return "";
  if (seconds < 60) return "<1 min";
  return `${Math.round(seconds / 60).toLocaleString()} min`;
}
