/**
 * The site's curated, user-facing changelog, rendered at /changelog/.
 *
 * CHANGELOG.md at the repo root stays the full engineering record. This file
 * is the short version a person reads before they upgrade: per release, the
 * few changes they would notice, a note for anything they must act on, and a
 * single "Bug fixes and improvements" group. Update it with every release.
 *
 * Leave out: CI, build, dependency, developer-only, sidecar/Cargo feature,
 * Tauri command, logging and internal refactor items. No env vars, migration
 * numbers, WER or benchmark figures, and no file sizes unless essential.
 * Keep to CONTENT_GUIDE.md facts (no speaker identification claims).
 */
import { SITE } from "../config/site";

export interface ChangelogItem {
  /** Short bold title. */
  title: string;
  /** One plain sentence. */
  body: string;
}

export interface ChangelogRelease {
  /** Version without the leading "v", e.g. "1.0.0-alpha.12". Omit for the unreleased entry. */
  version?: string;
  /** YYYY-MM-DD. Omit for the unreleased entry. */
  date?: string;
  /** One line shown above the highlights, e.g. "First public alpha." */
  summary?: string;
  /** Changes a person must act on before or after upgrading. */
  notices?: ChangelogItem[];
  /** The 1–5 changes a person would care about. */
  highlights?: ChangelogItem[];
  /** A plain sentence after the highlights, for anything else worth naming. */
  more?: string;
  /** "Bug fixes and improvements": plain one-line summaries, or a single sentence. */
  fixes?: string[] | string;
}

