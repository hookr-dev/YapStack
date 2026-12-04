/** How long ago a result landed, in a few words, ticking while shown. */
export function ageOf(generatedAt: string | null, now: number): string | null {
  if (!generatedAt) return null;
  const seconds = Math.max(0, Math.round((now - Date.parse(generatedAt)) / 1000));
  if (seconds < 10) return "Just now";
  if (seconds < 60) return `${seconds} s ago`;
  return `${Math.floor(seconds / 60)} min ago`;
}

/** Stops a press inside the surface from reaching the surface itself. */
export const press =
  (run: () => void) =>
  (e: React.MouseEvent): void => {
    e.stopPropagation();
    run();
  };
