/**
 * Site-wide constants. Product facts here describe the code on `main`, which
 * is the release this site goes live with (owner decision 2026-11-06).
 */
export const SITE = {
  name: "YapStack",
  url: "https://yapstack.app",
  repo: "https://github.com/hookr-dev/YapStack",
  releases: "https://github.com/hookr-dev/YapStack/releases/latest",
  changelogOnGithub: "https://github.com/hookr-dev/YapStack/blob/main/CHANGELOG.md",
  issues: "https://github.com/hookr-dev/YapStack/issues",
  contributing: "https://github.com/hookr-dev/YapStack/blob/main/CONTRIBUTING.md",
  security: "https://github.com/hookr-dev/YapStack/blob/main/SECURITY.md",
  license: "AGPL-3.0-only",
  licenseUrl: "https://www.gnu.org/licenses/agpl-3.0.html",
  tagline: "Private, open-source meeting notes, transcription and voice dictation for Mac and Windows.",
  summary:
    "YapStack is a free, open-source (AGPL-3.0-only) desktop app for macOS and Windows. It records mic and system audio, transcribes speech on your own computer (English and 24 other European languages), keeps audio, transcripts and notes together on your disk, and doubles as system-wide voice dictation. AI features are optional and work with any OpenAI-compatible endpoint, including local models. Optional end-to-end-encrypted sync runs through a relay you host yourself.",
  operatingSystem: "macOS 14+, Windows (x64)",
  platforms: {
    mac: { label: "macOS", file: ".dmg", note: "macOS 14 or later." },
    win: { label: "Windows", file: ".exe", note: "Windows x64 installer." },
  },
  themeColor: { dark: "#141211", light: "#f6f3ef" },
} as const;

/** Feature groups, in mega-menu column order. */
export const FEATURE_GROUPS = [
  { id: "capture", label: "Capture & transcribe" },
  { id: "dictation", label: "Voice dictation" },
  { id: "ai", label: "AI" },
  { id: "notes", label: "Notes & search" },
  { id: "desktop", label: "Desktop & sync" },
] as const;

export type FeatureGroup = (typeof FEATURE_GROUPS)[number]["id"];

export const SCREENSHOTS = ["session", "ai-chat", "dictation", "rewind", "search"] as const;
export type ScreenshotName = (typeof SCREENSHOTS)[number];

export const DEMOS = [
  "transcript",
  "rewind",
  "dictation",
  "citations",
  "palette",
  "privacy",
  "tray",
  "insights",
  "sync",
  "waveform",
  "providers",
  "shortcuts",
] as const;
export type DemoName = (typeof DEMOS)[number];

/**
 * Default shortcuts shown as keyboard chips in a feature page hero, keyed by
 * the feature's path. Taken from apps/desktop/src/lib/shortcuts.ts and the
 * default dictation slots (README). Content can still use <Kbd> inline.
 */
export const FEATURE_SHORTCUTS: Record<string, { label: string; mac: string; win: string }[]> = {
  "/features/rewind/": [{ label: "New session with Rewind", mac: "⌘⌥R", win: "Ctrl+Alt+R" }],
  "/features/meeting-transcription/": [
    { label: "New session", mac: "⌘⌥N", win: "Ctrl+Alt+N" },
    { label: "Stop recording", mac: "⌘⌥S", win: "Ctrl+Alt+S" },
  ],
  "/features/bot-free-recording/": [{ label: "New session", mac: "⌘⌥N", win: "Ctrl+Alt+N" }],
  "/features/voice-dictation/": [
    { label: "Raw Dictation", mac: "⌃⇧D", win: "Ctrl+Shift+D" },
    { label: "Clean & Focus", mac: "⌃⇧C", win: "Ctrl+Shift+C" },
    { label: "Engineer", mac: "⌃⇧X", win: "Ctrl+Shift+X" },
  ],
  "/features/ai-dictation-cleanup/": [
    { label: "Clean & Focus", mac: "⌃⇧C", win: "Ctrl+Shift+C" },
    { label: "Engineer", mac: "⌃⇧X", win: "Ctrl+Shift+X" },
  ],
  "/features/search-and-organize/": [{ label: "Search", mac: "⌘K", win: "Ctrl+K" }],
  "/features/ai-meeting-notes/": [{ label: "Toggle chat", mac: "⌘J", win: "Ctrl+J" }],
  "/features/notes-and-transcripts/": [{ label: "New note", mac: "⌘⌥.", win: "Ctrl+Alt+." }],
  "/features/desktop-integration/": [
    { label: "New session", mac: "⌘⌥N", win: "Ctrl+Alt+N" },
    { label: "Rewind", mac: "⌘⌥R", win: "Ctrl+Alt+R" },
    { label: "New note", mac: "⌘⌥.", win: "Ctrl+Alt+." },
  ],
};