export const changelog: ChangelogRelease[] = [
  {
    version: "1.0.0-alpha.13",
    date: "2026-11-22",
    summary: "The biggest update since the first alpha: optional encrypted sync, Neural Engine transcription on Apple silicon, more accurate transcripts and much faster long sessions.",
    notices: [
      {
        title: "Needs macOS 14 Sonoma or later",
        body: "The updated app won't open on macOS 13 Ventura, so update macOS first or keep using 1.0.0-alpha.12.",
      },
      {
        title: "Whisper is gone",
        body: "Transcription now uses one engine that covers English and 24 other European languages. If you used Whisper, YapStack switches you over and downloads its model once on first launch.",
      },
      {
        title: "Apple silicon Macs download a new model",
        body: "About 630 MB on first launch. The previous model is deleted once the new one has worked.",
      },
      {
        title: "Sync runs through a relay you host",
        body: "Sync is optional, and there is no hosted sync service. If you host a relay, update it before you update the app.",
      },
    ],
    highlights: [
      {
        title: "Optional end-to-end encrypted sync",
        body: "Keep notes, sessions, transcripts, dictations and audio in step across your devices through a relay you host, which only ever stores encrypted data.",
      },
      {
        title: "Control your sync account",
        body: "Change your password, remove a lost device, turn sync off without signing out, and sign in on a new device with your recovery code even when no other device is left.",
      },
      {
        title: "Transcription on the Neural Engine",
        body: "Apple silicon Macs now transcribe on the Neural Engine and use much less energy; the first load takes about a minute while the model is optimized.",
      },
      {
        title: "GPU transcription on Windows",
        body: "Windows now uses the GPU automatically and falls back to the CPU when the GPU can't start.",
      },
      {
        title: "Long transcripts open and scroll quickly",
        body: "A session with thousands of lines opens at its latest line straight away and scrolls as fast as a short one, even while recording.",
      },
      {
        title: "Copy and export transcripts",
        body: "The session menu can copy a transcript or save it as Markdown or text, either whole or one side only.",
      },
    ],
    fixes: [
      "Fewer missing words in transcripts after a rewind, after long stretches of speech and in chunks that used to come back empty.",
      'Stopping a recording no longer adds a stray "Yeah." or "Okay." to the end.',
      "Disconnecting Bluetooth headphones no longer ends a recording.",
      "Pressing Enter starts a new line in notes again.",
      "Actions sent from the chat bar use the model picked there.",
      "AI citations no longer show up as raw codes or dead links.",
      "Transcription on the CPU is faster.",
      "The status popover shows where transcription really runs.",
      "A Full buffer rewind keeps the oldest seconds of audio.",
      "The transcript no longer jumps while older audio is filled in, and the session list remembers where you scrolled.",
      'The folder dialog leads with "Context for AI".',
      "Editing, hiding and deleting transcript segments works again on upgraded libraries.",
      "Sync keeps working when your devices are on different versions, and tells you when one needs updating.",
      "Synced libraries are fast to browse again, and saving no longer fails during a large first sync.",
      "Model files YapStack no longer uses are cleaned up automatically.",
    ],
  },
  {
    version: "1.0.0-alpha.12",
    date: "2026-07-04",
    highlights: [
      {
        title: "AI Connections and Profiles",
        body: "Set up several AI providers and models, then pick a different one for chat, AI actions and each dictation slot; your existing settings move over automatically.",
      },
      {
        title: "Live Insights",
        body: "A floating overlay keeps a rolling summary, action items, decisions or your own prompt up to date while you record.",
      },
    ],
    fixes: [
      "Deleting a Connection or Profile updates everything that used it.",
      "The recording indicator can be dragged from anywhere on it.",
    ],
  },
  {
    version: "1.0.0-alpha.11",
    date: "2026-05-15",
    highlights: [
      {
        title: "Dictate during a recording",
        body: "Dictation hotkeys now work while a session is recording, and what you dictate stays out of the session transcript.",
      },
    ],
    fixes: [
      "Lower Volume now reduces your current volume by a percentage instead of setting a fixed level; your setting carries over.",
      "Timestamps past an hour read 1:00:00 instead of 60:00.",
      "Right-click actions on transcript lines take effect straight away during a recording.",
      "Drag-select on the transcript starts from anywhere in it.",
      "Timestamps stay correct after your audio device reconnects mid-session.",
      "Double-clicking a chat action no longer runs it twice.",
      "Changes the AI chat makes show up in the session list as they happen.",
      "No stray focus outline on the resize handle.",
    ],
  },
  {
    version: "1.0.0-alpha.10",
    date: "2026-05-04",
    fixes: ["Right-click actions on transcript lines (Edit, Copy, Insert into Notes, Hide, Delete) work again."],
  },
  {
    version: "1.0.0-alpha.9",
    date: "2026-05-03",
    highlights: [
      {
        title: "Follows your audio devices",
        body: "When AirPods drop, a mic is unplugged or you change the system default, recording switches to the new device and tells you which one.",
      },
      {
        title: "Multi-color highlights in notes",
        body: "Highlight in yellow, green, blue, purple or red, with colors that suit both light and dark themes.",
      },
      {
        title: "A better note toolbar",
        body: "The toolbar shows the current heading level and active formatting, adds Link and Code Block, and pasted Markdown code blocks arrive as real code blocks.",
      },
    ],
    fixes: [
      "The sidebar shortcut moved from ⌘B to ⌘\\ so it no longer clashes with bold in notes.",
      "App shortcuts such as ⌘K and ⌘N work while you type in a note.",
      "The formatting bubble stays inside the note.",
      "Note checklists are themed and line up with their text.",
      "Switching to a new default mic is more reliable, including when a dock adds a new audio device.",
      "Internal and blank-named devices no longer appear in the mic picker.",
    ],
  },
  {
    version: "1.0.0-alpha.8",
    date: "2026-05-02",
    highlights: [
      {
        title: "Lower Volume while dictating",
        body: "Dictation can turn your system volume down while you record and restore it when you stop.",
      },
      {
        title: "Live transcription keeps up during a rewind",
        body: "Filling in a long rewind no longer holds up the live transcript.",
      },
    ],
    fixes: [
      "Stopping a session cuts off cleanly at the moment you press stop.",
      "Exported MP3s keep their original sample rate.",
      'The "Processing prior audio" divider sits where the rewind meets live audio.',
      "The lag indicator and the backfill badge show the right state.",
      "The transcription engine recovers by itself after a stuck shutdown.",
    ],
  },
  {
    version: "1.0.0-alpha.7",
    date: "2026-04-30",
    highlights: [
      {
        title: "Folder suggestions",
        body: "While you record, YapStack suggests a folder that matches what's being said, and one click files the session.",
      },
      {
        title: "Ready-made dictation slots",
        body: 'New installs come with "Clean & Focus" and "Engineer" AI dictation slots next to plain dictation.',
      },
      {
        title: "File a session while recording",
        body: "The session menu, with its Folders submenu, now works during a recording.",
      },
    ],
    fixes: [
      "Full buffer rewind works with any amount of buffered audio, even a few seconds.",
      "Engine and recording status live in the title-bar dot.",
      "The session menu offers Stop recording during a recording.",
      "A shortcut already in use is refused with a message naming its owner.",
      "Progress bars for updates and model downloads no longer jump backwards.",
      "Dictation history can show the audio file.",
      "Folder suggestions stop once a session is filed.",
    ],
  },
  {
    version: "1.0.0-alpha.6",
    date: "2026-04-30",
    fixes: ["Dictated text copied on macOS no longer comes out as garbled characters."],
  },
  {
    version: "1.0.0-alpha.5",
    date: "2026-04-28",
    summary: "First public alpha.",
    highlights: [
      {
        title: "Rewind",
        body: "YapStack keeps the last few minutes of your mic and system audio in memory, so you can start transcribing after the conversation has begun.",
      },
      {
        title: "On-device transcription",
        body: "Live transcripts of both sides of a call, made on your computer.",
      },
      {
        title: "Voice dictation",
        body: "Several dictation slots with hold or toggle hotkeys and optional AI clean-up, pasted, copied or saved as a note.",
      },
      {
        title: "AI chat on every session",
        body: "Ask about a session, and let the AI rename, tag, file or save notes for you.",
      },
      {
        title: "Notes, folders and search",
        body: "A rich-text editor with version history, folders and tags, and ⌘K search across sessions, notes and transcripts.",
      },
    ],
    more: "Also included: a system tray and recording indicator, custom global shortcuts, and audio playback at 0.5× to 2×.",
  },
];

/** Anchor id for a release ("unreleased" or "v1-0-0-alpha-12"). */
export const releaseId = (r: ChangelogRelease) => (r.version ? `v${r.version.replace(/[^a-z0-9]+/gi, "-").toLowerCase()}` : "unreleased");

/** Heading text for a release. */
export const releaseName = (r: ChangelogRelease) => (r.version ? `v${r.version}` : "Unreleased");

/** The release's GitHub page, where its installers live. */
export const releaseUrl = (r: ChangelogRelease) => (r.version ? `${SITE.repo}/releases/tag/v${r.version}` : undefined);
