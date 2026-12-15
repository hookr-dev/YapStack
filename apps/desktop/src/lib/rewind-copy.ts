/// "5 minutes", "minute" or "30 seconds" for a Rewind length in seconds.
function rewindLength(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  if (s < 60) return `${s} seconds`;
  const minutes = Math.round(s / 60);
  return minutes === 1 ? "minute" : `${minutes} minutes`;
}

/// What the Ready status means, for its tooltip and the status card:
/// "Rewind is keeping the last 5 minutes".
export const rewindKeeping = (seconds: number) =>
  `Rewind is keeping the last ${rewindLength(seconds)}`;
