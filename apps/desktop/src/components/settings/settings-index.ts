import type { SettingsPageId } from "@/components/SettingsPanel";
import { SHORTCUTS } from "@/lib/shortcuts";
import { LEAVES_TITLE } from "./privacy-copy";
import { FLOW_TITLE } from "./transcription-copy";

/// One searchable settings row. The row renders `data-setting-id={id}` on its
/// page; `inAdvanced` rows sit behind that page's Advanced fold.
export interface SettingEntry {
  id: string;
  page: SettingsPageId;
  title: string;
  /// Hand-written synonyms, including the technical words the pages no
  /// longer show, so people who know the old names still land somewhere.
  keywords: readonly string[];
  inAdvanced?: true;
  /// A field inside an item editor: search opens the list's likeliest item
  /// and lands on this field (`data-item-field`) in the list `list`.
  item?: { list: string; field: string };
}

const SPEECH_ENGINE_WORDS = [
  "parakeet",
  "nvidia",
  "whisper",
  "model",
  "engine",
  "neural engine",
  "accelerator",
  "core ml",
  "coreml",
  "gpu",
  "cpu",
];

export const SETTINGS_INDEX: readonly SettingEntry[] = [
  {
    id: "theme",
    page: "general",
    title: "Theme",
    keywords: ["appearance", "dark mode", "light mode", "match system", "colors"],
  },
  {
    id: "launch-at-login",
    page: "general",
    title: "Launch at login",
    keywords: ["startup", "autostart", "open at login", "start automatically"],
  },
  {
    id: "analytics",
    page: "general",
    title: "Share anonymous usage analytics",
    keywords: ["privacy", "telemetry", "tracking", "usage data"],
  },
  {
    id: "recording-indicator",
    page: "general",
    title: "Recording indicator",
    keywords: ["floating indicator", "overlay", "recording badge"],
  },
  {
    id: "capture-source",
    page: "recording",
    title: "Capture source",
    keywords: ["microphone", "mic", "system audio", "computer sound", "mixed", "screen recording"],
  },
  {
    id: "input-device",
    page: "recording",
    title: "Input device",
    keywords: ["microphone", "mic", "headset", "audio input"],
  },
  {
    id: "buffer-size",
    page: "recording",
    title: "Rewind length",
    keywords: ["buffer size", "rewind", "backfill", "pre-roll", "retroactive", "history", "minutes", "memory"],
  },
  {
    id: "audio-format",
    page: "recording",
    title: "Saved audio format",
    keywords: ["mp3", "wav", "export", "file format", "compression"],
  },
  {
    id: "audio-quality",
    page: "recording",
    title: "Saved audio quality",
    keywords: ["mp3", "kbps", "bitrate", "file size", "compression"],
  },
  {
    id: "save-location",
    page: "recording",
    title: "Saved audio location",
    keywords: ["save location", "folder", "directory", "path", "where recordings go"],
  },
  {
    id: "mic-boost",
    page: "recording",
    title: "Microphone boost",
    keywords: ["gain", "mic gain", "mic volume boost", "loud", "quiet", "microphone volume"],
    inAdvanced: true,
  },
  {
    id: "system-boost",
    page: "recording",
    title: "Computer sound boost",
    keywords: ["gain", "system gain", "system audio", "volume boost", "loud", "quiet"],
    inAdvanced: true,
  },
  {
    id: "languages",
    page: "transcription",
    title: "Languages",
    keywords: ["language", "english", "multilingual", "supported languages", "accuracy"],
  },
  {
    id: "speech-flow",
    page: "transcription",
    title: FLOW_TITLE,
    keywords: [
      ...SPEECH_ENGINE_WORDS,
      "speech recognition",
      "transcription engine",
      "on device",
      "vad",
      "voice activity",
      "silence",
    ],
  },
  {
    id: "providers",
    page: "ai",
    title: "Providers",
    keywords: [
      "connection",
      "connections",
      "connect",
      "profile",
      "profiles",
      "api key",
      "openai",
      "openrouter",
      "ollama",
      "lm studio",
      "llama.cpp",
      "local server",
      "base url",
      "endpoint",
    ],
  },
  {
    id: "models",
    page: "ai",
    title: "Models",
    keywords: ["model", "default model", "profile", "chat", "summary", "actions", "test"],
  },
  {
    id: "dictation",
    page: "dictation",
    title: "Voice dictation",
    keywords: ["dictate", "voice typing", "speech to text", "push to talk"],
  },
  {
    id: "activation-mode",
    page: "dictation",
    title: "Activation mode",
    keywords: ["hold", "toggle", "push to talk", "press to start"],
  },
  {
    id: "lower-volume",
    page: "dictation",
    title: "Lower volume while dictating",
    keywords: ["duck", "ducking", "mute", "quiet system audio"],
  },
  {
    id: "dictation-slots",
    page: "dictation",
    title: "Dictation slots",
    keywords: ["slot", "dictation mode", "add slot"],
  },
  {
    id: "dictation-slot-shortcut",
    page: "dictation",
    title: "Dictation slot shortcut",
    keywords: ["keybind", "hotkey", "push to talk"],
    item: { list: "dictation-slots", field: "shortcut" },
  },
  {
    id: "dictation-slot-style",
    page: "dictation",
    title: "Dictation slot style",
    keywords: ["verbatim", "standard", "formal", "casual", "filler words"],
    item: { list: "dictation-slots", field: "style" },
  },
  {
    id: "dictation-slot-ai",
    page: "dictation",
    title: "Dictation slot AI rewrite",
    keywords: ["ai rewrite", "prompt", "instructions", "model", "profile"],
    item: { list: "dictation-slots", field: "model" },
  },
  {
    id: "dictation-slot-output",
    page: "dictation",
    title: "Dictation slot output",
    keywords: ["output", "paste", "clipboard", "copy", "new note"],
    item: { list: "dictation-slots", field: "output" },
  },
  {
    id: "personal-words",
    page: "dictation",
    title: "Your words",
    keywords: ["personal words", "vocabulary", "dictionary", "custom words", "spelling", "names", "jargon"],
  },
  {
    id: "duck-amount",
    page: "dictation",
    title: "Reduce volume by",
    keywords: ["duck", "ducking", "percentage", "volume"],
  },
  {
    id: "insights",
    page: "insights",
    title: "Live insights",
    keywords: ["insight", "ai commentary", "overlay"],
  },
  {
    id: "default-insight",
    page: "insights",
    title: "Default insight",
    keywords: ["auto-load", "auto start", "session start"],
  },
  {
    id: "insight-list",
    page: "insights",
    title: "Insights",
    keywords: ["insight", "add insight"],
  },
  {
    id: "insight-type",
    page: "insights",
    title: "Insight type",
    keywords: ["type", "template", "glossary", "summary", "decisions", "questions"],
    item: { list: "insight-list", field: "type" },
  },
  {
    id: "insight-cadence",
    page: "insights",
    title: "How often an insight updates",
    keywords: ["cadence", "how often", "threshold", "settle", "min gap", "max wait"],
    item: { list: "insight-list", field: "cadence" },
  },
  {
    id: "insight-model",
    page: "insights",
    title: "Insight model",
    keywords: ["model", "profile"],
    item: { list: "insight-list", field: "model" },
  },
  {
    id: "insight-prompt",
    page: "insights",
    title: "Insight prompt",
    keywords: ["prompt", "system prompt", "instructions"],
    item: { list: "insight-list", field: "prompt" },
  },
  {
    id: "sync",
    page: "sync",
    title: "Sync",
    keywords: [
      "devices",
      "account",
      "sign in",
      "sign out",
      "password",
      "server",
      "relay",
      "self-hosted",
      "encryption",
      "end-to-end",
      "audio backup",
      "downloaded audio",
      "connection",
    ],
  },
  {
    id: "agent-access",
    page: "agents",
    title: "Let AI apps read my library",
    keywords: ["agents", "mcp", "model context protocol", "ai apps", "library access", "claude", "codex", "cursor"],
  },
  {
    id: "agent-view",
    page: "agents",
    title: "What apps can read",
    keywords: ["by default", "folders", "hide folder", "dictations", "notes", "permissions"],
  },
  {
    id: "agent-setup",
    page: "agents",
    title: "Set up an app",
    keywords: ["connection", "connect", "config", "connection test", "install", "mcp"],
  },
  {
    id: "agent-activity",
    page: "agents",
    title: "Recent activity",
    keywords: ["agents", "history", "usage", "clear activity"],
  },
  {
    id: "shortcuts",
    page: "shortcuts",
    title: "Keyboard shortcuts",
    keywords: ["shortcut", "keybind", "hotkey", "key binding", "reset all", "dictation shortcut"],
  },
  ...SHORTCUTS.map(
    (s): SettingEntry => ({
      id: `shortcut-${s.id}`,
      page: "shortcuts",
      title: s.label,
      keywords: [s.description, "shortcut", "keybind", "hotkey"],
    }),
  ),
  {
    id: "diagnostics",
    page: "advanced",
    title: "Diagnostics",
    keywords: ["copy debug info", "debug info", "debug", "accelerator", "engine", "metrics", "lag", "troubleshoot", "support"],
  },
  {
    id: "logs",
    page: "advanced",
    title: "Logs",
    keywords: ["log", "console", "errors", "debug"],
  },
  {
    id: "speech-details",
    page: "advanced",
    title: "Speech details",
    keywords: [...SPEECH_ENGINE_WORDS, "download", "model files", "ane"],
  },
  {
    id: "clear-all-sessions",
    page: "advanced",
    title: "Clear all sessions",
    keywords: ["delete", "erase", "wipe", "reset", "your data"],
  },
  {
    id: "updates",
    page: "about",
    title: "Check for updates",
    keywords: ["version", "update", "upgrade", "release"],
  },
  {
    id: "welcome",
    page: "about",
    title: "Setup guide",
    keywords: ["show the welcome", "welcome", "onboarding", "tour", "replay", "checklist", "get started"],
  },
  {
    id: "what-leaves",
    page: "about",
    title: LEAVES_TITLE,
    keywords: ["privacy", "data", "uploaded", "cloud", "offline", "what is sent"],
  },
];

/// Lowercase and strip diacritics, so "resume" finds "résumé".
function fold(text: string): string {
  return text.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase();
}

const SEARCHABLE = SETTINGS_INDEX.map((entry) => ({
  entry,
  title: fold(entry.title),
  keywords: entry.keywords.map(fold),
}));

/// Title hits rank above synonym hits, and prefix hits above substring hits.
/// Index order breaks ties, so results read in page order.
export function searchSettings(query: string): SettingEntry[] {
  const q = fold(query.trim());
  if (!q) return [];
  const rank = ({ title, keywords }: (typeof SEARCHABLE)[number]) => {
    if (title.startsWith(q)) return 0;
    if (title.includes(q)) return 1;
    if (keywords.some((k) => k.startsWith(q))) return 2;
    if (keywords.some((k) => k.includes(q))) return 3;
    return null;
  };
  return SEARCHABLE.flatMap((s) => {
    const r = rank(s);
    return r === null ? [] : [{ entry: s.entry, r }];
  })
    .sort((a, b) => a.r - b.r)
    .map((hit) => hit.entry);
}
