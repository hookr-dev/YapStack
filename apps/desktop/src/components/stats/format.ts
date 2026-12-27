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

export function minutes(seconds: number): string {
  if (seconds <= 0) return "";
  if (seconds < 60) return "<1 min";
  return `${Math.round(seconds / 60).toLocaleString()} min`;
}
