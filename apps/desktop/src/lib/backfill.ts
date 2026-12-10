export const BACKFILL_STEPS_SECONDS = [30, 60, 120, 300] as const;

/// "4:32" for 272 seconds.
export function formatClock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/// Rewind copy, shared by the Rewind button, its menu, Settings › Recording
/// and the shortcut list.
export const START_FROM_EARLIER = "Start from earlier";
export const startFromEarlierTooltip = (availableSeconds: number) =>
  `${START_FROM_EARLIER} · ${formatClock(availableSeconds)} available`;

/// The menu's labels, read under its "Start from" heading.
export const START_FROM_HEADING = "Start from";
export const START_FROM_EARLIEST = "Earliest";
export const stepLabel = (seconds: number) =>
  seconds < 60 ? `${seconds} sec ago` : `${seconds / 60} min ago`;

export const REWIND_DEFINITION =
  "Rewind keeps recent sound in memory, so a recording can start from before you pressed record. Nothing is saved or transcribed until you record. Pausing or quitting clears it.";
export const REWIND_SHORTCUT_DEFINITION =
  "Start a recording from as far back as Rewind goes.";
export const REWIND_SHEET_MIC_DOT =
  "While Rewind is on, your mic is open, so your computer shows its mic-in-use sign (the orange dot on a Mac).";
export const REWIND_SHEET_PAUSE =
  "To pause it, choose Pause Rewind from the YapStack icon in the menu bar or system tray.";
export const REWIND_SHEET_DICTATION =
  "Dictation opens your mic on its own when you use its shortcut, whether Rewind is on or paused.";
