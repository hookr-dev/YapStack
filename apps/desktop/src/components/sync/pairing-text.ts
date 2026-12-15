/** `m:ss`. */
export function formatSecondsLeft(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** "N notes", for the question. */
export function notesSentence(count: number): string {
  if (count === 0) return "This computer has no notes yet.";
  return count === 1
    ? "The 1 note on this computer will be uploaded."
    : `The ${count} notes on this computer will be uploaded.`;
}
