import { clsx, type ClassValue } from "clsx"
import { extendTailwindMerge } from "tailwind-merge"

// Our custom font size, so `cn` doesn't read it as a text color and drop
// one when a color class follows.
const twMerge = extendTailwindMerge({ extend: { theme: { text: ["2xs"] } } })

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs))
}

/** Strip HTML tags and collapse whitespace — for plain-text rendering of Tiptap notes. */
export function stripHtml(html: string): string {
  return html.replace(/<[^>]*>/g, " ").replace(/\s+/g, " ").trim();
}

/** Count word-like tokens in `text`, Unicode-aware. A token is a letter run
 *  (with internal combining marks, digits, apostrophes or hyphens) or a digit
 *  run, so punctuation-only and whitespace-only strings count as 0. Used by the
 *  Live Insights trigger to measure accumulated new speech.
 *
 *  Known limitation: scripts without spaces (e.g. CJK) under-count — a run of
 *  ideographs counts as a single token. Acceptable for the trigger's purpose. */
export function countWords(text: string): number {
  const matches = text.normalize("NFC").match(/\p{L}[\p{L}\p{M}\p{N}'’-]*|\p{N}+/gu);
  return matches ? matches.length : 0;
}

/** Format byte count to human-readable string (e.g. "142 MB", "1.5 GB"). */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024)
    return `${(bytes / (1024 * 1024)).toFixed(0)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

/** Format seconds to a compact duration string (e.g. "2m 30s", "45s"). */
export function formatDuration(seconds: number): string {
  const mins = Math.floor(seconds / 60);
  const secs = Math.floor(seconds % 60);
  if (mins === 0) return `${secs}s`;
  return `${mins}m ${secs}s`;
}

/** Format seconds offset to a timestamp. Adds an hours bucket past 60min ("1:23:45"). */
export function formatTime(offsetSeconds: number): string {
  const total = Math.max(0, Math.floor(offsetSeconds));
  const hours = Math.floor(total / 3600);
  const mins = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  const ss = secs.toString().padStart(2, "0");
  if (hours > 0) {
    return `${hours}:${mins.toString().padStart(2, "0")}:${ss}`;
  }
  return `${mins}:${ss}`;
}

/** Format elapsed milliseconds to a duration. Adds an hours bucket past 60min ("01:23:45"). */
export function formatElapsed(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(total / 3600);
  const mins = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  const mm = mins.toString().padStart(2, "0");
  const ss = secs.toString().padStart(2, "0");
  if (hours > 0) {
    return `${hours.toString().padStart(2, "0")}:${mm}:${ss}`;
  }
  return `${mm}:${ss}`;
}

// SQLite writes naive timestamps (no timezone marker) but stores UTC; we
// append `Z` so JS parses them as UTC rather than local. ISO strings from
// `toISOString()` already end in `Z` (or an offset like `+02:00`) — appending
// a second `Z` to those would yield `Invalid Date`.
const HAS_TZ = /Z$|[+-]\d{2}:?\d{2}$/;

/** A relative time label for `at` (epoch ms) as seen at `now`
 *  (e.g. "Just now", "5m ago", "2d ago"). */
export function relativeTime(at: number, now: number): string {
  const seconds = Math.floor((now - at) / 1000);
  if (seconds < 60) return "Just now";
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  const days = Math.floor(hours / 24);
  if (days < 7) return `${days}d ago`;
  return new Date(at).toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
  });
}

/** {@link relativeTime} for a database date string, as of now. */
export function formatRelativeTime(dateStr: string): string {
  const date = new Date(HAS_TZ.test(dateStr) ? dateStr : dateStr + "Z");
  return relativeTime(date.getTime(), Date.now());
}

/** Get a human-readable day label for a date string (e.g. "Today", "Yesterday"). */
export function getDayLabel(dateStr: string): string {
  const date = new Date(HAS_TZ.test(dateStr) ? dateStr : dateStr + "Z");
  const now = new Date();
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const sessionDay = new Date(
    date.getFullYear(),
    date.getMonth(),
    date.getDate(),
  );
  const diffDays = Math.floor(
    (today.getTime() - sessionDay.getTime()) / 86400000,
  );

  if (diffDays === 0) return "Today";
  if (diffDays === 1) return "Yesterday";
  return date.toLocaleDateString(undefined, {
    weekday: "long",
    month: "short",
    day: "numeric",
  });
}

interface SessionGroup<T> {
  label: string;
  sessions: T[];
}

/** Group sessions by day label using their `created_at` field. */
export function groupSessionsByDay<T extends { created_at: string }>(
  sessions: T[],
): SessionGroup<T>[] {
  const groups: SessionGroup<T>[] = [];
  let currentLabel = "";
  for (const session of sessions) {
    const label = getDayLabel(session.created_at);
    if (label !== currentLabel) {
      currentLabel = label;
      groups.push({ label, sessions: [session] });
    } else {
      groups[groups.length - 1].sessions.push(session);
    }
  }
  return groups;
}

/** Full capture source display labels. */
export const SOURCE_LABELS_FULL = {
  MicOnly: "Mic Only",
  SystemOnly: "System Only",
  Mixed: "Mixed",
} as const;

/** Whether the current platform is macOS. */
export const isMac = /Mac|iPod|iPhone|iPad/.test(navigator.userAgent);

/** One key of a shortcut as a keycap shows it. `word` names a symbol glyph
 *  under it on the keycap (a Mac modifier, an arrow), and is empty when the
 *  glyph is already a word. */
export interface KeyPart {
  glyph: string;
  word: string;
}

const key = (glyph: string, word = ""): KeyPart => ({ glyph, word });
/** Named keys that read the same on every platform. */
const SHARED_KEY: Record<string, KeyPart> = {
  arrowup: key("↑", "up"),
  arrowdown: key("↓", "down"),
  arrowleft: key("←", "left"),
  arrowright: key("→", "right"),
  space: key("Space"),
  " ": key("Space"),
  tab: key("Tab"),
  escape: key("Esc"),
  esc: key("Esc"),
};
const MAC_KEY: Record<string, KeyPart> = {
  ...SHARED_KEY,
  mod: key("⌘", "command"),
  ctrl: key("⌃", "control"),
  shift: key("⇧", "shift"),
  alt: key("⌥", "option"),
  backspace: key("⌫", "delete"),
  enter: key("↩", "return"),
  return: key("↩", "return"),
};
const OTHER_KEY: Record<string, KeyPart> = {
  ...SHARED_KEY,
  mod: key("Ctrl"),
  ctrl: key("Ctrl"),
  shift: key("Shift"),
  alt: key("Alt"),
  backspace: key("Backspace"),
  enter: key("Enter"),
  return: key("Enter"),
};
/** Global-shortcut names ("CommandOrControl", "Control") as app-binding names. */
const KEY_ALIAS: Record<string, string> = { commandorcontrol: "mod", control: "ctrl" };

/**
 * The keys of a binding, app ("mod+shift+n") or global
 * ("CommandOrControl+Shift+N"): ⌘ ⇧ N on a Mac, Ctrl Shift N elsewhere.
 */
export function shortcutKeyParts(binding: string, mac: boolean = isMac): KeyPart[] {
  return binding.split("+").map((part) => {
    const lower = part.toLowerCase();
    const name = KEY_ALIAS[lower] ?? lower;
    return (mac ? MAC_KEY : OTHER_KEY)[name] ?? key(part.charAt(0).toUpperCase() + part.slice(1));
  });
}

/** The glyph of each key of a binding, as `shortcutKeyParts` names them. */
export function shortcutKeys(binding: string): string[] {
  return shortcutKeyParts(binding).map((k) => k.glyph);
}

/** Whether the current platform is Windows. */
export const isWindows = /Windows/.test(navigator.userAgent);

/**
 * Convert a binding string like "mod+shift+n" to a display string like "⌘⇧N".
 * On non-Mac: "Ctrl+Shift+N".
 */
export function formatShortcutDisplay(binding: string): string {
  return shortcutKeys(binding).join(isMac ? "" : "+");
}

/**
 * Format a Tauri global-shortcut binding ("CommandOrControl+Shift+N",
 * "Control+Shift+D") for display. Symbols on Mac, "Ctrl+…" on others.
 */
export function formatGlobalShortcutDisplay(binding: string): string {
  if (!binding) return "Not set";
  return shortcutKeys(binding).join(isMac ? "" : "+");
}

/** A click handler that runs `run` without letting the click reach the
 *  surface around it. */
export const press =
  (run: () => void) =>
  (e: React.MouseEvent): void => {
    e.stopPropagation();
    run();
  };
