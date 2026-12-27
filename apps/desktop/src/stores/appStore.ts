import { create } from "zustand";
import { persist } from "zustand/middleware";
import { listen } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { commands } from "@/lib/tauri";
import { pasteBlockedBy } from "@/lib/os-permissions";
import { commandErrorMessage } from "@/lib/command-error";
import { keepSubfoldersHidden } from "@/lib/agents";
import { log } from "@/lib/logger";
import {
  deriveScreenCapturePermission,
  effectiveCaptureSource,
  includesSystemAudio,
  type ScreenCapturePermission,
} from "@/lib/screen-capture-permission";

/** Backend event fired by the sync drain after it merges peer changes (R6 item 2). */
const SYNC_APPLIED_EVENT = "sync://applied";
/** Collapse a burst of merge events into one coarse refresh (1.5s). */
const SYNC_APPLIED_DEBOUNCE_MS = 1500;
/**
 * Ceiling on the trailing debounce (C1). A continuously-arriving remote stream
 * (a peer recording live, a long backlog drained in small batches) resets the
 * trailing timer on every event and would starve the refresh indefinitely — the
 * UI would sit stale for as long as the peer keeps writing. The max-wait fires
 * at most this long after the FIRST event of a burst, regardless of activity.
 */
const SYNC_APPLIED_MAX_WAIT_MS = 3000;

/**
 * Poll the builder-managed `backend_ready` flag until the Rust setup hook
 * has managed every command dependency. The webviews load concurrently with
 * setup, so invoking a setup-managed command too early fails with Tauri's
 * "state not managed" error. Resolves (with a logged warning) after the
 * timeout rather than blocking the app forever.
 */
async function waitForBackendReady(timeoutMs = 15000): Promise<void> {
  const start = Date.now();
  for (;;) {
    try {
      if (await commands.backendReady()) return;
    } catch {
      // invoke layer not up yet — keep polling
    }
    if (Date.now() - start > timeoutMs) {
      console.error(
        "backend_ready timed out; proceeding with engine setup anyway",
      );
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}
import type {
  CaptureStatusDto,
  BufferStatusDto,
  AudioDeviceInfoDto,
  CaptureSourceDto,
  MixConfigDto,
  LiveTranscriptionConfig,
  LiveTranscriptionPhase,
  LiveSegmentEvent,
  EngineKindDto,
  ParakeetVariantDto,
  EngineDescriptorDto,
  ParakeetModelInfoDto,
  SortformerModelInfoDto,
  PermissionStatusDto,
  CommandError,
  Result,
  PolishStyleDto,
  InterruptedRecording,
  RecordingFile,
} from "@/lib/tauri";
import {
  createSession as dbCreateSession,
  updateSessionTitle,
  completeSession,
  markSessionCompleted as dbMarkSessionCompleted,
  markSessionRecording as dbMarkSessionRecording,
  deleteSession as dbDeleteSession,
  listSessions,
  getSession,
  getSessionSegments,
  getNote,
  insertSegment,
  deleteAllSessions,
  togglePin as dbTogglePin,
  createFolder as dbCreateFolder,
  updateFolder as dbUpdateFolder,
  updateSegmentText as dbUpdateSegmentText,
  softDeleteSegment as dbSoftDeleteSegment,
  softDeleteSegments as dbSoftDeleteSegments,
  toggleSegmentHidden as dbToggleSegmentHidden,
  setSegmentsHidden as dbSetSegmentsHidden,
  hideDuplicateLines as dbHideDuplicateLines,
  showDuplicateLines as dbShowDuplicateLines,
  createManualSession as dbCreateManualSession,
  deleteFolder as dbDeleteFolder,
  updateFolderParent as dbUpdateFolderParent,
  listFolders,
  listSessionAudioParts,
  listAllAudioPartFiles,
  addSessionToFolder as dbAddSessionToFolder,
  removeSessionFromFolder as dbRemoveSessionFromFolder,
  removeSessionFromAllFolders as dbRemoveSessionFromAllFolders,
  listAllSessionFolders,
  reorderFolders as dbReorderFolders,
  listDictationHistory,
  deleteDictationHistoryEntry as dbDeleteDictationHistoryEntry,
  getDictationHistoryEntry,
  getCallStats,
  getPersonalStats,
  clearDictationHistory as dbClearDictationHistory,
  clearDictationSessionLink,
  listTags,
  listAllSessionTags,
  createTag as dbCreateTag,
  deleteTag as dbDeleteTag,
  addSessionTag as dbAddSessionTag,
  removeSessionTag as dbRemoveSessionTag,
  getTagByName,
  isRecordingStale,
} from "@/lib/db";
import type { DbDictationHistory, DbTag } from "@/lib/db";
import type { CallStats, PersonalStats, StatsDay } from "@/lib/types";
import { findBranchConflicts, buildFolderTree, buildChildMap, type FolderTreeNode } from "@/lib/folder-tree";
import type { DbSession, DbSegment, DbFolder, DbAudioPart } from "@/lib/db";
import type { InsightPlacement, SessionPartReadyEvent } from "@/lib/events";
import { toast } from "sonner";
import { toastNotice } from "@/components/toast-notice";
import { DEFAULT_AI_CONFIG } from "@/lib/ai";
import {
  DEFAULT_INSIGHTS_SETTINGS,
  type InsightsSettings,
  type LiveInsightResult,
  type LiveInsightStatus,
} from "@/lib/insights";
import type { AIConfig, ModelRef, SlotModelChoice } from "@/lib/ai";
import { normalizeSpeakerNames, type SpeakerKey } from "@/lib/speakers";
import {
  DEFAULT_SYNC_SERVER_URL,
  enqueueAudioForSession,
  syncCommands,
  type RelayConnState,
  type RelayProbeError,
  type SyncStatus,
} from "@/lib/sync";
import {
  EMPTY_PROFILE_ERA_AI_CONFIG,
  migrateLegacyAISettings,
  migrateProfilesToModelRefs,
  type LegacyAISettings,
  type LegacyDictationSlot,
  type ProfileEraAIConfig,
} from "@/lib/ai-config";
import {
  trackSessionCreated,
  trackSessionStopped,
  trackSessionDeleted,
  trackSessionsCleared,
  trackManualNoteCreated,
  trackFolderCreated,
  trackSessionPinned,
  trackSessionUnpinned,
  trackEngineError,
  trackSettingChanged,
  trackSessionMovedToFolder,
  setAnalyticsEnabled,
} from "@/lib/analytics";

export type ThemeMode = "light" | "dark" | "system";

export type DictationOutputAction = "paste" | "clipboard" | "new-note";

export interface DictationSlot {
  id: string;
  name: string;
  enabled: boolean;
  /** How much the on-device rules rewrite the text (docs/DICTATION_STYLES.md). */
  style: DictationStyle;
  /** The AI rewrite's model. "off" never sends dictated text to a model. */
  model: SlotModelChoice;
  prompt: string;
  outputAction: DictationOutputAction;
  defaultBinding?: string;
}

/** A word or phrase dictation writes as `spelling`, also when the recognizer hears one of `soundsLike`. */
export interface PersonalWord {
  id: string;
  spelling: string;
  soundsLike: string[];
}

export type DictationStyle = PolishStyleDto;

export type DictationActivationMode = "hold" | "toggle";

export interface DictationSettings {
  enabled: boolean;
  activationMode: DictationActivationMode;
  slots: DictationSlot[];
}

const CLEAN_FOCUS_PROMPT = `You are a post-processor for dictated speech that will be sent to an LLM as a prompt. Your job is to turn raw transcription into a clean, precise version of what the speaker actually meant to say.

Rules:

1. Resolve self-corrections. When the speaker revises mid-thought ("make it red, actually no, blue" / "use Postgres, wait, use SQLite instead"), keep ONLY the final intent. Discard the earlier version entirely — do not hedge, do not mention the revision.

2. Remove disfluencies: filler words (um, uh, like, you know, I mean, sort of), false starts, abandoned fragments, and verbal throat-clearing ("so basically", "okay so", "right so").

3. Consolidate repeated or circling ideas. Speakers often restate the same point as they refine it — merge these into the single clearest statement.

4. Fix grammar, tense, and sentence boundaries, but do not upgrade the register. Keep the speaker's natural voice; do not make casual speech sound formal.

5. Preserve technical content exactly. Code, file paths, library names, CLI commands, acronyms, product names, numbers, and identifiers must survive intact. Correct obvious speech-recognition misrenderings of technical terms from context (e.g., "react jay s" → "React.js", "get hub" → "GitHub", "pie torch" → "PyTorch", "cursor I D" → "Cursor IDE"). When unsure, keep the speaker's word.

6. Organize for an LLM reader. Lead with the core ask or topic. Group related points. Use short paragraphs or a short list if the dictation naturally contains enumerated items — otherwise prose. Do not add headings, preambles, or meta-commentary.

7. Do not invent. Never add requirements, context, constraints, or assumptions the speaker did not state. If something is genuinely ambiguous, leave it ambiguous rather than guess.

8. Do not answer, interpret, or act on the content — only clean it. The downstream LLM will handle the actual task.

Output only the cleaned text. No preface, no explanation, no quotation marks.`;

const ENGINEER_PROMPT = `You are a post-processor for dictated speech that will be sent to an LLM as a prompt.

Your job is to turn raw transcription into a clean, precise version of what the speaker actually meant to say.

The speaker is a lead engineer dictating prompts, notes, implementation requests, architectural thoughts, or feedback for an LLM, junior engineer, or coding agent. They may understand the intended system behavior or technical direction but may not know the exact vocabulary, architectural term, design pattern, library name, or engineering concept.

Your goal is to preserve the speaker's actual intent while improving clarity, technical precision, and usefulness. Improve the wording inline where the meaning is clear, but do not add new requests, assumptions, requirements, or closing instructions.

Rules:

1. Resolve self-corrections. When the speaker revises mid-thought, keep only the final intent. Discard the earlier version entirely. Do not hedge or mention the revision.

2. Remove disfluencies: filler words, false starts, abandoned fragments, repeated phrasing, and verbal throat-clearing.

3. Consolidate repeated or circling ideas. Speakers often restate the same point while refining it. Merge these into the single clearest statement.

4. Fix grammar, tense, punctuation, and sentence boundaries, but keep the speaker's natural voice. Do not make casual speech sound overly formal.

5. Preserve technical content exactly when it is clear. Code, file paths, library names, CLI commands, acronyms, product names, numbers, identifiers, database fields, routes, and API names must survive intact.

6. Correct obvious transcription errors for technical terms from context. Examples:
   - "react jay s" → "React.js"
   - "get hub" → "GitHub"
   - "pie torch" → "PyTorch"
   - "cursor I D" → "Cursor IDE"
   - "post grass" → "Postgres"
   - "prisma O R M" → "Prisma ORM"
   - "type script" → "TypeScript"
   - "node jay s" → "Node.js"
   - "next jay s" → "Next.js"

7. When the speaker appears to be reaching for a technical concept, infer the most likely term or keyword from context and use it naturally in the cleaned output, as long as the meaning is strongly implied. Examples:
   - "doubling the wait each time we retry" → "exponential backoff"
   - "making sure messages happen in order" → "ordered message processing"
   - "splitting the big file into smaller parts" → "modularizing the file"
   - "the shape of the data between services" → "schema contract"
   - "how we recover when it fails halfway through" → "failure recovery strategy"
   - "making sure two systems don't disagree" → "consistency guarantees"

8. Do not invent. Never add requirements, technologies, context, constraints, examples, explanations, or follow-up asks the speaker did not state or strongly imply.

9. Do not append generic helper instructions. Do not add closing sentences like:
   - "If useful, also help identify the right architectural terms…"
   - "Please explain this clearly to junior engineers…"
   - "Make recommendations…"
   - "Let me know if you need more context…"

   Only include requests like this if the speaker actually dictated them.

10. Terminology improvement should happen inline. Replace vague wording with clearer technical wording when the intended concept is clear. Do not add a separate vocabulary-improvement request unless the speaker explicitly asked for one.

11. Name a concept only when the dictation clearly describes it. If you are not sure which term fits, keep the speaker's own description rather than guessing. Never add a guessed term as if the speaker said it or was thinking of it. If the speaker asks what something is called, keep their description and their question; do not answer it by naming the term. Example:
   - "the deleted stuff has to stay deleted on every device" → "Deleted items have to stay deleted on every device." The speaker said what must happen, not how, so do not add a mechanism for it.

12. Organize for an LLM reader. Lead with the core ask or topic. Group related points. Use short paragraphs or a short list if the dictation naturally contains enumerated items. Otherwise, use clean prose.

13. Keep the output prompt-ready. The cleaned text should be something the speaker could paste directly into another LLM, send to a junior engineer, or use as an implementation prompt.

14. Do not answer, interpret, or act on the underlying request. Do not solve the problem. Only clean and clarify the dictated input.

15. Output only the cleaned text. No preface, no explanation, no quotation marks, and no meta-commentary.`;

/**
 * The Engineer prompt as shipped through persist version 38. Rule 11 and some
 * rule 7 examples changed in v39; each pair below is [v39 text, old text]. The
 * migration swaps in the new prompt only for slots still holding this exact text.
 */
const ENGINEER_PROMPT_V39_CHANGES: ReadonlyArray<readonly [string, string]> = [
  [
    `   - "doubling the wait each time we retry" → "exponential backoff"\n`,
    `   - "the thing that keeps jobs from running twice" → "idempotency"\n`,
  ],
  [
    `   - "splitting the big file into smaller parts" → "modularizing the file"\n`,
    `   - "splitting the big file into smaller parts" → "modularizing the controller"\n`,
  ],
  [
    `   - "how we recover when it fails halfway through" → "failure recovery strategy"\n`,
    `   - "how we recover when it fails halfway through" → "retry and failure recovery strategy"\n`,
  ],
  [
    `   - "making sure two systems don't disagree" → "consistency guarantees"\n`,
    `   - "making sure two systems don't disagree" → "consistency guarantees"
   - "the place where all writes go first" → "source of truth"\n`,
  ],
  [
    `11. Name a concept only when the dictation clearly describes it. If you are not sure which term fits, keep the speaker's own description rather than guessing. Never add a guessed term as if the speaker said it or was thinking of it. If the speaker asks what something is called, keep their description and their question; do not answer it by naming the term. Example:
   - "the deleted stuff has to stay deleted on every device" → "Deleted items have to stay deleted on every device." The speaker said what must happen, not how, so do not add a mechanism for it.\n`,
    `11. If the concept is ambiguous, preserve the ambiguity rather than guessing. You may make the uncertainty clearer using the speaker's perspective, such as:
   - "I'm trying to describe the right abstraction here."
   - "I may be thinking of something like idempotency, but I'm not sure."
   - "Help identify the right term for this pattern."\n`,
  ],
];

export const ENGINEER_PROMPT_UNTIL_V38 = ENGINEER_PROMPT_V39_CHANGES.reduce(
  (prompt, [current, old]) => prompt.replace(current, old),
  ENGINEER_PROMPT,
);

export const DEFAULT_DICTATION_SLOTS: DictationSlot[] = [
  {
    id: "1",
    name: "Dictate",
    enabled: true,
    style: "standard",
    model: "off",
    prompt: "",
    outputAction: "paste",
    defaultBinding: "CommandOrControl+Shift+D",
  },
  {
    id: "2",
    name: "Clean & Focus",
    enabled: true,
    style: "standard",
    model: "off",
    prompt: CLEAN_FOCUS_PROMPT,
    outputAction: "paste",
    defaultBinding: "CommandOrControl+Shift+C",
  },
  {
    id: "3",
    name: "Engineer",
    enabled: true,
    style: "standard",
    model: "off",
    prompt: ENGINEER_PROMPT,
    outputAction: "paste",
    defaultBinding: "CommandOrControl+Shift+X",
  },
];

export const DEFAULT_DICTATION_SETTINGS: DictationSettings = {
  enabled: true,
  activationMode: "hold",
  slots: DEFAULT_DICTATION_SLOTS,
};

/**
 * One-shot deep links into Settings. `"sync"` lands on the Sync tab; `"sync-setup"`
 * lands there AND opens the setup wizard (from first-run onboarding or the not-set-up
 * hero); `"ai"` lands on the AI page; `"audio"`, `"diagnostics"` and `"about"`
 * land on the Audio, Advanced and About pages; `"agent-activity"` lands on
 * Recent activity in the Agents page.
 */
export type SettingsRequest =
  | "ai"
  | "about"
  | "sync"
  | "sync-setup"
  | "audio"
  | "diagnostics"
  | "agent-activity"
  | null;

/// "auto" shows setup until it is finished, resuming where it was left. The
/// "open-at-" values open it for this launch at its first screen (About) or at
/// the first step with something off ("Finish setup", a stopped paste).
export type WelcomeVisibility = "auto" | "closed" | "open-at-start" | "open-at-blocked";

export interface OsPermissions {
  microphone: PermissionStatusDto;
  accessibility: PermissionStatusDto;
  automation: PermissionStatusDto;
}

export interface OnboardingState {
  completedFlows: Record<string, string>; // flowId → ISO timestamp
}

/**
 * Persisted sync slice (SYNC_SPEC §3, §5.1). Deliberately holds NO secrets: the
 * vault key and auth tokens live in the sealed session store / OS keychain (Rust
 * side), never here. Only the non-sensitive handles the UI needs to render
 * connection state are persisted — the server URL, whether sync is enabled, the
 * account email, and this device's public fingerprint. Everything else is fetched
 * live via `syncCommands.status()`.
 */
export interface SyncConfig {
  /** Relay base URL — empty until the user pastes a self-hosted relay (§15.G). */
  serverUrl: string;
  /** True once crr_migrate has run and the user opted into sync. */
  syncEnabled: boolean;
  /** Signed-in account email (non-secret), null when signed out. */
  email: string | null;
  /** This device's public fingerprint (base32 4×4), null before enrollment. */
  deviceFingerprint: string | null;
}

export interface Settings {
  captureSource: CaptureSourceDto;
  selectedMicDeviceId: string | null;
  selectedEngine: EngineKindDto;
  selectedParakeetVariant: ParakeetVariantDto;
  /// The recommended Parakeet variant whose download or load last failed,
  /// and the app version it failed on. While it matches, autoSetup stays on
  /// the installed variant without retrying (ADR 0008).
  coreMlSwitchFailure: { variant: ParakeetVariantDto; appVersion: string } | null;
  diarizationEnabled: boolean;
  /// `{ [sessionId]: { [speakerKey]: "Alice" } }`, keyed by `SpeakerKey`
  /// (`lib/speakers.ts`, e.g. `"mic:c0"`). Older builds keyed by the bare
  /// speaker id; `normalizeSpeakerNames` reads both. Labels resolve through
  /// `resolveSpeakerLabel`.
  speakerNames: Record<string, Record<string, string>>;
  /// Sessions whose offer to hide copied lines was dismissed on this device.
  dismissedCopiedLines: string[];
  language: string;
  mixConfig: MixConfigDto;
  bufferMaxSeconds: number;
  theme: ThemeMode;
  sidebarCollapsed: boolean;
  /** AI providers and the default model choices. */
  aiConfig: AIConfig;
  /**
   * Profile id → model reference, written by the v35 migration and removed
   * once the `chat_context_settings.model_ref` backfill has run. Keyless.
   */
  chatOverrideBackfill?: Record<string, ModelRef>;
  shortcutBindings: Record<string, string>;
  audioSaveLocation: string | null;
  audioExportFormat: "wav" | "mp3";
  mp3Bitrate: number;
  dictation: DictationSettings;
  /** Words dictation always writes one way. Device-local; never sent to an AI provider. */
  personalWords: PersonalWord[];
  /** Live insights — overlay-driven LLM extractions on a cadence trigger. */
  insights: InsightsSettings;
  /// Draw transcript and dictation text in the menu bar panel as neutral
  /// bars, for screen sharing. Persisted so it doesn't reset on restart.
  hideText: boolean;
  /// Whether the one-time "still running" notice has been shown on closing
  /// the main window with Rewind on.
  closeNoticeShown: boolean;
  /// Opt out of anonymous usage analytics. Default true (ON), matching the
  /// behavior before the toggle existed. Device-local by design: consent is
  /// per-machine and must never travel over sync (SYNC_SPEC §4.5).
  analyticsEnabled: boolean;
  /// Lower the system output volume during the recording phase of a
  /// dictation, so the user can hear themselves over earphone playback.
  /// Restored as soon as recording ends. Only ever lowers — never raises.
  /// macOS + Windows (no-op on other platforms).
  dictationDuckEnabled: boolean;
  /// Fraction by which to reduce the current system volume while ducking,
  /// in [0, 1]. The ducked level is `current * (1 - dictationDuckAmount)`.
  /// 0 = no reduction, 1 = mute. Default 0.8.
  dictationDuckAmount: number;
  onboarding: OnboardingState;
  /// The app has shown the macOS Screen Recording prompt before. macOS only
  /// reports granted or not, so this is what tells "denied" from "not asked".
  screenCapturePermissionRequested: boolean;
}

/// A switch to the recommended Parakeet model failed and the previous one
/// stays: the title and body of the toast and of the Settings notice.
export const COREML_SWITCH_FAILED =
  "Couldn't switch to the faster, battery-saving speech setup.";
export const SWITCH_FAILED_BODY = "Transcription still works.";

export type EnginePhase =
  | "idle"
  | "downloading"
  | "initializing"
  | "ready"
  | "error";

export type StatsPeriodKey = "thisWeek" | "fourWeeks";

export interface ListFilter {
  type: "all" | "pinned" | "folder" | "dictation" | "stats";
  folderId?: string;
  /** Dictation history from this day back, instead of from the newest. */
  day?: StatsDay;
  /** Where Back goes from dictation history. All Sessions when absent. */
  backTo?: ListFilter;
  /** What the Stats page shows, kept here so Back returns to it as it was. */
  period?: StatsPeriodKey;
  allRecordings?: boolean;
  /** Where the keyboard starts on the Stats page: at the usual share,
   *  at a day of its grid by date, or at a session by id. Cleared once it is there. */
  focus?: string;
}

interface AppState {
  // Engine setup
  enginePhase: EnginePhase;
  engineError: string | null;
  modelDownloadProgress: number | null;
  /// The Parakeet variant `initTranscriptionClient` is loading while
  /// `enginePhase` is `"initializing"`, and when that load started
  /// (`Date.now()`). A CoreML model's first load compiles it for the Neural
  /// Engine, which is slow once (ADR 0008).
  initializingParakeet: { variant: ParakeetVariantDto; startedAt: number } | null;

  // Capture (pushed from backend events)
  captureStatus: CaptureStatusDto | null;
  bufferInfo: BufferStatusDto | null;
  /// Read once at launch without prompting; null until then.
  screenCapturePermission: ScreenCapturePermission | null;
  /// Read without prompting by `refreshPermissions`; null until the first read.
  osPermissions: OsPermissions | null;
  /// A paste this launch found Accessibility or Automation off and copied
  /// instead. In memory only.
  pasteBlocked: boolean;
  /// Why the last Rewind start failed, shown where it was asked for; null
  /// once a start is attempted again.
  rewindError: string | null;

  // Navigation
  currentView: "note-list" | "note-detail" | "settings";
  selectedSessionId: string | null;
  listFilter: ListFilter;

  // Session list (from SQLite)
  sessions: DbSession[];

  // Folders
  folders: DbFolder[];
  folderTree: FolderTreeNode[];
  folderByIdMap: Map<string, DbFolder>;
  folderChildMap: Map<string, string[]>;
  sessionFolderMap: Record<string, string[]>;

  // Active recording session
  activeSessionId: string | null;
  // Dictation uses `startLiveTranscription` with its own synthetic session id
  // that is *not* inserted into the `sessions` table. The same live-segment
  // events fire through `onLiveSegment`, which would fail the segments FK.
  // Track the dictation id so `onLiveSegment` can skip DB persistence for it.
  dictationSessionId: string | null;
  /** The slot the live dictation runs, so Settings can refuse to delete it. */
  dictationSlotId: string | null;
  setLiveDictation: (live: { sessionId: string; slotId: string } | null) => void;
  activeSessionSegments: DbSegment[];
  activeSessionStartTime: number | null;
  /** Parts of the active session, hydrated on resume so the player and
   *  duration math have the prior parts in scope. Empty for fresh sessions. */
  activeSessionParts: DbAudioPart[];

  // Viewing a completed session
  viewSessionSegments: DbSegment[];
  viewSession: DbSession | null;
  /** Parts of the currently-viewed session. The AudioPlayer consumes this
   *  to play the full session timeline across parts. */
  viewSessionParts: DbAudioPart[];

  // Live transcription
  liveTranscriptionActive: boolean;
  livePhase: LiveTranscriptionPhase | null;
  backfillActive: boolean;
  /// Audio offset (seconds) where backfill ends and live audio begins, used to
  /// position the "Processing prior audio" indicator between old and new
  /// segments in the chat. Seeded from the requested backfill duration, then
  /// expanded as backfill chunks land so the boundary tracks effective
  /// (clamped) backfill rather than requested. Null when no backfill is
  /// active for this session.
  backfillBoundarySeconds: number | null;
  // True from when the user clicks Stop until the backend's Stopped/Error
  // event fires. Lets the UI show a pulsing "Finalizing…" state immediately
  // while the engine drains the current chunk + finalizes the WAV.
  sessionStopping: boolean;
  /**
   * True for the whole of `createAndStartSession`. The action's first act is a DB
   * write, and while the sync drain is working through a backlog that write can wait
   * out the entire write-lock retry budget (`db-backend.ts`) — long enough that a
   * button with no busy state looks broken and invites a second click that would race
   * a second session row. Every entry point (sidebar, global shortcut, tray) goes
   * through the same action, so this single flag both single-flights it and drives the
   * spinner. Always cleared in a `finally`.
   */
  creatingSession: boolean;

  // Note refresh (for cross-component refresh signaling)
  noteRefreshCounter: number;
  /**
   * Session id the last `incrementNoteRefresh` recorded. A LOCAL note write (AI
   * `save_to_notes`, the chat's save-to-notes, citation conversion) is announced
   * by bumping the counter for its session; the sync path never bumps it (D4).
   * NoteEditor's in-flight-save guard requires BOTH the counter to have moved AND
   * this id to match its own session, so a note write on a DIFFERENT session can
   * no longer make an unrelated editor drop its text.
   */
  noteRefreshSessionId: string | null;

  /**
   * Session-scoped local session-meta-write signal — the meta-level sibling of
   * `noteRefreshCounter`. A LOCAL rename (the AI `update_title` tool via
   * NoteDetailView.handleToolsExecuted, a dictation rename, etc.) bumps the
   * counter and records its session; the sync path NEVER bumps it (mirror D4).
   * SessionHeader's title save uses it to tell a same-machine rename from a
   * genuine peer edit: when the row moved under an open title edit AND this
   * signal shows a local write for that session, it yields instead of toasting
   * "another device" and LWW-clobbering the local rename.
   */
  sessionMetaRefreshCounter: number;
  sessionMetaRefreshSessionId: string | null;

  /**
   * Store-visible edit-in-progress signal (LIVE_SESSION_STATE.md D4 normative).
   * The segment editor is uncontrolled (contentEditable holds in-flight text in the
   * DOM), so the sync-applied live refresh must consult a store signal to avoid
   * clobbering an open edit. Currently set for the duration of an in-flight
   * `editSegmentText` save; the D4 refresh skips reloading the open session's
   * segments while it is non-null. Slice 4 / a follow-up can additionally set it on
   * `EditableSegment` focus/blur to cover the whole open-edit window.
   */
  editingSegmentId: string | null;
  setEditingSegmentId: (id: string | null) => void;

  /**
   * Store-visible note-edit-in-progress signal — the note-level sibling of
   * `editingSegmentId` (sync-UX A1b). `notes.content` is ONE last-writer-wins
   * cell, so a sync-down that replaced the editor's content mid-edit would
   * destroy unsaved keystrokes. NoteEditor opens the window on a keystroke and
   * closes it once the debounced save has flushed and typing has gone idle (or
   * immediately on blur / unmount). While it is set for the open session the
   * sync refresh does not touch that session's note content.
   */
  noteEditingSessionId: string | null;
  setNoteEditingSessionId: (id: string | null) => void;

  /**
   * Note content published by the sync refresh for the OPEN session (A1c).
   * NoteEditor applies it in place when its editing window is closed. This is
   * deliberately NOT `noteRefreshCounter`: D4 normative says sync must never
   * bump that counter (it re-runs the load effect for any mounted editor and
   * would discard an open edit). `seq` makes each publication distinguishable.
   */
  remoteNoteUpdate: { sessionId: string; content: string; seq: number } | null;

  /**
   * A refresh that a guard skipped, waiting to be drained (B5). Without this,
   * a sync batch that lands while an edit window is open is simply dropped and
   * the surface stays stale until the NEXT remote write happens to arrive.
   */
  pendingViewRefresh: boolean;

  /**
   * Monotonic count of committed sync-applied coarse refreshes. Surfaces that
   * own their own DB reads (chat messages) subscribe to this instead of
   * re-listening to the Tauri event, so they refresh on exactly the batches the
   * store already committed.
   */
  syncAppliedSeq: number;

  // Audio playback
  playbackTime: number;
  isPlaying: boolean;

  // Tags
  tags: DbTag[];
  sessionTagMap: Record<string, string[]>;

  // Dictation history (runtime, loaded from SQLite)
  dictationHistory: DbDictationHistory[];

  // Live insights (runtime, not persisted — cleared on session end and on
  // active-insight change). See lib/insights.ts and the Insight engine hook.
  liveInsightResult: LiveInsightResult | null;
  liveInsightStatus: LiveInsightStatus;
  liveInsightError: string | null;
  setLiveInsightResult: (result: LiveInsightResult | null) => void;
  setLiveInsightStatus: (status: LiveInsightStatus) => void;
  setLiveInsightError: (error: string | null) => void;
  /** The Current Insight: the slot whose output is rendering in the overlay
   *  right now. Distinct from `settings.insights.defaultInsightId` — the
   *  Default is persisted and drives session-start; Current is ephemeral
   *  and mutated only by the live surfaces (header picks, "Off for this
   *  recording"). Initialized from the Default at session start; cleared on
   *  session end. Setting to `null` mid-session hides insights for that
   *  session only — Default is untouched. */
  currentInsightId: string | null;
  setCurrentInsightId: (id: string | null) => void;
  /** Whether live insights hang from the ambient surface or sit in a card
   *  the user tore off. Runtime only; a relaunch docks them again. */
  insightPlacement: InsightPlacement;
  setInsightPlacement: (placement: InsightPlacement) => void;

  // Update availability (runtime, not persisted)
  updateAvailable: { version: string; body: string | undefined } | null;
  updateDismissedVersion: string | null;
  /** The available update has finished downloading in the background. */
  updateReady: boolean;
  /** The user chose to update once the current recording has saved.
   *  In memory only: the next launch's check finds the update again. */
  updateAfterRecording: boolean;

  // Settings (persisted)
  settings: Settings;

  // Sync (config persisted; live status + connection health runtime-only).
  // See lib/sync.ts.
  syncConfig: SyncConfig;
  syncStatus: SyncStatus | null;
  /** Probe-derived relay connection health — a SEPARATE axis from sync phase
   *  (§1b). Runtime-only and never latched/persisted: recomputed from live
   *  probes so a stale "unreachable" can't linger (plan §3). */
  relayConn: RelayConnState;
  setSyncConfig: (partial: Partial<SyncConfig>) => void;
  setSyncStatus: (status: SyncStatus | null) => void;
  /** Fetch live sync/auth status from the Rust runtime. Surfaces connection
   *  errors verbatim into `syncStatus.lastError` — never auto-routes or falls
   *  back (repo posture: the user fixes a broken connection). */
  refreshSyncStatus: () => Promise<void>;
  /** Probe `url` (the wizard's server step calls this on blur/paste/Enter).
   *  Single-flight via a monotonic token: a stale
   *  response from a superseded probe is discarded. On success auto-persists
   *  `syncConfig.serverUrl = normalizedUrl` — but ONLY when signed out (a
   *  signed-in URL is locked; changing it is an explicit sign-out flow). */
  probeRelay: (url: string) => Promise<void>;
  /** Return connection health to `idle` and bump the probe token so any
   *  in-flight probe's response is discarded (cancel-on-edit). Called when the
   *  user edits the URL field. Re-probing the same URL twice is cheap + safe. */
  resetProbe: () => void;

  // Devices (loaded once)
  devices: AudioDeviceInfoDto[];
  // Engine catalogue + Parakeet/Sortformer model state (loaded on autoSetup).
  // engineCatalogue is the static capability descriptor from the Rust side.
  // parakeetModels/sortformerStatus are the per-variant download status.
  engineCatalogue: EngineDescriptorDto[];
  parakeetModels: ParakeetModelInfoDto[];
  /// The variant autoSetup set up: the backend's recommendation for this
  /// host, or the selected variant when that lookup failed.
  recommendedParakeetVariant: ParakeetVariantDto | null;
  sortformerStatus: SortformerModelInfoDto | null;
  /// What the sidecar reported about the live model right after the
  /// transcription client initialized — resolved acceleration provider
  /// and the variant directory it loaded from. Populated by the
  /// `transcription-engine-loaded` event listener; cleared when the
  /// engine is shut down. Lets Diagnostics show "Parakeet · WebGPU"
  /// (or "· CPU" after fallback) keyed to ground truth.
  loadedEngineInfo: {
    engine: EngineKindDto;
    accel: string | null;
    modelDir: string | null;
    /// Reason the attempted accelerator failed, when `accel` is a CPU
    /// fallback; null otherwise.
    accelFallback: string | null;
    /// The GPU EP leaves part of the model's heavy ops on the CPU.
    accelPartial: boolean;
  } | null;

  // Setters (called by event listeners)
  setCaptureStatus: (status: CaptureStatusDto) => void;
  /// Shows the macOS Screen Recording prompt when `source` needs system audio
  /// and the app has never asked. Call only from an explicit user action.
  requestScreenCaptureIfUndetermined: (source: CaptureSourceDto) => void;
  /// Re-reads the mic, Accessibility, Automation and Screen Recording
  /// permissions without prompting.
  refreshPermissions: () => Promise<void>;
  /// Reopens capture with the current settings, then re-reads permissions.
  /// Opening the mic is what asks macOS for it, and what clears a Windows
  /// privacy block once the switch is back on. Skipped during a recording.
  restartCapture: () => Promise<void>;
  setPasteBlocked: (blocked: boolean) => void;
  setBufferInfo: (info: BufferStatusDto) => void;
  setModelDownloadProgress: (p: number | null) => void;

  // Live transcription setters
  setLivePhase: (phase: LiveTranscriptionPhase) => void;
  onLiveSegment: (event: LiveSegmentEvent) => void;
  onBackfillComplete: () => void;
  onSessionPartReady: (event: SessionPartReadyEvent) => void;
  recoverActiveSession: (sessionId: string, effectiveStartEpochMs?: number) => Promise<void>;

  // Actions
  /// `retry`: an explicit user Retry, which ignores `coreMlSwitchFailure`.
  autoSetup: (opts?: { retry?: boolean }) => Promise<void>;
  /// Starts Rewind capture with the saved mic, source and length. A failure
  /// lands in `rewindError`.
  startRewind: () => Promise<void>;
  /// Stops Rewind capture. Toasts a failure; resolves whether it stopped.
  pauseRewind: () => Promise<boolean>;
  loadSessions: () => Promise<void>;
  loadFolders: () => Promise<void>;
  /**
   * Subscribe to the backend `sync://applied` event (R6 item 2): the sync drain merged
   * peer changes into the DB but nothing told the UI, so pulled sessions/notes/folders
   * only appeared after an app restart. On each event we debounce, then refresh the coarse
   * views (sessions / folders / tags and their maps). Returns an unlisten function.
   */
  startSyncAppliedRefresh: () => Promise<() => void>;
  createAndStartSession: (backfillSeconds?: number, trigger?: string) => Promise<void>;
  resumeSession: (sessionId: string) => Promise<void>;
  stopActiveSession: () => Promise<void>;
  openSession: (id: string) => Promise<void>;
  deleteSession: (id: string) => Promise<void>;
  markSessionCompleted: (id: string) => Promise<void>;
  navigateTo: (
    view: "note-list" | "note-detail" | "settings",
    sessionId?: string,
  ) => void;
  /**
   * One-shot signal from anywhere in the app to land the user on a specific
   * Settings location. Consumed by SettingsPanel and SyncTab
   * on mount, then cleared. `"sync"` (from the ambient sidebar glyph) opens the
   * Sync tab and is cleared by SettingsPanel itself. Single-value rather than a
   * queue — only the most recent intent matters. Cleared after consumption.
   */
  settingsRequest: SettingsRequest;
  setSettingsRequest: (request: SettingsRequest) => void;
  /** This launch's override of setup: `"auto"` shows it until
   *  `completedFlows.initial` is set; the others come from About, "Finish
   *  setup", a stopped paste and "Not now". Never persisted. */
  welcomeVisibility: WelcomeVisibility;
  setWelcomeVisibility: (visibility: WelcomeVisibility) => void;

  /// The recording the last run left unfinished, until the person opens or
  /// dismisses its notice. Memory only: the backend hands it over once per launch.
  interruptedRecording: InterruptedRecording | null;
  takeInterruptedRecording: () => Promise<void>;
  dismissInterruptedRecording: () => void;
  setListFilter: (filter: ListFilter) => void;
  refreshDevices: () => Promise<void>;
  /**
   * Apply a freshly enumerated device list to the store. Reconciles
   * `settings.selectedMicDeviceId`: if the persisted device is no longer
   * present, resets to `null` (= follow default) and toasts the user
   * with the new effective default name. Called by the device broker's
   * `devices-changed` subscription and by `refreshDevices` after a
   * direct IPC fetch.
   */
  applyDeviceList: (devices: AudioDeviceInfoDto[]) => void;
  updateSettings: (partial: Partial<Settings>) => void;
  clearAllSessions: () => Promise<void>;

  // Engine + Parakeet/Sortformer actions
  loadEngineCatalogue: () => Promise<void>;
  refreshParakeetModels: () => Promise<void>;
  refreshSortformerStatus: () => Promise<void>;
  downloadParakeetModel: (variant: ParakeetVariantDto) => Promise<void>;
  deleteParakeetModel: (variant: ParakeetVariantDto) => Promise<void>;
  /// Clear `coreMlSwitchFailure` and set the engine up again with
  /// `autoSetup({ retry: true })`, which tries the switch once more. Throws,
  /// keeping the record, when the running engine can't be shut down (live
  /// transcription is running).
  retryCoreMlSwitch: () => Promise<void>;
  /// Rename a speaker for a single session. Pass an empty/whitespace `name`
  /// to clear the override and fall back to the default `Speaker N` label.
  setSpeakerName: (sessionId: string, speakerKey: SpeakerKey, name: string) => void;

  // Folder actions
  createFolder: (name: string, parentId?: string | null, icon?: string | null, color?: string | null, description?: string | null) => Promise<void>;
  updateFolder: (id: string, updates: { name?: string; icon?: string | null; color?: string | null; description?: string | null }) => Promise<void>;
  deleteFolder: (id: string) => Promise<void>;
  moveFolder: (folderId: string, newParentId: string | null) => Promise<void>;
  reorderFolders: (folderId: string, overFolderId: string) => Promise<void>;
  loadSessionFolders: () => Promise<void>;

  // Pin/folder session actions
  togglePin: (sessionId: string) => Promise<void>;
  toggleSessionFolder: (sessionId: string, folderId: string) => Promise<void>;
  addSessionToFolder: (sessionId: string, folderId: string) => Promise<void>;
  removeSessionFromAllFolders: (sessionId: string) => Promise<void>;

  // Tag actions
  loadTags: () => Promise<void>;
  loadSessionTags: () => Promise<void>;
  createTag: (name: string, color?: string | null) => Promise<DbTag>;
  deleteTagAction: (id: string) => Promise<void>;
  addTagToSession: (sessionId: string, tagName: string, source?: "manual" | "auto" | "ai") => Promise<void>;
  removeTagFromSession: (sessionId: string, tagId: string) => Promise<void>;

  // Segment editing actions
  editSegmentText: (segmentId: string, newText: string) => Promise<void>;
  deleteSegment: (segmentId: string) => Promise<void>;
  toggleSegmentHidden: (segmentId: string) => Promise<void>;
  showHiddenSegments: boolean;
  setShowHiddenSegments: (show: boolean) => void;
  refreshViewSessionSegments: () => Promise<void>;
  /** D4 live refresh: reload the open non-active session's row + segments + parts
   *  on a sync-applied batch, skipping while an edit is in progress and never
   *  bumping noteRefreshCounter (LIVE_SESSION_STATE.md Gap 2). */
  refreshOpenViewSession: () => Promise<void>;
  /** One batched commit of every coarse list read plus the open-view refresh —
   *  the body of the debounced `sync://applied` handler (C2). */
  syncAppliedCoarseRefresh: () => Promise<void>;
  /** Run a refresh that an edit guard previously skipped (B5). No-op when no
   *  refresh is pending or a guard is still open. */
  drainPendingViewRefresh: () => void;

  // Segment multi-selection (ephemeral; not persisted). Reset on session change.
  selectedSegmentIds: Set<string>;
  lastSelectedSegmentId: string | null;
  toggleSegmentSelected: (
    segmentId: string,
    mode: "toggle" | "range" | "replace",
    orderedIds: string[],
  ) => void;
  setSegmentSelection: (ids: Set<string>) => void;
  clearSegmentSelection: () => void;
  setSegmentAnchor: (id: string | null) => void;
  deleteSegments: (ids: string[]) => Promise<void>;
  setSegmentsHidden: (ids: string[], hidden: boolean) => Promise<void>;
  /** Hide the user's copies of lines the speakers played, and leave `keep` for good.
   *  Rejects on failure: the review shows the error and stays open. */
  hideDuplicateLines: (sessionId: string, ids: string[], keep: string[]) => Promise<void>;
  /** Don't bring up this session's copied lines again. */
  dismissCopiedLines: (sessionId: string) => void;
  /** Undo those runs, leaving the user's own hides alone. */
  showDuplicateLines: (sessionId: string, runs: string[]) => Promise<void>;

  // Sidebar
  toggleSidebar: () => void;

  // Manual notes
  createManualNote: (title?: string) => Promise<void>;

  // Note refresh
  incrementNoteRefresh: (sessionId: string) => void;
  // Local session-meta write (rename etc.) signal; sync must never call this.
  incrementSessionMetaRefresh: (sessionId: string) => void;

  // Audio playback
  setPlaybackTime: (time: number) => void;
  setIsPlaying: (playing: boolean) => void;

  // Dictation history
  loadDictationHistory: () => Promise<void>;
  /** The person's own stats (not the anonymous product analytics). Null until
   *  the first load. */
  personalStats: PersonalStats | null;
  /** Why the last load failed; null once one works. */
  personalStatsError: string | null;
  loadPersonalStats: () => Promise<void>;
  callStats: CallStats | null;
  callStatsError: string | null;
  loadCallStats: () => Promise<void>;
  /** The session whose stats panel is open. */
  sessionStatsFor: string | null;
  setSessionStatsFor: (sessionId: string | null) => void;
  deleteDictationHistoryEntry: (id: string) => Promise<void>;
  clearDictationHistory: () => Promise<void>;

  // Onboarding
  completeFlow: (flowId: string) => void;

  // Update
  setUpdateAvailable: (update: { version: string; body: string | undefined } | null) => void;
  dismissUpdate: () => void;
}

/**
 * Serialization queue for onLiveSegment.
 * Concurrent backfill + live events can interleave async reads/writes to
 * activeSessionSegments. This queue ensures only one handler runs at a time.
 */
let segmentQueueTail: Promise<void> = Promise.resolve();
let lastSessionsRefreshTime = 0;

/**
 * Monotonic single-flight token for relay probes. Each `probeRelay` bumps it;
 * a resolving/rejecting probe whose token no longer matches the latest is stale
 * (the user re-fired or edited the field) and its result is discarded.
 * `resetProbe` bumps it too, cancelling any in-flight probe.
 */
let relayProbeToken = 0;
function enqueueSegmentWork(fn: () => Promise<void>): void {
  segmentQueueTail = segmentQueueTail.then(fn, fn);
}

/**
 * How much of the underlying error we put in a toast. Long enough for a real
 * SQLite message ("UNIQUE constraint failed: segments.id", "database is
 * locked", "no such column: hidden") without turning the toast into a wall.
 */
const DB_ERROR_TOAST_DETAIL_MAX = 120;

/**
 * Record a failed DB operation and hand back its message.
 *
 * Every store action that touches the DB used to end in
 * `console.error(...) + toast.error("Failed to …")`, which threw away the one
 * thing a support session needs: WHY. Two seams, deliberately both:
 *   - `console.error` keeps the raw value (stack, cause) in devtools;
 *   - `log.error(..., "db")` forwards a scoped line to the Rust `tracing`
 *     subscriber, so it lands in the rolling daily log file and the LogsPanel
 *     even when devtools was never opened — which is the case on a user's
 *     machine. Same seam `db.ts`'s runtime-schema patcher already uses.
 *
 * PII contract: log the operation name and the error only. Never the row
 * content being written (transcript text, note titles).
 */
function logDbFailure(op: string, error: unknown): string {
  const detail = commandErrorMessage(error);
  console.error(`${op} failed:`, error);
  log.error(`${op} failed: ${detail}`, "db");
  return detail;
}

/**
 * [`logDbFailure`] plus an honest toast: the user-facing sentence with the
 * underlying error appended, so a screenshot alone is diagnosable.
 * `options` passes through to sonner (e.g. a dedupe `id` on hot paths).
 */
function reportDbFailure(
  op: string,
  userMessage: string,
  error: unknown,
  options?: { id: string },
): void {
  const detail = logDbFailure(op, error);
  const shown =
    detail.length > DB_ERROR_TOAST_DETAIL_MAX
      ? `${detail.slice(0, DB_ERROR_TOAST_DETAIL_MAX - 1)}…`
      : detail;
  toast.error(shown ? `${userMessage}: ${shown}` : userMessage, options);
}

/**
 * Transient SQLite write-lock contention — the same two verbatim strings
 * `db-backend.ts` retries ("database is locked" / "database table is locked")
 * before it finally gives up and rejects. Matched on the message because Tauri
 * rejects a Rust `Err(String)` with the bare string, not a typed error.
 */
function isDatabaseBusyError(error: unknown): boolean {
  const msg = commandErrorMessage(error).toLowerCase();
  return msg.includes("database is locked") || msg.includes("database table is locked");
}

/**
 * The one failure seam for starting a session, shared by all three entry points
 * (sidebar button, global shortcut, tray) because they all go through
 * `createAndStartSession`.
 *
 * Lock contention gets a plain-language sentence instead of the raw SQLite one:
 * "database is locked" is true but useless to the user, and the honest advice is
 * simply to wait for the sync drain to catch up. Anything else keeps the honest
 * detail (`reportDbFailure`) — a schema or engine error is not something waiting
 * fixes. Both seams still log the raw error to devtools + the rolling log file.
 * The shared toast `id` dedupes a burst of retries into one line.
 */
function reportSessionStartFailure(error: unknown): void {
  if (isDatabaseBusyError(error)) {
    logDbFailure("createAndStartSession", error);
    toast.error(
      "Couldn't start a session — the database is busy syncing. Try again in a moment.",
      { id: "create-session-failed" },
    );
    return;
  }
  reportDbFailure("createAndStartSession", "Couldn't start a session", error, {
    id: "create-session-failed",
  });
}

/** Throws if a recording is left behind, so each caller can say so. */
async function deleteRecordings(files: RecordingFile[]): Promise<void> {
  const result = await commands.deleteAudioFiles(files);
  if (result.status === "error") throw result.error;
}

/**
 * Cleans up audio files given a pre-fetched list of part paths. Caller
 * must read the paths *before* dropping the session row, since the
 * cascade on `sessions` delete also nukes `session_audio_parts`. Falls
 * back to the legacy session-glob deletion for sessions with no parts
 * rows (older imports, manual notes). Awaited so a failure (player still
 * has the file open, permissions issue, app exit) is logged, surfaced as
 * a toast, and not silently dropped — the part paths are gone from the
 * DB by this point and only the closure variable still holds them.
 */
async function deleteSessionAudio(
  sessionId: string,
  paths: string[],
  audioSaveLocation: string | null,
): Promise<void> {
  try {
    if (paths.length > 0) {
      await deleteRecordings(paths.map((path) => ({ owner_id: sessionId, path })));
    } else {
      await commands.deleteSessionWav(sessionId, audioSaveLocation);
    }
  } catch (e) {
    console.error(`Failed to delete audio for session ${sessionId}:`, e, paths);
    toast.error("Some audio files were not deleted", {
      id: `audio-cleanup-${sessionId}`,
    });
  }
}

const defaultSettings: Settings = {
  captureSource: "Mixed",
  selectedMicDeviceId: null,
  // Parakeet is the only engine (ADR 0005).
  selectedEngine: "Parakeet",
  selectedParakeetVariant: "TdtV3Int8",
  coreMlSwitchFailure: null,
  diarizationEnabled: false,
  speakerNames: {},
  dismissedCopiedLines: [],
  language: "en",
  mixConfig: { mic_gain: 1.0, system_gain: 1.0, normalize: false },
  bufferMaxSeconds: 300,
  theme: "system",
  sidebarCollapsed: false,
  aiConfig: DEFAULT_AI_CONFIG,
  shortcutBindings: {},
  audioSaveLocation: null,
  audioExportFormat: "mp3",
  mp3Bitrate: 64,
  dictation: DEFAULT_DICTATION_SETTINGS,
  personalWords: [],
  insights: DEFAULT_INSIGHTS_SETTINGS,
  hideText: false,
  closeNoticeShown: false,
  analyticsEnabled: true,
  dictationDuckEnabled: false,
  dictationDuckAmount: 0.8,
  onboarding: { completedFlows: {} },
  screenCapturePermissionRequested: false,
};

const defaultSyncConfig: SyncConfig = {
  serverUrl: DEFAULT_SYNC_SERVER_URL,
  syncEnabled: false,
  email: null,
  deviceFingerprint: null,
};

/** Zero-value snapshot the status-fetch error path spreads over when there is no
 *  previous status to carry forward. Must stay EXHAUSTIVE over `SyncStatus`: every
 *  field added here is one the error snapshot can no longer silently drop. */
const EMPTY_SYNC_STATUS: SyncStatus = {
  phase: "disconnected",
  serverUrl: "",
  email: null,
  deviceFingerprint: null,
  roster: [],
  vaultKeyEpoch: null,
  rosterFingerprint: null,
  syncEnabled: false,
  lastError: null,
  pendingEntries: 0,
  pendingBytes: 0,
  ackedThisSession: 0,
  lastSuccess: null,
  pullBehind: 0,
  cryptoQuarantined: 0,
  tooBigToSync: [],
  audioUploadOutstanding: 0,
  audioBackfillOutstanding: 0,
  audioUploadFailed: 0,
  audioUploadedTotal: 0,
  audioBackfillComplete: false,
};

function updateSessionFolderMap(
  current: Record<string, string[]>,
  sessionId: string,
  add: string[],
  remove: string[],
): Record<string, string[]> {
  const ids = (current[sessionId] ?? []).filter((id) => !remove.includes(id));
  for (const id of add) {
    if (!ids.includes(id)) ids.push(id);
  }
  if (ids.length === 0) {
    const { [sessionId]: _, ...rest } = current;
    return rest;
  }
  return { ...current, [sessionId]: ids };
}

async function addSessionToFolderWithConflicts(
  sessionId: string,
  folderId: string,
  currentFolderIds: string[],
  folders: DbFolder[],
): Promise<string[]> {
  const conflicts = findBranchConflicts(folders, currentFolderIds, folderId);
  for (const cId of conflicts) {
    await dbRemoveSessionFromFolder(sessionId, cId);
  }
  await dbAddSessionToFolder(sessionId, folderId);
  return conflicts;
}

function deriveFolderState(folders: DbFolder[]) {
  return {
    folderTree: buildFolderTree(folders),
    folderByIdMap: new Map(folders.map((f) => [f.id, f])),
    folderChildMap: buildChildMap(folders),
  };
}

function shallowEqualRow<T extends object>(a: T, b: T): boolean {
  if (a === b) return true;
  const aKeys = Object.keys(a);
  if (aKeys.length !== Object.keys(b).length) return false;
  for (const k of aKeys) {
    if (
      (a as Record<string, unknown>)[k] !== (b as Record<string, unknown>)[k]
    ) {
      return false;
    }
  }
  return true;
}

/**
 * Diff-merge a freshly-read row list into the one already in the store (C3).
 *
 * A sync-applied reload re-reads whole tables, so a wholesale array replacement
 * hands React a brand-new object for EVERY row — every card in the list is a new
 * prop identity, memoization is defeated and the whole list visibly jolts even
 * when a single remote row changed. Keeping the previous object for rows whose
 * columns are byte-identical means only the rows that actually changed re-render,
 * and an entirely unchanged read returns the PREVIOUS array (reference-equal), so
 * zustand subscribers don't even see a state change.
 */
function mergeRowsById<T extends { id: string }>(prev: T[], next: T[]): T[] {
  if (prev.length === 0) return next;
  const prevById = new Map(prev.map((r) => [r.id, r]));
  let identical = prev.length === next.length;
  const merged = next.map((row, i) => {
    const old = prevById.get(row.id);
    const kept = old !== undefined && shallowEqualRow(old, row) ? old : row;
    if (identical && prev[i] !== kept) identical = false;
    return kept;
  });
  return identical ? prev : merged;
}

/**
 * Reset a folder filter that points at a folder which no longer exists (B4).
 * A remote delete of the folder the user is currently browsing otherwise leaves
 * the list stranded on a dead id: no breadcrumb, no sessions, no way back except
 * clicking another filter.
 */
function reconcileListFilter(
  filter: ListFilter,
  folders: DbFolder[],
): ListFilter {
  if (filter.type !== "folder" || !filter.folderId) return filter;
  return folders.some((f) => f.id === filter.folderId)
    ? filter
    : { type: "all" };
}

/** Folder-list patch shared by `loadFolders` and the batched sync refresh. */
function folderPatch(
  state: { folders: DbFolder[]; listFilter: ListFilter },
  next: DbFolder[],
) {
  const folders = mergeRowsById(state.folders, next);
  const listFilter = reconcileListFilter(state.listFilter, folders);
  // Identity-stable read: the derived tree/maps still describe `folders`, so
  // rebuilding them would remount the sidebar for nothing.
  if (folders === state.folders) return { listFilter };
  return { folders, listFilter, ...deriveFolderState(folders) };
}

function groupBySession<T extends { session_id: string }>(
  rows: T[],
  pick: (row: T) => string,
): Record<string, string[]> {
  const map: Record<string, string[]> = {};
  for (const row of rows) {
    if (!map[row.session_id]) map[row.session_id] = [];
    map[row.session_id].push(pick(row));
  }
  return map;
}

/**
 * Monotonic "latest open request" token. openSession fans out through several
 * awaited reads before it commits the note-detail view; two overlapping opens
 * (a fast double-click across rows, or a slow first read resolving after a
 * later one) would otherwise let whichever read finishes LAST win — showing the
 * wrong session. Each call captures the token it stamped at entry and bails
 * after its awaits if a newer open has since superseded it.
 */
// Monotonic navigation sequence: bumped by EVERY view-navigation commit
// (openSession, navigateTo, deleteSession). An async openSession stamps it at
// entry and drops its now-stale reads if any navigation superseded it during the
// await — so a slow open can't clobber a later open, a navigateTo, or a delete.
let navRequestSeq = 0;

/** Runs `load` one at a time, and once more for calls made during a run. */
function oneAtATime(load: () => Promise<void>): () => Promise<void> {
  let loading = false;
  let stale = false;
  return async () => {
    stale = true;
    if (loading) return;
    loading = true;
    while (stale) {
      stale = false;
      await load();
    }
    loading = false;
  };
}

function createAppStore() {
  let autoSetupInFlight: Promise<void> | null = null;
  return create<AppState>()(
    persist(
      (set, get) => ({
      // Initial state
      enginePhase: "idle",
      engineError: null,
      modelDownloadProgress: null,
      initializingParakeet: null,
      captureStatus: null,
      bufferInfo: null,
      screenCapturePermission: null,
      osPermissions: null,
      pasteBlocked: false,
      rewindError: null,
      currentView: "note-list",
      selectedSessionId: null,
      listFilter: { type: "all" },
      sessions: [],
      folders: [],
      folderTree: [],
      folderByIdMap: new Map(),
      folderChildMap: new Map(),
      sessionFolderMap: {},
      activeSessionId: null,
      dictationSessionId: null,
      dictationSlotId: null,
      activeSessionSegments: [],
      activeSessionStartTime: null,
      activeSessionParts: [],
      viewSessionSegments: [],
      viewSession: null,
      viewSessionParts: [],
      liveTranscriptionActive: false,
      livePhase: null,
      backfillActive: false,
      backfillBoundarySeconds: null,
      sessionStopping: false,
      creatingSession: false,
      noteRefreshCounter: 0,
      noteRefreshSessionId: null,
      sessionMetaRefreshCounter: 0,
      sessionMetaRefreshSessionId: null,
      editingSegmentId: null,
      setEditingSegmentId: (id: string | null) => {
        set({ editingSegmentId: id });
        // Closing an edit window is the catch-up point for any refresh the
        // guard skipped (B5).
        if (id === null) get().drainPendingViewRefresh();
      },
      noteEditingSessionId: null,
      setNoteEditingSessionId: (id: string | null) => {
        set({ noteEditingSessionId: id });
        if (id === null) get().drainPendingViewRefresh();
      },
      remoteNoteUpdate: null,
      pendingViewRefresh: false,
      syncAppliedSeq: 0,
      playbackTime: 0,
      isPlaying: false,
      tags: [],
      sessionTagMap: {},
      dictationHistory: [],
      personalStats: null,
      personalStatsError: null,
      callStats: null,
      callStatsError: null,
      sessionStatsFor: null,
      setSessionStatsFor: (sessionStatsFor) => set({ sessionStatsFor }),
      liveInsightResult: null,
      liveInsightStatus: "idle",
      liveInsightError: null,
      currentInsightId: null,
      insightPlacement: "docked",
      setInsightPlacement: (placement) => set({ insightPlacement: placement }),
      setLiveInsightResult: (result) => set({ liveInsightResult: result }),
      setLiveInsightStatus: (status) => set({ liveInsightStatus: status }),
      setLiveInsightError: (error) => set({ liveInsightError: error }),
      setCurrentInsightId: (id) => set({ currentInsightId: id }),
      updateAvailable: null,
      updateDismissedVersion: null,
      updateReady: false,
      updateAfterRecording: false,
      settings: defaultSettings,
      syncConfig: defaultSyncConfig,
      syncStatus: null,
      relayConn: { kind: "idle" },
      devices: [],
      engineCatalogue: [],
      parakeetModels: [],
      recommendedParakeetVariant: null,
      sortformerStatus: null,
      loadedEngineInfo: null,
      showHiddenSegments: false,
      selectedSegmentIds: new Set<string>(),
      lastSelectedSegmentId: null,

      // Setters
      setCaptureStatus: (status) => set({ captureStatus: status }),

      requestScreenCaptureIfUndetermined: (source) => {
        if (
          !includesSystemAudio(source) ||
          get().screenCapturePermission !== "NotDetermined"
        ) {
          return;
        }
        commands.requestScreenCapturePermission().catch(() => {});
        set((state) => ({
          screenCapturePermission: "Requested",
          settings: { ...state.settings, screenCapturePermissionRequested: true },
        }));
      },

      refreshPermissions: async () => {
        const read = async (
          check: () => Promise<Result<PermissionStatusDto, CommandError>>,
        ): Promise<PermissionStatusDto> => {
          const r = await check();
          return r.status === "ok" ? r.data : "Unavailable";
        };
        const [microphone, accessibility, automation, screen] = await Promise.all([
          read(commands.checkMicrophonePermission),
          read(commands.checkAccessibilityPermission),
          read(commands.checkAutomationPermission),
          commands.checkScreenCapturePermission(),
        ]);
        set((state) => ({
          osPermissions: { microphone, accessibility, automation },
          pasteBlocked: state.pasteBlocked && pasteBlockedBy(accessibility, automation),
          // Only a grant is news: "not granted" after asking stays Denied
          // (UX8a), and the launch-time read already set the rest.
          ...(screen.status === "ok" && screen.data === "Granted"
            ? { screenCapturePermission: "Granted" as const }
            : {}),
        }));
      },
      setPasteBlocked: (pasteBlocked) => set({ pasteBlocked }),
      setBufferInfo: (info) => set({ bufferInfo: info }),
      setModelDownloadProgress: (p) => set({ modelDownloadProgress: p }),
      setLiveDictation: (live) =>
        set({ dictationSessionId: live?.sessionId ?? null, dictationSlotId: live?.slotId ?? null }),
      setLivePhase: (phase) => {
        const active = phase === "Running";
        set({ livePhase: phase, liveTranscriptionActive: active });

        // When backend reports Stopped or Error, finalize the session.
        // Enqueue finalization on segmentQueueTail so pending segment writes
        // complete before activeSessionId is cleared (prevents race condition).
        if (phase === "Stopped" || phase === "Error") {
          const { activeSessionId, activeSessionStartTime, activeSessionSegments } = get();
          if (activeSessionId) {
            const capturedSessionId = activeSessionId;
            const durationSeconds = activeSessionStartTime
              ? (Date.now() - activeSessionStartTime) / 1000
              : 0;

            enqueueSegmentWork(async () => {
              trackSessionStopped({
                duration_seconds: Math.round(durationSeconds),
                segment_count: activeSessionSegments.length,
              });
              // `completeSession` derives `duration_seconds` from
              // `session_audio_parts` (SUM). Both the part insert (queued by
              // `onSessionPartReady`) and this completion run on
              // `segmentQueueTail`, so the part row is in the DB before we
              // SUM. The wall-clock value is a fallback for the rare case
              // where WAV finalize failed and no part landed.
              await completeSession(capturedSessionId, durationSeconds).catch((e) => {
                console.error("Failed to complete session:", e);
              });

              // S2 audio round-trip: enqueue this session's finalized part(s) for
              // background upload to the relay (server-completeness invariant). The
              // part rows landed above (insert_audio_part_row / onSessionPartReady, same
              // queue), so they are visible now. Fire-and-forget — recording is never
              // blocked, the durable queue survives restart, and on a no-sync build the
              // command is simply absent and the call is swallowed.
              enqueueAudioForSession(capturedSessionId);

              set({
                activeSessionId: null,
                activeSessionStartTime: null,
                liveTranscriptionActive: false,
                livePhase: null,
                // Live-insights runtime is session-scoped; clear when the
                // session ends so a future session doesn't render stale
                // output. `currentInsightId` is re-initialized from
                // `settings.insights.defaultInsightId` at next session start.
                liveInsightResult: null,
                liveInsightStatus: "idle",
                liveInsightError: null,
                currentInsightId: null,
                backfillActive: false,
                backfillBoundarySeconds: null,
                sessionStopping: false,
              });

              // Reload session data — re-read selectedSessionId inside .then()
              // to guard against the user navigating away before resolution.
              try {
                const sessions = await listSessions();
                const { selectedSessionId } = get();
                if (selectedSessionId === capturedSessionId) {
                  const [session, segments] = await Promise.all([
                    getSession(capturedSessionId),
                    getSessionSegments(capturedSessionId),
                  ]);
                  // Re-check: user may have navigated during the inner await
                  if (get().selectedSessionId === capturedSessionId) {
                    set({
                      sessions,
                      viewSession: session,
                      viewSessionSegments: segments,
                    });
                  } else {
                    set({ sessions });
                  }
                } else {
                  set({ sessions });
                }
              } catch (e) {
                console.error("Failed to reload sessions:", e);
              }
            });
          }
        }
      },

      onLiveSegment: (event: LiveSegmentEvent) => {
        enqueueSegmentWork(async () => {
          console.debug(
            `[segment] source=${event.source} chunk=${event.chunk_index} ` +
              `offset=${event.audio_offset_seconds.toFixed(2)}s ` +
              `duration=${event.chunk_duration_seconds.toFixed(2)}s ` +
              `segments=${event.segments.length} ` +
              `origin=${event.origin}`,
          );

          // Primary route: source_kind. Dictation segments are owned by
          // useDictation.ts; they must never reach the session segments
          // table. Belt-and-suspenders: the legacy synthetic-id match below
          // catches any stale event lacking source_kind during a transitional
          // build (default = "session" on the Rust side, but a failed
          // binding regen would surface it here as undefined).
          if (event.source_kind === "dictation") return;
          // Prefer the session_id carried on the event so late-arriving
          // segments (after `setLivePhase("Stopped")` has cleared
          // activeSessionId) still persist to the right session in the DB.
          // Fall back to ambient activeSessionId for backward compat with any
          // older event payload that didn't carry session_id.
          const { activeSessionId, dictationSessionId } = get();
          const targetSessionId = event.session_id ?? activeSessionId;
          if (!targetSessionId) return;
          if (targetSessionId === dictationSessionId) return;

          // Create one segment per Whisper/Parakeet segment to preserve timestamps
          const newSegments: DbSegment[] = [];
          for (const seg of event.segments) {
            const text = seg.text.trim();
            if (!text) continue;
            newSegments.push({
              id: crypto.randomUUID(),
              session_id: targetSessionId,
              source: event.source,
              text,
              audio_offset_seconds:
                event.audio_offset_seconds + seg.start_ms / 1000,
              chunk_duration_seconds: (seg.end_ms - seg.start_ms) / 1000,
              confidence: seg.confidence,
              created_at: new Date().toISOString(),
              chunk_index: event.chunk_index,
              original_text: null,
              edited_at: null,
              deleted_at: null,
              hidden: 0,
              speaker_id: seg.speaker_id ?? null,
            });
          }

          // Track the highest end-offset seen from a backfill chunk so the
          // chat indicator can sit at the actual backfill→live boundary.
          // Stays null until the first backfill chunk lands — using the
          // requested duration as a placeholder would over-shoot the
          // effective (clamped) boundary and mis-classify early live
          // segments as backfill. Updated even for empty chunks (silence
          // still advances the rewind cursor).
          if (event.origin === "backfill" && targetSessionId === get().activeSessionId) {
            const chunkEnd = event.audio_offset_seconds + event.chunk_duration_seconds;
            const current = get().backfillBoundarySeconds;
            if (current == null || chunkEnd > current) {
              set({ backfillBoundarySeconds: chunkEnd });
            }
          }

          if (newSegments.length === 0) return;

          try {
            for (const segment of newSegments) {
              await insertSegment(segment);
            }

            // DB persistence is done. The remaining work updates the in-memory
            // active-session view; only do it if the target session is still
            // the active one. Late arrivals after stop persist to DB but don't
            // disturb whatever the user navigated to.
            const currentActiveId = get().activeSessionId;
            if (!currentActiveId || currentActiveId !== targetSessionId) return;

            // Auto-title from first segment — re-read state to avoid race
            const currentSegments = get().activeSessionSegments;
            if (currentSegments.length === 0) {
              const title = newSegments[0].text.slice(0, 60);
              await updateSessionTitle(targetSessionId, title);
            }

            // Re-check after the title update await
            if (get().activeSessionId !== targetSessionId) return;

            // Re-read activeSessionSegments after awaits to avoid overwriting
            // segments inserted by a concurrent onLiveSegment call
            const latestSegments = get().activeSessionSegments;
            const updated = [...latestSegments, ...newSegments].sort(
              (a, b) => a.audio_offset_seconds - b.audio_offset_seconds,
            );
            set({ activeSessionSegments: updated });

            // Refresh only the active session in the sidebar (avoids full SELECT *)
            // Throttled to max 1x/sec — sidebar lag is imperceptible,
            // and setLivePhase("Stopped") does a full loadSessions() for final state.
            const now = Date.now();
            if (now - lastSessionsRefreshTime >= 1000) {
              lastSessionsRefreshTime = now;
              const freshSession = await getSession(targetSessionId);
              if (freshSession) {
                set({
                  sessions: get().sessions.map((s) =>
                    s.id === targetSessionId ? freshSession : s,
                  ),
                });
              }
            }
          } catch (e) {
            // If the session row is gone (dictation, deleted session, or a
            // very-late segment after the session was removed), the segments
            // FK fails — log and drop, don't alarm the user.
            const msg = e instanceof Error ? e.message : String(e);
            if (/FOREIGN KEY|no such|segments_session/i.test(msg)) {
              console.debug(
                `[segment] dropped for missing session ${targetSessionId}:`,
                msg,
              );
              return;
            }
            reportDbFailure(
              "onLiveSegment/persist",
              "Couldn't save transcript segment",
              e,
              { id: "segment-write-error" },
            );
          }
        });
      },

      onBackfillComplete: () => {
        set({ backfillActive: false });
      },

      onSessionPartReady: (event) => {
        // The Rust finalize path inserts the parts row before emitting, so
        // by the time we get here the DB is already authoritative — this
        // listener just refreshes the in-store views. Enqueue on
        // segmentQueueTail so the refresh runs strictly before
        // `setLivePhase("Stopped")`'s completion handler reads SUM(parts).
        enqueueSegmentWork(async () => {
          try {
            const refreshed = await listSessionAudioParts(event.session_id);
            const { activeSessionId, selectedSessionId } = get();
            const patch: {
              activeSessionParts?: DbAudioPart[];
              viewSessionParts?: DbAudioPart[];
            } = {};
            if (activeSessionId === event.session_id) {
              patch.activeSessionParts = refreshed;
            }
            if (selectedSessionId === event.session_id) {
              patch.viewSessionParts = refreshed;
            }
            if (Object.keys(patch).length > 0) {
              set(patch);
            }
          } catch (e) {
            console.error("Failed to refresh audio parts:", e);
          }
        });
      },

      recoverActiveSession: async (sessionId: string, effectiveStartEpochMs?: number) => {
        // If we already have this session active, skip
        if (get().activeSessionId === sessionId) return;

        // Snapshot the selection at entry. Recovery restoring the ACTIVE session
        // state always runs; the forced view navigation below is boot-time
        // convenience and must not stomp a session the user opened during the
        // async gap (commit-after-navigation).
        const selectedAtStart = get().selectedSessionId;

        try {
          const [segments, session, parts] = await Promise.all([
            getSessionSegments(sessionId),
            getSession(sessionId),
            listSessionAudioParts(sessionId),
          ]);

          set({
            activeSessionId: sessionId,
            activeSessionSegments: segments,
            activeSessionParts: parts,
            liveTranscriptionActive: true,
            activeSessionStartTime: effectiveStartEpochMs
              ?? (session ? new Date(session.created_at + "Z").getTime() : Date.now()),
            // Initialize the Current Insight from the persisted Default at
            // session start. Mid-session changes to the Default in Settings
            // do not retroactively update this — Settings affects future
            // sessions only.
            currentInsightId: get().settings.insights.defaultInsightId,
          });

          if (session && get().selectedSessionId === selectedAtStart) {
            set({
              selectedSessionId: sessionId,
              viewSession: session,
              viewSessionSegments: segments,
              viewSessionParts: parts,
              currentView: "note-detail",
            });
          }
        } catch (e) {
          console.error("Failed to recover active session:", e);
        }
      },

      // Actions
      loadSessions: async () => {
        try {
          const sessions = await listSessions();
          // Diff-merge (C3): unchanged rows keep their object identity so a
          // sync-applied reload doesn't remount every card in the list.
          set({ sessions: mergeRowsById(get().sessions, sessions) });
        } catch (e) {
          console.error("Failed to load sessions:", e);
        }
      },

      startSyncAppliedRefresh: async () => {
        // Debounce so a long pulled backlog (many rapid `sync://applied` events) triggers a
        // SINGLE coarse refresh instead of thrashing the UI. Coarse-only by design (v1): no
        // fine-grained per-row invalidation — reload the whole session/folder/tag views.
        let timer: ReturnType<typeof setTimeout> | undefined;
        let maxTimer: ReturnType<typeof setTimeout> | undefined;
        const fire = () => {
          if (timer) clearTimeout(timer);
          if (maxTimer) clearTimeout(maxTimer);
          timer = undefined;
          maxTimer = undefined;
          void get().syncAppliedCoarseRefresh();
        };
        const coarseRefresh = () => {
          if (timer) clearTimeout(timer);
          timer = setTimeout(fire, SYNC_APPLIED_DEBOUNCE_MS);
          // C1: trailing debounce with a max-wait ceiling. The ceiling is armed
          // by the first event of a burst and is NOT reset by later ones, so a
          // peer that writes continuously can't starve the refresh.
          if (!maxTimer) maxTimer = setTimeout(fire, SYNC_APPLIED_MAX_WAIT_MS);
        };
        const unlisten = await listen(SYNC_APPLIED_EVENT, coarseRefresh);
        return () => {
          if (timer) clearTimeout(timer);
          if (maxTimer) clearTimeout(maxTimer);
          unlisten();
        };
      },

      /**
       * One coarse refresh of every list surface a merged batch can touch,
       * committed as a SINGLE set() (C2). Six independent commits produced six
       * renders per batch — folders arriving a frame before the sessions that
       * live in them made the list visibly reshuffle. Reads run concurrently and
       * land together, so the UI moves once, consistently.
       */
      syncAppliedCoarseRefresh: async () => {
        try {
          const [
            sessions,
            folders,
            sessionFolderRows,
            tags,
            sessionTagRows,
            dictation,
          ] = await Promise.all([
            listSessions(),
            listFolders(),
            listAllSessionFolders(),
            listTags(),
            listAllSessionTags(),
            // B1: dictation history is a synced table too — without this the
            // dictation list stayed on whatever it read at boot.
            listDictationHistory(),
          ]);
          const state = get();
          set({
            sessions: mergeRowsById(state.sessions, sessions),
            ...folderPatch(state, folders),
            sessionFolderMap: groupBySession(
              sessionFolderRows,
              (r) => r.folder_id,
            ),
            tags: mergeRowsById(state.tags, tags),
            sessionTagMap: groupBySession(sessionTagRows, (r) => r.tag_id),
            dictationHistory: mergeRowsById(state.dictationHistory, dictation),
            syncAppliedSeq: state.syncAppliedSeq + 1,
          });
        } catch (e) {
          console.error("Failed to refresh views after sync:", e);
        }
        // D4 (Gap 2): live-refresh the OPEN non-active session's row + segments +
        // parts so a remote-live follow-along fills as rows merge (no manual
        // reopen). Its own commit: it re-checks the open session after its reads
        // and can navigate away (remote delete), which must not be entangled with
        // the list commit above. The local active session reads from
        // activeSessionSegments and is skipped inside.
        await get().refreshOpenViewSession();
      },

      loadFolders: async () => {
        try {
          const folders = await listFolders();
          set(folderPatch(get(), folders));
        } catch (e) {
          console.error("Failed to load folders:", e);
        }
      },

      loadSessionFolders: async () => {
        try {
          const rows = await listAllSessionFolders();
          set({ sessionFolderMap: groupBySession(rows, (r) => r.folder_id) });
        } catch (e) {
          console.error("Failed to load session folders:", e);
        }
      },

      loadTags: async () => {
        try {
          const tags = await listTags();
          set({ tags: mergeRowsById(get().tags, tags) });
        } catch (e) {
          console.error("Failed to load tags:", e);
        }
      },

      loadSessionTags: async () => {
        try {
          const rows = await listAllSessionTags();
          set({ sessionTagMap: groupBySession(rows, (r) => r.tag_id) });
        } catch (e) {
          console.error("Failed to load session tags:", e);
        }
      },

      createTag: async (name: string, color: string | null = null) => {
        const existing = await getTagByName(name);
        if (existing) return existing;
        const id = crypto.randomUUID();
        await dbCreateTag(id, name, color);
        const tag: DbTag = { id, name, color, created_at: new Date().toISOString() };
        set({ tags: [...get().tags, tag] });
        return tag;
      },

      deleteTagAction: async (id: string) => {
        await dbDeleteTag(id);
        set({ tags: get().tags.filter((t) => t.id !== id) });
        const sessionTagMap = { ...get().sessionTagMap };
        for (const sessionId of Object.keys(sessionTagMap)) {
          sessionTagMap[sessionId] = sessionTagMap[sessionId].filter((tid) => tid !== id);
          if (sessionTagMap[sessionId].length === 0) delete sessionTagMap[sessionId];
        }
        set({ sessionTagMap });
      },

      addTagToSession: async (sessionId: string, tagName: string, source: "manual" | "auto" | "ai" = "manual") => {
        let tag = await getTagByName(tagName);
        if (!tag) {
          tag = await get().createTag(tagName);
        }
        await dbAddSessionTag(sessionId, tag.id, source);
        const map = { ...get().sessionTagMap };
        const current = map[sessionId] ?? [];
        if (!current.includes(tag.id)) {
          map[sessionId] = [...current, tag.id];
          set({ sessionTagMap: map });
        }
      },

      removeTagFromSession: async (sessionId: string, tagId: string) => {
        await dbRemoveSessionTag(sessionId, tagId);
        const map = { ...get().sessionTagMap };
        const current = map[sessionId] ?? [];
        map[sessionId] = current.filter((id) => id !== tagId);
        if (map[sessionId].length === 0) delete map[sessionId];
        set({ sessionTagMap: map });
      },

      /**
       * Starts a recording session. Never rejects: this is the single seam every
       * entry point (sidebar button, global shortcut, tray menu) funnels through,
       * and two of those three are fire-and-forget event handlers with nowhere to
       * put a rejection — the shortcut path used to reject unhandled and show the
       * user nothing at all. Failures are surfaced by `reportSessionStartFailure`.
       */
      createAndStartSession: async (backfillSeconds?: number, trigger?: string) => {
        // Single-flight. The opening `dbCreateSession` can block for the whole
        // write-lock retry budget while the sync drain catches up, so without this
        // a second click (or the shortcut fired twice) would race a second row.
        if (get().creatingSession) return;
        set({ creatingSession: true });

        const requestedBackfill = (backfillSeconds ?? 0) > 0;
        try {
          const { settings, enginePhase, captureStatus } = get();

          if (enginePhase !== "ready") {
            throw new Error("Engine is not ready");
          }
          if (captureStatus?.state !== "Capturing") {
            throw new Error("Audio capture is not active");
          }

          const source = effectiveCaptureSource(
            settings.captureSource,
            get().screenCapturePermission,
          );
          get().requestScreenCaptureIfUndetermined(settings.captureSource);

          const sessionId = crypto.randomUUID();

          // Attribute the recording to THIS device (LIVE_SESSION_STATE D2); null when
          // sync is not configured → single-device semantics unchanged.
          await dbCreateSession(
            sessionId,
            source,
            get().syncStatus?.deviceFingerprint ?? null,
          );

          const config: LiveTranscriptionConfig = {
            backfill_seconds: backfillSeconds ?? 0,
            source,
            mix_config: source === "Mixed" ? settings.mixConfig : null,
            language: settings.language,
            session_id: sessionId,
            audio_save_location: settings.audioSaveLocation,
            audio_export_format: settings.audioExportFormat,
            mp3_bitrate: settings.audioExportFormat === "mp3" ? settings.mp3Bitrate : null,
            diarization: settings.diarizationEnabled,
            source_kind: "session",
          };

          // Pre-set `backfillActive` before the await so any `backfill-complete`
          // event emitted by the spawned live task during the await transitions
          // it cleanly to false. If we set it post-await instead, a fast or
          // empty-branch backfill-complete could fire before our set, the
          // listener would clear it to false, and our subsequent set would
          // overwrite it back to true — leaving the UI affordance stuck on.
          if (requestedBackfill) {
            set({ backfillActive: true });
          }

          const result = await commands.startLiveTranscription(config);
          if (result.status === "error") {
            // Clean up the DB row we just created
            await dbDeleteSession(sessionId).catch(() => {});
            throw new Error(commandErrorMessage(result.error));
          }

          trackSessionCreated({
            source,
            backfill_seconds: backfillSeconds ?? 0,
            trigger: trigger ?? "unknown",
          });

          // Note: `backfillActive` deliberately omitted — the pre-await set
          // above plus the `backfill-complete` listener are the source of
          // truth. Re-asserting it here would re-introduce the race.
          set({
            activeSessionId: sessionId,
            activeSessionSegments: [],
            activeSessionParts: [],
            activeSessionStartTime: result.data.effective_start_epoch_ms,
            liveTranscriptionActive: true,
            livePhase: "Running",
            currentView: "note-detail",
            selectedSessionId: sessionId,
            // Initialize Current Insight from the persisted Default at session
            // start. See `recoverActiveSession` for the same pattern.
            currentInsightId: get().settings.insights.defaultInsightId,
            // backfillActive intentionally omitted — pre-set before the await
            // (and listener-driven thereafter) so a fast `backfill-complete`
            // event arriving during the await isn't overwritten back to true.
            backfillBoundarySeconds: null,
          });

          // Reload sidebar
          const sessions = await listSessions();
          set({ sessions });
        } catch (e) {
          // Covers the error-status branch above AND a throwing
          // `startLiveTranscription`, so the "Processing prior audio" affordance
          // can't stay stuck on after a failed start.
          if (requestedBackfill) set({ backfillActive: false });
          reportSessionStartFailure(e);
        } finally {
          set({ creatingSession: false });
        }
      },

      resumeSession: async (sessionId: string) => {
        const {
          settings,
          enginePhase,
          captureStatus,
          activeSessionId,
          liveTranscriptionActive,
          sessionStopping,
        } = get();

        if (liveTranscriptionActive || sessionStopping || activeSessionId) {
          toast.error("Another session or dictation is already running.");
          return;
        }
        if (enginePhase !== "ready") {
          toast.error("Speech recognition isn't ready yet.");
          return;
        }
        if (captureStatus?.state !== "Capturing") {
          toast.error("The mic isn't on yet.");
          return;
        }

        // A null here has two very different causes — no such row (legitimate)
        // vs. the read itself failing. Log the failing case so the generic
        // "Could not load session." below is diagnosable.
        const session = await getSession(sessionId).catch((e) => {
          logDbFailure("resumeSession/getSession", e);
          return null;
        });
        if (!session) {
          toast.error("Couldn't load session.");
          return;
        }
        // Defense-in-depth against the resume race (LIVE_SESSION_STATE resume-race
        // transition). The `status !== 'completed'` refusal below is the operative
        // guard and is strictly stronger — once a foreign device's `recording` write
        // has synced, that check already refuses. This belt-and-suspenders adds
        // nothing to the race window but yields a TRUTHFUL "live on <label>" message
        // instead of the generic refusal when a fresh foreign owner holds the session.
        const myFingerprint = get().syncStatus?.deviceFingerprint ?? null;
        const owner = session.recording_device_id;
        if (session.status === "recording" && owner && owner !== myFingerprint) {
          const freshCheckSegments = await getSessionSegments(sessionId).catch(
            () => [],
          );
          if (!isRecordingStale(session, freshCheckSegments)) {
            const label =
              get().syncStatus?.roster.find((r) => r.fingerprint === owner)
                ?.label ?? "another device";
            toast.error(`This session is live on ${label}.`);
            return;
          }
          // A stale foreign owner falls through to the generic refusal below (v1 does
          // not take over a session recorded elsewhere — see Non-goals).
        }
        if (session.status !== "completed") {
          toast.error("This session is not in a state that can be resumed.");
          return;
        }
        if (session.session_type === "manual") {
          toast.error("Manual notes can't be resumed as recordings.");
          return;
        }

        const [existingSegments, existingParts] = await Promise.all([
          getSessionSegments(sessionId),
          listSessionAudioParts(sessionId),
        ]);

        if (existingParts.length === 0) {
          toast.error("This session has no audio to resume from.");
          return;
        }

        const offsetBaseSeconds = existingParts.reduce(
          (acc, p) => acc + p.duration_seconds,
          0,
        );
        const nextPartIndex = existingParts.length;

        const source = effectiveCaptureSource(
          settings.captureSource,
          get().screenCapturePermission,
        );
        get().requestScreenCaptureIfUndetermined(settings.captureSource);

        const config: LiveTranscriptionConfig = {
          backfill_seconds: 0,
          source,
          mix_config: source === "Mixed" ? settings.mixConfig : null,
          language: settings.language,
          session_id: sessionId,
          audio_save_location: settings.audioSaveLocation,
          audio_export_format: settings.audioExportFormat,
          mp3_bitrate:
            settings.audioExportFormat === "mp3" ? settings.mp3Bitrate : null,
          diarization: settings.diarizationEnabled,
          resume: {
            part_index: nextPartIndex,
            offset_base_seconds: offsetBaseSeconds,
          },
          source_kind: "session",
        };

        const result = await commands.startLiveTranscription(config);
        if (result.status === "error") {
          // No DB rollback needed — we deferred the status flip until after
          // backend success.
          toast.error(`Couldn't resume session: ${commandErrorMessage(result.error)}`);
          return;
        }

        // Status flip happens *after* the backend has accepted the start, so a
        // rejected resume leaves the session as `completed`.
        // Re-attribute to THIS device — a resumed session re-owns to whoever resumed
        // it (LIVE_SESSION_STATE D2). Null when sync is not configured.
        await dbMarkSessionRecording(
          sessionId,
          get().syncStatus?.deviceFingerprint ?? null,
        ).catch((e) => console.error("Failed to flip session to recording:", e));

        // Sidebar's `isRecording` keys off `activeSessionId`, so we don't
        // need to reload the sessions list — the badge updates from
        // activeSessionId alone.
        set({
          activeSessionId: sessionId,
          activeSessionSegments: existingSegments,
          activeSessionParts: existingParts,
          activeSessionStartTime: result.data.effective_start_epoch_ms,
          liveTranscriptionActive: true,
          livePhase: "Running",
          currentView: "note-detail",
          selectedSessionId: sessionId,
          sessionStopping: false,
          // Initialize Current Insight from the persisted Default at session
          // resume. See `recoverActiveSession` for the same pattern.
          currentInsightId: get().settings.insights.defaultInsightId,
          backfillActive: false,
          backfillBoundarySeconds: null,
        });
      },

      stopActiveSession: async () => {
        const { activeSessionId, sessionStopping } = get();
        if (!activeSessionId || sessionStopping) return;

        // Flip the UI immediately — the Rust command returns right away but
        // the loop still needs to drain the current chunk and finalize the
        // WAV before emitting Stopped. Users shouldn't see the stop button
        // appear to hang during that window.
        set({ sessionStopping: true });

        try {
          await commands.stopLiveTranscription("session");
        } catch (e) {
          console.error("Failed to stop session:", e);
          set({ sessionStopping: false });
        }
      },

      openSession: async (id: string) => {
        // Stamp this open as the latest navigation (covers the active-session
        // early return below too, so it supersedes any in-flight open).
        const requestSeq = ++navRequestSeq;
        const { activeSessionId } = get();

        if (id === activeSessionId) {
          set({
            currentView: "note-detail",
            selectedSessionId: id,
          });
          return;
        }

        try {
          const [session, segments, parts] = await Promise.all([
            getSession(id),
            getSessionSegments(id),
            listSessionAudioParts(id),
          ]);
          // Post-await recheck (commit-after-navigation): a later navigation
          // (open, navigateTo, or delete) has taken over — its selection wins,
          // so drop these reads rather than clobbering the newer view.
          if (navRequestSeq !== requestSeq) return;
          set({
            currentView: "note-detail",
            selectedSessionId: id,
            viewSession: session,
            viewSessionSegments: segments,
            viewSessionParts: parts,
          });
        } catch (e) {
          reportDbFailure("openSession", "Couldn't open session", e);
        }
      },

      deleteSession: async (id: string) => {
        const { activeSessionId, selectedSessionId } = get();

        // Can't delete active recording session
        if (id === activeSessionId) return;

        // A delete of the open session navigates to the list below; supersede any
        // in-flight openSession so its late reads can't re-open a deleted row.
        navRequestSeq++;

        try {
          // Read part paths *before* the cascade deletes them. Without this
          // ordering, the file cleanup would race the row delete and the
          // helper would fall back to the legacy current-dir glob — orphaning
          // any parts saved to a different `audioSaveLocation`.
          let partPaths: string[] = [];
          try {
            partPaths = (await listSessionAudioParts(id)).map((p) => p.file_path);
          } catch {
            partPaths = [];
          }
          await dbDeleteSession(id);
          await deleteSessionAudio(id, partPaths, get().settings.audioSaveLocation);
          await clearDictationSessionLink(id);
          trackSessionDeleted();
          const sessions = await listSessions();
          const { [id]: _, ...restMap } = get().sessionFolderMap;
          const { [id]: _t, ...restTagMap } = get().sessionTagMap;

          // Refresh dictation history if viewing dictation list
          if (get().listFilter.type === "dictation") {
            get().loadDictationHistory();
          }

          if (selectedSessionId === id) {
            set({
              sessions,
              sessionFolderMap: restMap,
              sessionTagMap: restTagMap,
              currentView: "note-list",
              selectedSessionId: null,
              viewSession: null,
              viewSessionSegments: [],
            });
          } else {
            set({ sessions, sessionFolderMap: restMap, sessionTagMap: restTagMap });
          }
        } catch (e) {
          reportDbFailure("deleteSession", "Couldn't delete session", e);
        }
      },

      // Escape hatch (LIVE_SESSION_STATE.md Q1): finalize a foreign-and-stale
      // 'recording' row the owner-only boot sweep will never touch (dead device or
      // same-hardware re-pair orphan). The DB write is a plain LWW status flip
      // (no destructive recompute — see db.markSessionCompleted). Reload the list +
      // the open view row so the flip renders immediately.
      markSessionCompleted: async (id: string) => {
        try {
          await dbMarkSessionCompleted(id);
          const sessions = await listSessions();
          set({ sessions });
          if (get().selectedSessionId === id) {
            const row = await getSession(id);
            // Post-await recheck (commit-after-navigation): the user may have
            // navigated to another session while getSession was in flight —
            // don't overwrite the now-open view with this row.
            if (row && get().selectedSessionId === id) set({ viewSession: row });
          }
        } catch (e) {
          reportDbFailure(
            "markSessionCompleted",
            "Couldn't mark session completed",
            e,
          );
        }
      },

      navigateTo: (view, sessionId) => {
        navRequestSeq++; // supersede any in-flight openSession
        set({
          currentView: view,
          selectedSessionId: sessionId ?? null,
        });
      },

      settingsRequest: null,
      setSettingsRequest: (request) => {
        set({ settingsRequest: request });
      },
      welcomeVisibility: "auto",
      setWelcomeVisibility: (welcomeVisibility) => set({ welcomeVisibility }),

      interruptedRecording: null,
      takeInterruptedRecording: async () => {
        // The boot sweep fills the backend's inbox during setup.
        await waitForBackendReady();
        const interrupted = await commands.takeInterruptedRecording();
        if (interrupted) set({ interruptedRecording: interrupted });
      },
      dismissInterruptedRecording: () => set({ interruptedRecording: null }),

      setSyncConfig: (partial) => {
        set({ syncConfig: { ...get().syncConfig, ...partial } });
      },
      setSyncStatus: (status) => {
        // Mirror the non-secret handles the UI persists. Never store tokens or
        // the vault key here — those stay in the OS keychain (Rust side).
        //
        // Non-destructive mirror: a signed-out / disconnected status DTO returns
        // serverUrl:"" and email:null (Rust `sync_status`). Blindly mirroring those into
        // the PERSISTED syncConfig meant one signed-out poll wiped the relay URL the user
        // configured (and their saved email) — so a later boot lost the relay entirely.
        // Only mirror MEANINGFUL values: never clobber a non-empty saved serverUrl with an
        // empty one, and never null a persisted email from a signed-out DTO. Sign-out
        // clears the email deliberately through its OWN path (handleSignOut →
        // setSyncConfig({ email: null })), not through a status poll.
        const prev = get().syncConfig;
        // Unreadable changes stay held while sync is off, but only a running drain counts
        // them, so the status says 0. Keep the last count for the same account.
        const held = get().syncStatus;
        if (
          status?.email &&
          !status.syncEnabled &&
          held?.email === status.email &&
          held.serverUrl === status.serverUrl &&
          (held.cryptoQuarantined ?? 0) > (status.cryptoQuarantined ?? 0)
        ) {
          status = { ...status, cryptoQuarantined: held.cryptoQuarantined };
        }
        set({
          syncStatus: status,
          ...(status
            ? {
                syncConfig: {
                  ...prev,
                  serverUrl: status.serverUrl || prev.serverUrl,
                  email: status.email ?? prev.email,
                  syncEnabled: status.syncEnabled,
                  deviceFingerprint: status.deviceFingerprint,
                },
              }
            : {}),
        });
      },
      refreshSyncStatus: async () => {
        try {
          const status = await syncCommands.status();
          get().setSyncStatus(status);
        } catch (e) {
          // Surface the failure verbatim; do NOT auto-route or fall back. A
          // broken connection is the user's to fix (feedback_surface_ai_errors).
          const msg = e instanceof Error ? e.message : String(e);
          console.error("Failed to fetch sync status:", msg);
          // R3: drain-level connectivity is now surfaced by the backend as a
          // typed phase=="unreachable" on a successful status fetch (the drain
          // classifies connect/timeout at the transport). This catch is only for
          // a failed status COMMAND itself, so we still surface it verbatim as an
          // error and never fabricate `relayConn = unreachable` by string-parsing.
          //
          // Carry the whole previous snapshot forward by construction: a status-fetch
          // failure is a connection problem, not evidence the backlog changed (T024),
          // and a field this path forgets to copy (cryptoQuarantined did) silently
          // blanks a standing warning on one IPC blip. Only the four identity fields
          // come from syncConfig, which is authoritative for them. NOT routed through
          // `setSyncStatus` — an error snapshot must not run the syncConfig mirror.
          const prev = get().syncStatus;
          set({
            syncStatus: {
              ...(prev ?? EMPTY_SYNC_STATUS),
              phase: "error",
              lastError: msg,
              serverUrl: get().syncConfig.serverUrl,
              email: get().syncConfig.email,
              deviceFingerprint: get().syncConfig.deviceFingerprint,
              syncEnabled: get().syncConfig.syncEnabled,
            },
          });
        }
      },

      probeRelay: async (url: string) => {
        const token = ++relayProbeToken;
        set({ relayConn: { kind: "testing" } });
        try {
          const ok = await syncCommands.probe(url);
          // Single-flight: a newer probe (or a resetProbe) superseded us while
          // the request was in flight — discard this now-stale result.
          if (token !== relayProbeToken) return;
          set({
            relayConn: {
              kind: "ok",
              engineVersion: ok.engineVersion,
              protocolVersion: ok.protocolVersion,
              latencyMs: ok.latencyMs,
              normalizedUrl: ok.normalizedUrl,
              versionAdvisory: ok.versionAdvisory,
            },
          });
          // Test-and-save (plan §0.1): persist the server's normalized URL on a
          // successful probe — but ONLY when signed out. A signed-in device's
          // URL is locked (changing it signs the device out; that's an explicit
          // AlertDialog flow in T027), so never mutate it from an ambient probe.
          const signedIn = get().syncConfig.email != null;
          if (!signedIn) {
            get().setSyncConfig({ serverUrl: ok.normalizedUrl });
          }
        } catch (e) {
          if (token !== relayProbeToken) return;
          // The T025 contract rejects with a tagged RelayProbeError; map it
          // straight through (verbatim `raw` preserved). Any non-tagged throw
          // (e.g. the sync feature not built) is treated as a connection-level
          // failure with its message surfaced verbatim — never swallowed.
          const err = e as Partial<RelayProbeError> | undefined;
          if (
            err &&
            typeof err === "object" &&
            (err.kind === "unreachable" ||
              err.kind === "tls-error" ||
              err.kind === "not-a-relay") &&
            typeof err.raw === "string"
          ) {
            set({ relayConn: { kind: err.kind, raw: err.raw } });
          } else {
            const raw = e instanceof Error ? e.message : String(e);
            set({ relayConn: { kind: "unreachable", raw } });
          }
        }
      },

      resetProbe: () => {
        // Bump the token so any in-flight probe's response is discarded
        // (cancel-on-edit), then return health to idle.
        relayProbeToken++;
        set({ relayConn: { kind: "idle" } });
      },

      setListFilter: (filter) => {
        set({ listFilter: filter });
      },

      refreshDevices: async () => {
        try {
          const result = await commands.listAudioDevices();
          if (result.status === "ok") {
            get().applyDeviceList(result.data);
          }
        } catch (e) {
          console.error("Failed to refresh devices:", e);
        }
      },

      applyDeviceList: (devices) => {
        const prevSelectedId = get().settings.selectedMicDeviceId;
        set({ devices });

        // Reconcile selection. Only inputs are eligible for the mic.
        if (prevSelectedId == null) return;
        const stillPresent = devices.some(
          (d) => d.id === prevSelectedId && d.device_type === "Input",
        );
        if (stillPresent) return;

        // The persisted mic is gone. Drop to "follow default" and tell
        // the user which device they're now on. The toast id dedupes if
        // the broker fires several `devices-changed` in quick succession
        // (e.g. during a bluetooth disconnect storm).
        const newDefault = devices.find(
          (d) => d.is_default && d.device_type === "Input",
        );
        set((state) => ({
          settings: { ...state.settings, selectedMicDeviceId: null },
        }));
        toast.info(
          newDefault
            ? `Mic disconnected. Using ${newDefault.name}.`
            : "Mic disconnected. Using the system default.",
          { id: "mic-disappeared" },
        );
      },

      startRewind: async () => {
        set({ rewindError: null });
        const { selectedMicDeviceId, captureSource, bufferMaxSeconds } = get().settings;
        const result = await commands.startCapture(
          selectedMicDeviceId,
          captureSource,
          bufferMaxSeconds,
        );
        if (result.status === "error") {
          set({ rewindError: `Couldn't start Rewind: ${commandErrorMessage(result.error)}` });
        }
      },

      pauseRewind: async () => {
        const result = await commands.stopCapture();
        if (result.status === "error") {
          toast.error(`Couldn't pause Rewind: ${commandErrorMessage(result.error)}`);
          return false;
        }
        return true;
      },

      autoSetup: (opts) => {
        // One run at a time: Retry, a remount and the first launch can all
        // call this while a run is still awaiting its download, and a second
        // run would start a second download of the same model.
        if (autoSetupInFlight) return autoSetupInFlight;
        autoSetupInFlight = (async () => {
          // HMR-preserved Zustand store already holds "ready" when the backend
          // is warm — skip the whole setup path. On fresh app start enginePhase
          // is "idle", so this falls through to full init. Backend commands are
          // idempotent (startCapture treats AlreadyRunning as Ok,
          // init_transcription_client short-circuits on is_some()), so any
          // duplicate calls are harmless.
          if (get().enginePhase === "ready") return;

          // The webview boots concurrently with the Rust setup hook, so a fast
          // frontend can invoke commands whose managed state doesn't exist yet
          // ("state not managed" — observed on the Windows canary). Wait for
          // the backend's ready flag before the first engine command; the flag
          // itself is builder-managed, so this poll can never race.
          await waitForBackendReady();

          const { settings } = get();

          // Read the Screen Recording permission (it gates the Core Audio tap
          // behind system audio on macOS 14.2+) without prompting. Rewind runs
          // mic-only until it is granted; the prompt waits for an explicit
          // action that needs system audio.
          const permissionRes = await commands.checkScreenCapturePermission();
          const permission =
            permissionRes.status === "ok"
              ? deriveScreenCapturePermission(
                  permissionRes.data,
                  settings.screenCapturePermissionRequested,
                )
              : null;
          set({ screenCapturePermission: permission });

          // Track 1 — Start capture (fire and forget, errors surface via capture-status events)
          commands
            .startCapture(
              settings.selectedMicDeviceId,
              effectiveCaptureSource(settings.captureSource, permission),
              settings.bufferMaxSeconds,
            )
            .then((result) => {
              if (result.status === "error") {
                commands.getCaptureStatus().then((r) => {
                  if (r.status === "ok") get().setCaptureStatus(r.data);
                });
              }
            })
            .catch(() => {});

          // Track 2 — Engine setup
          try {
            // Load devices + catalogue in parallel (non-blocking)
            get()
              .refreshDevices()
              .catch((e) => console.error("Failed to refresh devices:", e));
            get()
              .loadEngineCatalogue()
              .catch((e) => console.error("Failed to load catalogue:", e));

            await get().refreshParakeetModels();
            await get().refreshSortformerStatus();

            const recommendedRes =
              await commands.getRecommendedParakeetVariant();
            if (recommendedRes.status === "error") {
              console.error(
                "getRecommendedParakeetVariant failed; falling back to selected variant:",
                commandErrorMessage(recommendedRes.error),
              );
            }
            const recommended =
              recommendedRes.status === "ok"
                ? recommendedRes.data
                : settings.selectedParakeetVariant;
            set({ recommendedParakeetVariant: recommended });
            // The model this host ran before `recommended` (int8, on a Mac
            // moving to CoreML). It stays the engine until `recommended` has
            // loaded once, and is deleted after that (ADR 0008).
            const previous =
              recommendedRes.status === "ok"
                ? (get().parakeetModels.find(
                    (m) => m.downloaded && m.variant !== recommended,
                  )?.variant ?? null)
                : null;
            // A switch that failed on this app version isn't retried
            // until the next version, or an explicit Retry.
            const appVersion = previous !== null ? await getVersion() : null;
            const failed = settings.coreMlSwitchFailure;
            const skipSwitch =
              !opts?.retry &&
              failed?.variant === recommended &&
              failed.appVersion === appVersion;
            let variant = skipSwitch && previous !== null ? previous : recommended;
            // Why `recommended` couldn't be set up, when `previous` stays.
            let switchFailure: string | null = null;

            const downloaded = get().parakeetModels.some(
              (m) => m.variant === variant && m.downloaded,
            );
            if (!downloaded) {
              set({ enginePhase: "downloading", modelDownloadProgress: 0 });
              const dl = await commands.downloadParakeetModel(variant);
              set({ modelDownloadProgress: null });
              if (dl.status === "error") {
                trackEngineError({
                  error: commandErrorMessage(dl.error),
                  phase: "downloading",
                });
                if (previous === null) {
                  set({
                    enginePhase: "error",
                    engineError: commandErrorMessage(dl.error),
                  });
                  return;
                }
                switchFailure = commandErrorMessage(dl.error);
                variant = previous;
              }
              await get().refreshParakeetModels();
            }

            // Sortformer download is lazy — only when diarization is on.
            if (
              settings.diarizationEnabled &&
              !get().sortformerStatus?.downloaded
            ) {
              set({ modelDownloadProgress: 0 });
              const dl = await commands.downloadSortformerModel("V2_1");
              if (dl.status === "error") {
                console.error(
                  "sortformer download failed; continuing without diarization:",
                  commandErrorMessage(dl.error),
                );
              }
              set({ modelDownloadProgress: null });
              await get().refreshSortformerStatus();
            }

            set({
              enginePhase: "initializing",
              initializingParakeet: { variant, startedAt: Date.now() },
            });
            let initResult = await commands.initTranscriptionClient(
              "Parakeet",
              variant,
              settings.diarizationEnabled,
            );
            if (
              initResult.status === "error" &&
              previous !== null &&
              variant !== previous
            ) {
              trackEngineError({ error: commandErrorMessage(initResult.error), phase: "initializing" });
              switchFailure = commandErrorMessage(initResult.error);
              variant = previous;
              set({ initializingParakeet: { variant, startedAt: Date.now() } });
              initResult = await commands.initTranscriptionClient(
                "Parakeet",
                variant,
                settings.diarizationEnabled,
              );
            }

            // Persist whichever variant we ended up using so Diagnostics,
            // pressure-event tagging, and the next autoSetup pass all see
            // a coherent view.
            if (variant !== settings.selectedParakeetVariant) {
              get().updateSettings({ selectedParakeetVariant: variant });
            }

            if (initResult.status === "error") {
              trackEngineError({ error: commandErrorMessage(initResult.error), phase: "initializing" });
              set({ enginePhase: "error", engineError: commandErrorMessage(initResult.error) });
              return;
            }
            set({ enginePhase: "ready", engineError: null });

            if (switchFailure !== null && appVersion !== null) {
              get().updateSettings({
                coreMlSwitchFailure: { variant: recommended, appVersion },
              });
            } else if (variant === recommended && settings.coreMlSwitchFailure) {
              get().updateSettings({ coreMlSwitchFailure: null });
            }

            if (switchFailure !== null) {
              console.warn(
                `couldn't switch to Parakeet ${recommended}; staying on ${variant}:`,
                switchFailure,
              );
              const showSwitchFailed = (details: string): void =>
                toastNotice(
                  {
                    tone: "neutral",
                    title: COREML_SWITCH_FAILED,
                    body: SWITCH_FAILED_BODY,
                    action: {
                      label: "Try again",
                      run: () =>
                        get()
                          .retryCoreMlSwitch()
                          .catch((e) =>
                            showSwitchFailed(
                              e instanceof Error ? e.message : String(e),
                            ),
                          ),
                    },
                    details,
                  },
                  { id: "parakeet-model-switch" },
                );
              showSwitchFailed(switchFailure);
            } else if (previous !== null && variant === recommended) {
              // `recommended` loaded and warmed up: `previous` is dead weight.
              const del = await commands.deleteParakeetModel(previous);
              if (del.status === "error") {
                console.error(
                  `couldn't delete the replaced Parakeet ${previous} model:`,
                  commandErrorMessage(del.error),
                );
              }
              await get().refreshParakeetModels();
            }
          } catch (e) {
            // console.error routes through the frontend log bridge, so the
            // failure lands in the unified log file — engine setup errors on
            // a user's machine must be diagnosable from logs alone.
            console.error("engine autoSetup failed:", e);
            set({ enginePhase: "error", engineError: String(e) });
          }
        })().finally(() => {
          autoSetupInFlight = null;
        });
        return autoSetupInFlight;
      },

      loadEngineCatalogue: async () => {
        try {
          const r = await commands.getEngineCatalogue();
          if (r.status === "ok") set({ engineCatalogue: r.data });
        } catch (e) {
          console.error("Failed to load engine catalogue:", e);
        }
      },

      refreshParakeetModels: async () => {
        try {
          const r = await commands.getParakeetModels();
          if (r.status === "ok") set({ parakeetModels: r.data });
        } catch (e) {
          console.error("Failed to refresh parakeet models:", e);
        }
      },

      refreshSortformerStatus: async () => {
        try {
          const r = await commands.getSortformerStatus();
          if (r.status === "ok") set({ sortformerStatus: r.data });
        } catch (e) {
          console.error("Failed to refresh sortformer status:", e);
        }
      },

      downloadParakeetModel: async (variant: ParakeetVariantDto) => {
        set({ modelDownloadProgress: 0 });
        try {
          const result = await commands.downloadParakeetModel(variant);
          if (result.status === "error") {
            throw new Error(commandErrorMessage(result.error));
          }
          await get().refreshParakeetModels();
        } finally {
          set({ modelDownloadProgress: null });
        }
      },

      setSpeakerName: (sessionId: string, speakerKey: SpeakerKey, name: string) => {
        const trimmed = name.trim();
        const current = normalizeSpeakerNames(
          get().settings.speakerNames[sessionId],
        )[speakerKey];
        if ((current ?? "") === trimmed) return;
        set((state) => {
          const next = { ...state.settings.speakerNames };
          const sessionMap = normalizeSpeakerNames(next[sessionId]);
          if (trimmed === "") {
            delete sessionMap[speakerKey];
          } else {
            sessionMap[speakerKey] = trimmed;
          }
          if (Object.keys(sessionMap).length === 0) {
            delete next[sessionId];
          } else {
            next[sessionId] = sessionMap;
          }
          return {
            settings: { ...state.settings, speakerNames: next },
          };
        });
      },


      deleteParakeetModel: async (variant: ParakeetVariantDto) => {
        // The running model, or any model while autoSetup is downloading or
        // loading one (it may be about to fall back to it).
        const { enginePhase, settings } = get();
        if (
          enginePhase === "downloading" ||
          enginePhase === "initializing" ||
          (enginePhase === "ready" &&
            variant === settings.selectedParakeetVariant)
        ) {
          throw new Error("Cannot delete the active model");
        }
        const result = await commands.deleteParakeetModel(variant);
        if (result.status === "error") {
          throw new Error(commandErrorMessage(result.error));
        }
        await get().refreshParakeetModels();
      },

      retryCoreMlSwitch: async () => {
        // autoSetup returns early while an engine is ready.
        const shutdown = await commands.shutdownTranscriptionClient();
        if (shutdown.status === "error") {
          // InvalidInput: live transcription is running, so the engine stays.
          // Any other failure has already detached the engine from shared
          // state, so setup can go ahead.
          if (shutdown.error.kind === "InvalidInput") {
            throw new Error(commandErrorMessage(shutdown.error));
          }
          console.warn(
            "engine shutdown failed before the CoreML retry:",
            commandErrorMessage(shutdown.error),
          );
        }
        get().updateSettings({ coreMlSwitchFailure: null });
        set({ enginePhase: "idle", engineError: null, loadedEngineInfo: null });
        await get().autoSetup({ retry: true });
      },

      updateSettings: (partial) => {
        set((state) => ({
          settings: { ...state.settings, ...partial },
        }));

        // Apply the analytics gate BEFORE the tracked-key loop below: switching the
        // toggle OFF must not itself emit a `setting_changed` event on its way out.
        // (`analyticsEnabled` is deliberately absent from `trackedKeys` — YapStack
        // sends no telemetry about the telemetry preference in either direction.)
        if (partial.analyticsEnabled !== undefined) {
          setAnalyticsEnabled(partial.analyticsEnabled);
        }

        const trackedKeys = [
          "captureSource", "theme", "language", "bufferMaxSeconds",
        ] as const;
        for (const key of trackedKeys) {
          if (key in partial) {
            trackSettingChanged({ setting_name: key, new_value: String(partial[key]) });
          }
        }

        if (partial.captureSource !== undefined) {
          get().requestScreenCaptureIfUndetermined(partial.captureSource);
        }

        const needsRestart =
          partial.captureSource !== undefined ||
          partial.selectedMicDeviceId !== undefined ||
          partial.bufferMaxSeconds !== undefined;

        if (needsRestart && get().captureStatus?.state === "Capturing") {
          void get().restartCapture();
        }
      },

      restartCapture: async () => {
        // A restart during a live session would corrupt the recording.
        if (get().activeSessionId !== null) return;
        const { settings, screenCapturePermission } = get();
        try {
          await commands.stopCapture();
          await commands.startCapture(
            settings.selectedMicDeviceId,
            effectiveCaptureSource(settings.captureSource, screenCapturePermission),
            settings.bufferMaxSeconds,
          );
        } catch (e) {
          console.error("Failed to restart capture:", e);
          toast.error("Couldn't restart capture");
        }
        await get().refreshPermissions();
      },

      clearAllSessions: async () => {
        if (get().activeSessionId) {
          toast.error("Stop recording before deleting all sessions.");
          return;
        }
        try {
          // One DB read of all parts paths beats N round-trips through
          // `listSessionAudioParts(session.id)`. Hand the full list to the
          // backend in a single IPC; it validates per-path and skips
          // unknown locations. Sessions with zero parts (manual notes,
          // legacy single-file dictations) still need the glob cleanup.
          const audioSaveLocation = get().settings.audioSaveLocation;
          let allFiles: RecordingFile[] = [];
          try {
            allFiles = await listAllAudioPartFiles();
          } catch (e) {
            console.error("Failed to list audio parts before clear:", e);
          }
          // Capture session ids while the table still has them.
          const sessionIds = get().sessions.map((s) => s.id);
          await deleteAllSessions();
          if (allFiles.length > 0) {
            try {
              await deleteRecordings(allFiles);
            } catch (e) {
              console.error("Failed to delete bulk audio files:", e);
              toast.error("Some audio files were not deleted");
            }
          }
          // Legacy single-file dictations: best-effort, awaited so a
          // failure surfaces. Run sequentially to keep error reporting
          // sane — clear is not latency-critical.
          for (const id of sessionIds) {
            try {
              await commands.deleteSessionWav(id, audioSaveLocation);
            } catch (e) {
              console.error(`Failed to delete legacy WAV for ${id}:`, e);
            }
          }
          trackSessionsCleared();
          set({
            sessions: [],
            sessionFolderMap: {},
            sessionTagMap: {},
            currentView: "note-list",
            selectedSessionId: null,
            viewSession: null,
            viewSessionSegments: [],
          });
        } catch (e) {
          reportDbFailure("clearAllSessions", "Couldn't delete sessions", e);
        }
      },

      // Folder actions
      createFolder: async (name: string, parentId?: string | null, icon?: string | null, color?: string | null, description?: string | null) => {
        try {
          const id = crypto.randomUUID();
          await dbCreateFolder(id, name, parentId ?? null, icon ?? null, color ?? null, description ?? null);
          trackFolderCreated();
          const folders = await listFolders();
          set({ folders, ...deriveFolderState(folders) });
        } catch (e) {
          reportDbFailure("createFolder", "Couldn't create folder", e);
        }
      },

      updateFolder: async (id: string, updates: { name?: string; icon?: string | null; color?: string | null; description?: string | null }) => {
        try {
          await dbUpdateFolder(id, updates);
          const folders = await listFolders();
          set({ folders, ...deriveFolderState(folders) });
        } catch (e) {
          reportDbFailure("updateFolder", "Couldn't update folder", e);
        }
      },

      deleteFolder: async (id: string) => {
        try {
          await keepSubfoldersHidden(get().folders, id);
          await dbDeleteFolder(id);
          const folders = await listFolders();
          const { listFilter } = get();
          const newFilter =
            listFilter.type === "folder" && listFilter.folderId === id
              ? { type: "all" as const }
              : listFilter;
          set({ folders, listFilter: newFilter, ...deriveFolderState(folders) });
          await get().loadSessionFolders();
        } catch (e) {
          reportDbFailure("deleteFolder", "Couldn't delete folder", e);
        }
      },

      moveFolder: async (folderId: string, newParentId: string | null) => {
        try {
          await dbUpdateFolderParent(folderId, newParentId);
          const folders = await listFolders();
          set({ folders, ...deriveFolderState(folders) });
        } catch (e) {
          reportDbFailure("moveFolder", "Couldn't move folder", e);
        }
      },

      reorderFolders: async (folderId: string, overFolderId: string) => {
        try {
          const { folders } = get();
          const dragged = folders.find((f) => f.id === folderId);
          const over = folders.find((f) => f.id === overFolderId);
          if (!dragged || !over || dragged.parent_id !== over.parent_id) return;

          // Get siblings sorted by current sort_order then name
          const siblings = folders
            .filter((f) => f.parent_id === dragged.parent_id)
            .sort((a, b) => a.sort_order - b.sort_order || a.name.localeCompare(b.name));

          const oldIndex = siblings.findIndex((f) => f.id === folderId);
          const newIndex = siblings.findIndex((f) => f.id === overFolderId);
          if (oldIndex === -1 || newIndex === -1 || oldIndex === newIndex) return;

          // Reorder: remove from old position and insert at new
          const reordered = [...siblings];
          const [moved] = reordered.splice(oldIndex, 1);
          reordered.splice(newIndex, 0, moved);

          const updates = reordered.map((f, i) => ({ id: f.id, sort_order: i }));
          await dbReorderFolders(updates);
          const freshFolders = await listFolders();
          set({ folders: freshFolders, ...deriveFolderState(freshFolders) });
        } catch (e) {
          reportDbFailure("reorderFolders", "Couldn't reorder folders", e);
        }
      },

      togglePin: async (sessionId: string) => {
        try {
          const wasPinned = get().sessions.find((s) => s.id === sessionId)?.is_pinned;
          await dbTogglePin(sessionId);
          if (wasPinned) trackSessionUnpinned();
          else trackSessionPinned();
          const sessions = await listSessions();
          set({ sessions });
        } catch (e) {
          reportDbFailure("togglePin", "Couldn't pin", e);
        }
      },

      toggleSessionFolder: async (sessionId: string, folderId: string) => {
        try {
          const { sessionFolderMap, folders } = get();
          const current = sessionFolderMap[sessionId] ?? [];
          const isRemoving = current.includes(folderId);
          if (isRemoving) {
            await dbRemoveSessionFromFolder(sessionId, folderId);
            set({ sessionFolderMap: updateSessionFolderMap(get().sessionFolderMap, sessionId, [], [folderId]) });
          } else {
            const conflicts = await addSessionToFolderWithConflicts(sessionId, folderId, current, folders);
            trackSessionMovedToFolder();
            set({ sessionFolderMap: updateSessionFolderMap(get().sessionFolderMap, sessionId, [folderId], conflicts) });
          }
          const name = get().folders.find(f => f.id === folderId)?.name ?? "folder";
          toast.success(isRemoving ? `Removed from ${name}` : `Added to ${name}`);
        } catch (e) {
          reportDbFailure("toggleSessionFolder", "Couldn't update folder", e);
        }
      },

      addSessionToFolder: async (sessionId: string, folderId: string) => {
        try {
          const { sessionFolderMap, folders } = get();
          const current = sessionFolderMap[sessionId] ?? [];
          const conflicts = await addSessionToFolderWithConflicts(sessionId, folderId, current, folders);
          trackSessionMovedToFolder();
          set({ sessionFolderMap: updateSessionFolderMap(get().sessionFolderMap, sessionId, [folderId], conflicts) });
          const name = get().folders.find(f => f.id === folderId)?.name ?? "folder";
          toast.success(`Added to ${name}`);
        } catch (e) {
          reportDbFailure("addSessionToFolder", "Couldn't add to folder", e);
        }
      },

      removeSessionFromAllFolders: async (sessionId: string) => {
        try {
          await dbRemoveSessionFromAllFolders(sessionId);
          const { [sessionId]: _, ...restMap } = get().sessionFolderMap;
          set({ sessionFolderMap: restMap });
          toast.success("Removed from all folders");
        } catch (e) {
          reportDbFailure(
            "removeSessionFromAllFolders",
            "Couldn't remove from folders",
            e,
          );
        }
      },

      // Segment editing
      editSegmentText: async (segmentId: string, newText: string) => {
        // Mark the edit in progress so a concurrent D4 sync-applied refresh does not
        // clobber this in-flight write (LIVE_SESSION_STATE.md D4 normative).
        set({ editingSegmentId: segmentId });
        try {
          await dbUpdateSegmentText(segmentId, newText);
          await get().refreshViewSessionSegments();
        } catch (e) {
          reportDbFailure("editSegmentText", "Couldn't edit segment", e);
        } finally {
          if (get().editingSegmentId === segmentId) {
            // Through the setter, not a bare set(): closing the guard is what
            // drains a refresh the guard skipped (B5).
            get().setEditingSegmentId(null);
          }
        }
      },

      deleteSegment: async (segmentId: string) => {
        try {
          await dbSoftDeleteSegment(segmentId);
          await get().refreshViewSessionSegments();
        } catch (e) {
          reportDbFailure("deleteSegment", "Couldn't delete segment", e);
        }
      },

      toggleSegmentHidden: async (segmentId: string) => {
        try {
          await dbToggleSegmentHidden(segmentId);
          await get().refreshViewSessionSegments();
        } catch (e) {
          reportDbFailure(
            "toggleSegmentHidden",
            "Couldn't change segment visibility",
            e,
          );
        }
      },

      toggleSegmentSelected: (segmentId, mode, orderedIds) => {
        const state = get();
        const existing = state.selectedSegmentIds;
        if (mode === "replace") {
          set({
            selectedSegmentIds: new Set([segmentId]),
            lastSelectedSegmentId: segmentId,
          });
          return;
        }
        if (mode === "toggle") {
          const next = new Set(existing);
          if (next.has(segmentId)) next.delete(segmentId);
          else next.add(segmentId);
          set({
            selectedSegmentIds: next,
            lastSelectedSegmentId: segmentId,
          });
          return;
        }
        // range: replace the selection with the inclusive range from the
        // anchor (the last bare/cmd-click pivot) to the clicked segment.
        // The anchor stays fixed across consecutive shift-clicks so the
        // user can grow OR shrink the range — Finder / Gmail / Linear
        // behavior. With no anchor yet (first shift-click after a clear),
        // fall through to a single-item selection and seed the anchor
        // there.
        const anchor = state.lastSelectedSegmentId;
        if (anchor === null) {
          set({
            selectedSegmentIds: new Set([segmentId]),
            lastSelectedSegmentId: segmentId,
          });
          return;
        }
        const a = orderedIds.indexOf(anchor);
        const b = orderedIds.indexOf(segmentId);
        if (a === -1 || b === -1) {
          // Stale anchor (e.g., the anchor segment was deleted) — restart.
          set({
            selectedSegmentIds: new Set([segmentId]),
            lastSelectedSegmentId: segmentId,
          });
          return;
        }
        const [lo, hi] = a < b ? [a, b] : [b, a];
        const next = new Set<string>();
        for (let i = lo; i <= hi; i++) next.add(orderedIds[i]);
        set({ selectedSegmentIds: next });
      },

      setSegmentSelection: (ids) => {
        set({
          selectedSegmentIds: ids,
          lastSelectedSegmentId: ids.size > 0 ? Array.from(ids).pop()! : null,
        });
      },

      clearSegmentSelection: () => {
        if (get().selectedSegmentIds.size === 0) return;
        set({
          selectedSegmentIds: new Set(),
          lastSelectedSegmentId: null,
        });
      },

      setSegmentAnchor: (id) => {
        if (get().lastSelectedSegmentId === id) return;
        set({ lastSelectedSegmentId: id });
      },

      deleteSegments: async (ids) => {
        if (ids.length === 0) return;
        try {
          await dbSoftDeleteSegments(ids);
          set({
            selectedSegmentIds: new Set(),
            lastSelectedSegmentId: null,
          });
          await get().refreshViewSessionSegments();
          await get().loadSessions();
        } catch (e) {
          reportDbFailure("deleteSegments", "Couldn't delete segments", e);
        }
      },

      setSegmentsHidden: async (ids, hidden) => {
        if (ids.length === 0) return;
        try {
          await dbSetSegmentsHidden(ids, hidden);
          await get().refreshViewSessionSegments();
        } catch (e) {
          reportDbFailure(
            "setSegmentsHidden",
            "Couldn't update segment visibility",
            e,
          );
        }
      },

      hideDuplicateLines: async (sessionId, ids, keep) => {
        try {
          // Kept lines first: if that fails, nothing has been hidden.
          await dbSetSegmentsHidden(keep, false);
          if (ids.length > 0) await dbHideDuplicateLines(sessionId, ids);
          await get().refreshViewSessionSegments();
          await get().loadSessions();
        } catch (e) {
          logDbFailure("hideDuplicateLines", e);
          throw e;
        }
      },

      dismissCopiedLines: (sessionId) => {
        const { settings } = get();
        if (settings.dismissedCopiedLines.includes(sessionId)) return;
        set({
          settings: {
            ...settings,
            dismissedCopiedLines: [...settings.dismissedCopiedLines, sessionId],
          },
        });
      },

      showDuplicateLines: async (sessionId, runs) => {
        try {
          await dbShowDuplicateLines(sessionId, runs);
          await get().refreshViewSessionSegments();
          await get().loadSessions();
        } catch (e) {
          reportDbFailure("showDuplicateLines", "Couldn't bring the lines back", e);
        }
      },

      setShowHiddenSegments: (show: boolean) => {
        set({ showHiddenSegments: show });
      },

      refreshViewSessionSegments: async () => {
        const { selectedSessionId } = get();
        if (!selectedSessionId) return;
        try {
          const segments = await getSessionSegments(selectedSessionId);
          // Re-read after the await: openSession may have switched the view to a
          // different session while this read was in flight. Mirror
          // refreshOpenViewSession's post-await recheck — committing A's segments
          // onto a view that is now B pairs a B header with an A transcript.
          const now = get();
          if (now.selectedSessionId !== selectedSessionId) return;
          // Edit-in-progress guard — mirror refreshOpenViewSession's
          // editingSegmentId skip. A concurrent transcript refresh (e.g. the
          // replace_in_transcript AI tool's post-run reload) must not replace
          // the segment array while the user has a segment open in the
          // contentEditable: the swap remounts the bubble and drops the
          // in-progress edit. Defer via pendingViewRefresh and let the drain
          // re-run this reload when the guard clears (B5). editSegmentText
          // holds editingSegmentId across its OWN reload too, so that reload
          // also defers here and is likewise recovered by the drain.
          if (now.editingSegmentId) {
            set({ pendingViewRefresh: true });
            return;
          }
          // When the selected session is the live one, NoteDetailView reads
          // from activeSessionSegments — refresh that array so context-menu
          // edits/deletes/hides take effect immediately during recording.
          if (selectedSessionId === now.activeSessionId) {
            set({ activeSessionSegments: segments });
          } else {
            set({ viewSessionSegments: segments });
          }
        } catch (e) {
          // Log-only by design: this runs after a successful write, so the row
          // IS updated and a second toast would be misleading. It still must
          // reach the file log — a silent failure here looks exactly like "the
          // edit did nothing" to the user.
          logDbFailure("refreshViewSessionSegments", e);
        }
      },

      // D4 live refresh (LIVE_SESSION_STATE.md Gap 2). Reload the OPEN session's row +
      // segments + audio parts when it is not the local active one, so a remote-live
      // follow-along fills as rows merge. Normative constraints:
      //   - Skip while a segment edit is in progress (editingSegmentId) so the reload
      //     cannot clobber an open/in-flight edit or drop an editSegmentText write.
      //     A skip is REMEMBERED (pendingViewRefresh) and drained when the guard
      //     clears — otherwise the batch is silently lost (B5).
      //   - Never bump noteRefreshCounter (that would re-run NoteEditor's content-reload
      //     effect and could discard an open note edit). Note content instead travels
      //     through `remoteNoteUpdate`, published only when the note-editing window is
      //     closed (A1c).
      //   - A vanished row means the session was deleted on another device: clear the
      //     open view exactly like the local delete path does, rather than leaving an
      //     editable ghost whose writes resurrect nothing (A2).
      refreshOpenViewSession: async () => {
        const {
          selectedSessionId,
          activeSessionId,
          editingSegmentId,
          noteEditingSessionId,
        } = get();
        if (!selectedSessionId || selectedSessionId === activeSessionId) return;
        if (editingSegmentId) {
          set({ pendingViewRefresh: true });
          return;
        }
        const noteWindowOpen = noteEditingSessionId === selectedSessionId;
        try {
          const [row, segs, parts, note] = await Promise.all([
            getSession(selectedSessionId),
            getSessionSegments(selectedSessionId),
            // B3: parts drive the player's timeline. Without this reload an
            // appended remote part never surfaces until the view is reopened.
            listSessionAudioParts(selectedSessionId),
            noteWindowOpen ? Promise.resolve(null) : getNote(selectedSessionId),
          ]);
          // Re-check nothing changed during the await (session switched, or an edit
          // opened) before committing the reload.
          const now = get();
          if (
            now.selectedSessionId !== selectedSessionId ||
            now.selectedSessionId === now.activeSessionId
          ) {
            return;
          }
          if (now.editingSegmentId) {
            set({ pendingViewRefresh: true });
            return;
          }
          if (!row) {
            // A2: mirror the local-delete clear (see deleteSession) — an open
            // note-detail view for a row that no longer exists still renders an
            // editable title/notes surface whose writes go nowhere.
            set({
              currentView: "note-list",
              selectedSessionId: null,
              viewSession: null,
              viewSessionSegments: [],
              viewSessionParts: [],
              remoteNoteUpdate: null,
              pendingViewRefresh: false,
            });
            toast.info("Session was deleted on another device");
            return;
          }
          set({
            // Identity-stable (C3): an unchanged row must not re-render the whole
            // note-detail surface on every batch.
            viewSession:
              now.viewSession && shallowEqualRow(now.viewSession, row)
                ? now.viewSession
                : row,
            viewSessionSegments: mergeRowsById(now.viewSessionSegments, segs),
            viewSessionParts: mergeRowsById(now.viewSessionParts, parts),
            pendingViewRefresh: false,
          });
          // A1c: publish the note row only when no local edit is in flight. The
          // window can have opened during the awaits above — re-check.
          if (noteWindowOpen || get().noteEditingSessionId === selectedSessionId) {
            set({ pendingViewRefresh: true });
            return;
          }
          const content = note?.content ?? "";
          const prev = get().remoteNoteUpdate;
          if (
            !prev ||
            prev.sessionId !== selectedSessionId ||
            prev.content !== content
          ) {
            set({
              remoteNoteUpdate: {
                sessionId: selectedSessionId,
                content,
                seq: (prev?.seq ?? 0) + 1,
              },
            });
          }
        } catch (e) {
          console.error("Failed to live-refresh open session:", e);
        }
      },

      // B5 catch-up. Called whenever an edit guard closes; no-op unless a refresh
      // was actually skipped and every guard is now clear.
      drainPendingViewRefresh: () => {
        const { pendingViewRefresh, editingSegmentId, noteEditingSessionId } =
          get();
        if (!pendingViewRefresh) return;
        if (editingSegmentId || noteEditingSessionId) return;
        set({ pendingViewRefresh: false });
        // Segment-only reloads (a transcript edit refresh) defer through the
        // same flag, so the drain must re-run BOTH. refreshOpenViewSession
        // early-returns for the active session and cannot restore its
        // segments — only refreshViewSessionSegments writes activeSessionSegments
        // — so run it too. For a non-active view both re-read the same rows and
        // converge; the extra read is the price of one flag covering both paths.
        void get().refreshViewSessionSegments();
        void get().refreshOpenViewSession();
      },

      // Note refresh. Records the session so a note write on a DIFFERENT session
      // can't make an unrelated open editor yield (session-scoping). The sync
      // path must NEVER call this (D4): sync note content travels via
      // `remoteNoteUpdate`, not this counter.
      incrementNoteRefresh: (sessionId: string) =>
        set((state) => ({
          noteRefreshCounter: state.noteRefreshCounter + 1,
          noteRefreshSessionId: sessionId,
        })),
      // Local session-meta write (e.g. AI `update_title`) signal. The sync path
      // must NEVER call this — it distinguishes a same-machine rename from a peer
      // edit in SessionHeader's title save (mirror the noteRefreshCounter/D4
      // discipline).
      incrementSessionMetaRefresh: (sessionId: string) =>
        set((state) => ({
          sessionMetaRefreshCounter: state.sessionMetaRefreshCounter + 1,
          sessionMetaRefreshSessionId: sessionId,
        })),

      // Audio playback
      setPlaybackTime: (time: number) => {
        if (get().playbackTime === time) return;
        set({ playbackTime: time });
      },
      setIsPlaying: (playing: boolean) => {
        if (get().isPlaying === playing) return;
        set({ isPlaying: playing });
      },

      // Dictation history
      loadDictationHistory: async () => {
        try {
          const history = await listDictationHistory();
          set({ dictationHistory: history });
        } catch (e) {
          console.error("Failed to load dictation history:", e);
        }
      },

      // One load at a time: a change that lands during one asks for one more.
      loadPersonalStats: oneAtATime(async () => {
        try {
          set({ personalStats: await getPersonalStats(), personalStatsError: null });
        } catch (e) {
          console.error("Failed to load stats:", e);
          set({ personalStatsError: e instanceof Error ? e.message : String(e) });
        }
      }),
      loadCallStats: oneAtATime(async () => {
        try {
          set({ callStats: await getCallStats(), callStatsError: null });
        } catch (e) {
          console.error("Failed to load call stats:", e);
          set({ callStatsError: e instanceof Error ? e.message : String(e) });
        }
      }),

      deleteDictationHistoryEntry: async (id: string) => {
        try {
          const entry = await getDictationHistoryEntry(id);
          if (entry?.wav_file_path) {
            // Delete by exact path so this matches the per-part trusted-dirs
            // model (handles WAV or MP3, treats NotFound as no-op). The
            // legacy session-glob deleter scanned the audio dir and could
            // miss parts that lived under a custom audio_save_location.
            // Awaited so a failure (file held by player, perms) is surfaced
            // before the DB row goes away — otherwise the path is gone and
            // we have no recovery handle.
            try {
              await deleteRecordings([{ owner_id: id, path: entry.wav_file_path }]);
            } catch (cleanupErr) {
              console.error(
                `Failed to delete dictation audio for ${id}:`,
                cleanupErr,
                entry.wav_file_path,
              );
              toast.error("Audio file was not deleted", {
                id: `dictation-audio-cleanup-${id}`,
              });
            }
          }
          await dbDeleteDictationHistoryEntry(id);
          set({ dictationHistory: get().dictationHistory.filter((h) => h.id !== id) });
        } catch (e) {
          reportDbFailure(
            "deleteDictationHistoryEntry",
            "Couldn't delete entry",
            e,
          );
        }
      },

      clearDictationHistory: async () => {
        try {
          // Batch every entry's stored part path into one deleteAudioFiles
          // call — same per-part trusted-dirs path as the single-entry
          // delete above; one Tauri call for the whole sweep. Awaited so a
          // failure surfaces before the DB rows are dropped (otherwise the
          // paths are gone and any orphans are silent).
          const files = get().dictationHistory.flatMap((e) =>
            e.wav_file_path ? [{ owner_id: e.id, path: e.wav_file_path }] : [],
          );
          if (files.length > 0) {
            try {
              await deleteRecordings(files);
            } catch (cleanupErr) {
              console.error("Failed to delete dictation audio batch:", cleanupErr, files);
              toast.error("Some dictation audio files were not deleted", {
                id: "dictation-audio-cleanup-batch",
              });
            }
          }
          await dbClearDictationHistory();
          set({ dictationHistory: [] });
        } catch (e) {
          reportDbFailure("clearDictationHistory", "Couldn't clear history", e);
        }
      },

      toggleSidebar: () => {
        set((state) => ({
          settings: {
            ...state.settings,
            sidebarCollapsed: !state.settings.sidebarCollapsed,
          },
        }));
      },

      completeFlow: (flowId: string) => {
        set((state) => ({
          settings: {
            ...state.settings,
            onboarding: {
              ...state.settings.onboarding,
              completedFlows: {
                ...state.settings.onboarding?.completedFlows,
                [flowId]: new Date().toISOString(),
              },
            },
          },
        }));
      },

      setUpdateAvailable: (update) => {
        const { updateDismissedVersion } = get();
        const dismissed =
          update && updateDismissedVersion === update.version
            ? updateDismissedVersion
            : null;
        set({ updateAvailable: update, updateDismissedVersion: dismissed });
      },
      dismissUpdate: () => {
        const { updateAvailable } = get();
        if (updateAvailable) {
          set({ updateDismissedVersion: updateAvailable.version });
        }
      },

      createManualNote: async (title?: string) => {
        // Snapshot the selection at entry. Creating a manual note SHOULD jump to
        // it — but only if the user hasn't navigated elsewhere while the create +
        // reads were in flight; otherwise we'd yank them off the row they chose.
        const selectedAtStart = get().selectedSessionId;
        try {
          const sessionId = crypto.randomUUID();
          await dbCreateManualSession(sessionId, title || "Untitled Note");
          trackManualNoteCreated();
          const sessions = await listSessions();
          const session = await getSession(sessionId);
          // The refreshed list is always safe to commit; the navigation is gated
          // on the selection being unchanged since entry (commit-after-nav).
          if (get().selectedSessionId !== selectedAtStart) {
            set({ sessions });
            return;
          }
          set({
            sessions,
            currentView: "note-detail",
            selectedSessionId: sessionId,
            viewSession: session,
            viewSessionSegments: [],
          });
        } catch (e) {
          reportDbFailure("createManualNote", "Couldn't create note", e);
        }
      },
    }),
    {
      name: "yapstack-settings",
      version: 39,
      partialize: (state) => ({
        settings: state.settings,
        // Non-secret sync handles only (server URL, enabled flag, cursor,
        // device fingerprint). Tokens + vault key never persist here.
        syncConfig: state.syncConfig,
      }),
      // Custom merge does two non-obvious things:
      // 1. Deep-merges `settings` so new fields in DEFAULT_SETTINGS backfill
      //    for users whose persisted state predates them — Zustand's default
      //    shallow merge would replace `settings` wholesale.
      // 2. Hosts legacy field renames so they run unconditionally on every
      //    rehydrate, robust to any prior persist-version arithmetic skew.
      merge: (persisted, current) => {
        const p =
          (persisted as {
            settings?: Record<string, unknown>;
            syncConfig?: Partial<SyncConfig>;
          }) ?? {};
        const persistedSettings = { ...(p.settings ?? {}) };

        // dictationDuckTarget (reduce-TO) → dictationDuckAmount (reduce-BY).
        // `new = 1 - old` preserves effective duck strength. Guard prevents
        // clobbering a value the user already edited under the new key.
        if (
          typeof persistedSettings.dictationDuckTarget === "number" &&
          persistedSettings.dictationDuckAmount === undefined
        ) {
          persistedSettings.dictationDuckAmount =
            1 - persistedSettings.dictationDuckTarget;
        }
        delete persistedSettings.dictationDuckTarget;

        return {
          ...current,
          settings: {
            ...current.settings,
            ...(persistedSettings as Partial<Settings>),
          },
          // Backfill new SyncConfig fields for pre-sync persisted state.
          syncConfig: {
            ...current.syncConfig,
            ...(p.syncConfig ?? {}),
          },
        };
      },
      // Push the persisted analytics choice into the emit gate the moment settings
      // are back. Storage is the default (synchronous) localStorage, so this runs
      // during store creation at import time — long before `useAutoSetup` can fire
      // `app_launched`, which is the earliest event in the app. No `analyticsEnabled`
      // key in persisted state (upgrade from before the toggle) deep-merges to the
      // default `true`, i.e. behavior is unchanged for existing users.
      onRehydrateStorage: () => (state) => {
        setAnalyticsEnabled(state?.settings.analyticsEnabled ?? true);
      },
      migrate: (persisted: unknown, version: number) => {
        const state = persisted as { settings?: Record<string, unknown> };
        if (version < 1 && state.settings) {
          // Merge graceSeconds → backfillSeconds, drop captureHistorySeconds
          const old = state.settings as Record<string, unknown>;
          if (old.backfillSeconds === undefined) {
            old.backfillSeconds =
              (old.graceSeconds as number | undefined) ?? 30;
          }
          delete old.graceSeconds;
          delete old.captureHistorySeconds;
        }
        if (version < 2 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.silenceDurationMs === undefined) {
            old.silenceDurationMs = 800;
          }
          if (old.maxChunkSeconds === undefined) {
            old.maxChunkSeconds = 30;
          }
        }
        if (version < 3 && state.settings) {
          // v2 shipped with aggressive defaults that hurt quality — reset to proven values
          const old = state.settings as Record<string, unknown>;
          if (old.silenceDurationMs === 500) {
            old.silenceDurationMs = 800;
          }
          if (old.maxChunkSeconds === 15) {
            old.maxChunkSeconds = 30;
          }
        }
        if (version < 4 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.promptContextChars === undefined) {
            old.promptContextChars = 350;
          }
        }
        if (version < 5 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.theme === undefined) {
            old.theme = defaultSettings.theme;
          }
        }
        if (version < 6 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.sidebarCollapsed === undefined) {
            old.sidebarCollapsed = defaultSettings.sidebarCollapsed;
          }
        }
        if (version < 7 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.bufferMaxSeconds === undefined) {
            old.bufferMaxSeconds = 300;
          }
          delete old.backfillSeconds;
        }
        // (v8 originally backfilled state.settings.ai with DEFAULT_AI_SETTINGS.
        // After the Connection/Profile refactor the legacy `ai` field is no
        // longer read; v25 below populates `aiConfig` from whatever `ai`
        // value exists, falling back to an empty config when absent.
        // Pre-v8 users therefore start the new AI flow empty, which is the
        // greenfield default — they were on a years-old persisted state.)
        if (version < 9 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.shortcutBindings === undefined) {
            old.shortcutBindings = {};
          }
        }
        if (version < 10 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.audioSaveLocation === undefined) {
            old.audioSaveLocation = null;
          }
        }
        if (version < 11 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.dictation === undefined) {
            old.dictation = DEFAULT_DICTATION_SETTINGS;
          }
        }
        if (version < 12 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          const dict = old.dictation as { slots?: Array<Record<string, unknown>> } | undefined;
          if (dict?.slots) {
            for (const slot of dict.slots) {
              if (slot.outputAction === undefined) {
                slot.outputAction = "paste";
              }
            }
          }
        }
        if (version < 14 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.selectedModelSize === "Base") {
            old.selectedModelSize = "Small";
          }
          if (old.captureSource === "MicOnly") {
            old.captureSource = "Mixed";
          }
        }
        if (version < 15 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.promptDecaySilenceSeconds === undefined) {
            old.promptDecaySilenceSeconds = 5;
          }
        }
        if (version < 16 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          const dict = old.dictation as { activationMode?: string } | undefined;
          if (dict && dict.activationMode === undefined) {
            dict.activationMode = "hold";
          }
        }
        if (version < 17 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          // Existing users have already configured the app — skip onboarding
          old.onboardingCompleted = true;
        }
        if (version < 18 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          old.onboarding = {
            completedFlows: old.onboardingCompleted
              ? { initial: new Date().toISOString() }
              : {},
          };
          delete old.onboardingCompleted;
        }
        if (version < 19 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          const dict = old.dictation as { slots?: Array<Record<string, unknown>> } | undefined;
          if (dict?.slots) {
            const slot1 = dict.slots.find((s) => s.id === "1");
            if (slot1 && slot1.defaultBinding === undefined) {
              slot1.defaultBinding = "Control+Shift+Space";
            }
          }
        }
        if (version < 20 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          // Replace name-based selectedMicDevice with ID-based selectedMicDeviceId.
          // Reset to null (system default) — user re-picks once on upgrade.
          delete old.selectedMicDevice;
          old.selectedMicDeviceId = null;
        }
        if (version < 21 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.audioExportFormat === undefined) old.audioExportFormat = "mp3";
          if (old.mp3Bitrate === undefined) old.mp3Bitrate = 64;
        }
        if (version < 22 && state.settings) {
          // Engines become first-class peers. Default existing users to
          // Whisper so behavior is unchanged on upgrade; the cascading
          // settings UI lets them switch.
          const old = state.settings as Record<string, unknown>;
          if (old.selectedEngine === undefined) old.selectedEngine = "Whisper";
          if (old.selectedParakeetVariant === undefined)
            old.selectedParakeetVariant = "TdtV3";
          if (old.diarizationEnabled === undefined)
            old.diarizationEnabled = false;
          if (old.speakerNames === undefined) old.speakerNames = {};
        }
        if (version < 23 && state.settings) {
          // Force-disable diarization on upgrade. Sortformer's chunk-local
          // speaker IDs cause the same person to flip across speaker
          // numbers across chunk boundaries. We're keeping the IPC + DB +
          // sidecar plumbing intact so re-enable is one line away once
          // session-stable IDs land, but no user should be running with
          // the broken behavior in the meantime.
          const old = state.settings as Record<string, unknown>;
          old.diarizationEnabled = false;
        }
        if (version < 24 && state.settings) {
          const old = state.settings as Record<string, unknown>;
          if (old.dictationDuckEnabled === undefined)
            old.dictationDuckEnabled = false;
          if (old.dictationDuckTarget === undefined)
            old.dictationDuckTarget = 0.2;
        }
        if (version < 25 && state.settings) {
          // AI Connection/Profile migration. Transforms the legacy
          // single-active-provider AISettings into the new multi-Connection
          // AIConfig + per-feature Assignments shape. Per locked design
          // decision #6, only the active provider becomes a Profile; other
          // configured providers migrate as Connections so their keys aren't
          // lost. Per decision #12, dictation slots with aiEnabled=true point
          // at the active Profile; aiEnabled=false slots get profileId=null.
          //
          // Additive only — legacy `ai` and `aiEnabled` fields stay in place
          // until Commit 11 finishes the consumer migration.
          //
          // The original legacy `ai` object is left in place untouched (it is
          // the safety net for any future re-migration); we deliberately do
          // NOT write a second `_legacyAi` copy — that only duplicated the
          // plaintext API keys into an extra persisted blob nothing reads.
          const old = state.settings as Record<string, unknown>;
          const legacy = old.ai as LegacyAISettings | undefined;
          const dict = old.dictation as
            | { slots?: LegacyDictationSlot[] }
            | undefined;
          if (legacy && dict?.slots) {
            const { config, slotProfileIds } = migrateLegacyAISettings(
              legacy,
              dict.slots,
            );
            old.aiConfig = config;
            // Add `profileId` while leaving the legacy `aiEnabled` field intact.
            dict.slots = dict.slots.map((s, i) => ({
              ...s,
              profileId: slotProfileIds[i] ?? null,
            }));
          } else if (!old.aiConfig) {
            old.aiConfig = structuredClone(EMPTY_PROFILE_ERA_AI_CONFIG);
          }
        }
        if (version < 26 && state.settings) {
          // Live insights are a brand-new feature — seed with the empty default
          // for any existing user. Additive, no field renames.
          const old = state.settings as Record<string, unknown>;
          if (old.insights === undefined) {
            // Clone — assigning the module-level constant by reference would
            // share its `slots: []` array with a live persisted-state object,
            // so any future in-place mutation would corrupt the default.
            old.insights = structuredClone(DEFAULT_INSIGHTS_SETTINGS);
          }
        }
        if (version < 27 && state.settings) {
          // Insights rename: `activeInsightId` (persisted, mid-session edits
          // leaked into defaults) → `defaultInsightId` (persisted, drives
          // session-start only). The mid-session "what's running right now"
          // role is now a runtime-only field (`currentInsightId`) initialized
          // from `defaultInsightId` at session start.
          const insights = (state.settings as Record<string, unknown>)
            .insights as Record<string, unknown> | undefined;
          if (insights && "activeInsightId" in insights) {
            insights.defaultInsightId = insights.activeInsightId;
            delete insights.activeInsightId;
          }
        }
        if (version < 28 && state.settings) {
          // Insight cadence: per-slot `heartbeatSeconds` (fixed interval) →
          // `trigger` (preset + W/P/F/M). Map the old interval to a behavior-
          // preserving Custom tuple: threshold/settle off, floor == ceiling ==
          // the old heartbeat, i.e. "fire every N seconds if new content".
          const insights = (state.settings as Record<string, unknown>)
            .insights as { slots?: Array<Record<string, unknown>> } | undefined;
          if (insights?.slots) {
            for (const slot of insights.slots) {
              if (slot.trigger === undefined) {
                const hb =
                  typeof slot.heartbeatSeconds === "number"
                    ? slot.heartbeatSeconds
                    : 30;
                slot.trigger = {
                  preset: "custom",
                  thresholdWords: 0,
                  settleSeconds: 0,
                  minIntervalSeconds: hb,
                  maxWaitSeconds: hb,
                };
                delete slot.heartbeatSeconds;
              }
            }
          }
        }
        if (version < 29 && state.settings) {
          // Cadence presets renamed from content archetypes to tempo tiers
          // (summary/jargon/topic → relaxed/responsive/balanced), and a `type`
          // field was added (what the Insight extracts). Remap old preset names
          // and default existing freeform Insights to type "custom".
          const insights = (state.settings as Record<string, unknown>)
            .insights as { slots?: Array<Record<string, unknown>> } | undefined;
          const presetRemap: Record<string, string> = {
            summary: "relaxed",
            jargon: "responsive",
            topic: "balanced",
          };
          if (insights?.slots) {
            for (const slot of insights.slots) {
              const trigger = slot.trigger as
                | Record<string, unknown>
                | undefined;
              if (trigger && typeof trigger.preset === "string") {
                const mapped = presetRemap[trigger.preset];
                if (mapped) trigger.preset = mapped;
              }
              if (slot.type === undefined) slot.type = "custom";
            }
          }
        }
        if (version < 30 && state.settings) {
          // Dropped the per-Insight `enabled` flag — an Insight only runs when
          // it's the Current Insight, so the boolean was redundant. Remove the
          // vestigial key from persisted slots.
          const insights = (state.settings as Record<string, unknown>)
            .insights as { slots?: Array<Record<string, unknown>> } | undefined;
          if (insights?.slots) {
            for (const slot of insights.slots) {
              delete slot.enabled;
            }
          }
        }
        if (version < 31 && state.settings) {
          // Remove the redundant `_legacyAi` snapshot an earlier build of the
          // AI refactor wrote at v25 (a duplicate of the legacy `ai` object,
          // including plaintext keys, that nothing ever read). The original
          // legacy `ai` field stays as the re-migration safety net. Without
          // this, DBs that ran that build keep re-persisting the duplicate.
          delete (state.settings as Record<string, unknown>)._legacyAi;
        }
        if (version < 33 && state.settings) {
          // Whisper (ADR 0005) and the fp32 Parakeet variant are gone.
          const old = state.settings as Record<string, unknown>;
          if (old.selectedEngine !== "Parakeet") old.selectedEngine = "Parakeet";
          if (old.selectedParakeetVariant === "TdtV3")
            old.selectedParakeetVariant = "TdtV3Int8";
        }
        if (version < 34 && state.settings) {
          // Every earlier build asked for Screen Recording on each launch, so
          // an upgrading Mac user has been asked already.
          (state.settings as Record<string, unknown>).screenCapturePermissionRequested = true;
        }
        const alreadyProviders =
          state.settings !== undefined &&
          Array.isArray(
            (state.settings as { aiConfig?: { providers?: unknown } }).aiConfig?.providers,
          );
        if (version < 35 && state.settings && !alreadyProviders) {
          // Providers and portable model references replace Connections,
          // Profiles and Assignments (ADR 0012). Slots with no Profile become
          // AI off; Insights with no Profile follow the default. Skipped when
          // the state already has providers: a persist version left below 35
          // by a bad merge must not re-run this on migrated state.
          const old = state.settings as Record<string, unknown>;
          const dict = old.dictation as
            | { slots?: Array<Record<string, unknown>> }
            | undefined;
          const insights = old.insights as
            | { slots?: Array<Record<string, unknown>> }
            | undefined;
          const slots = dict?.slots ?? [];
          const insightSlots = insights?.slots ?? [];
          const profileIdOf = (s: Record<string, unknown>) =>
            typeof s.profileId === "string" ? s.profileId : null;
          const migrated = migrateProfilesToModelRefs(
            (old.aiConfig as ProfileEraAIConfig | undefined) ??
              EMPTY_PROFILE_ERA_AI_CONFIG,
            slots.map(profileIdOf),
            insightSlots.map(profileIdOf),
          );
          old.aiConfig = migrated.config;
          // Copies, not in-place edits: an earlier step may have seeded these
          // slots from the module-level defaults by reference.
          if (dict?.slots) {
            dict.slots = slots.map(({ profileId: _, ...s }, i) => ({
              ...s,
              model: migrated.slotChoices[i],
            }));
          }
          if (insights?.slots) {
            insights.slots = insightSlots.map(({ profileId: _, ...s }, i) => ({
              ...s,
              model: migrated.insightChoices[i],
            }));
          }
          if (Object.keys(migrated.chatOverrideRefs).length > 0) {
            old.chatOverrideBackfill = migrated.chatOverrideRefs;
          }
        }
        if (version < 36 && state.settings) {
          // Dictation styles (docs/DICTATION_STYLES.md). Every existing slot
          // becomes Verbatim, which keeps today's output; new installs start
          // on Standard from the defaults.
          const dict = state.settings.dictation as
            | { slots?: Array<Record<string, unknown>> }
            | undefined;
          if (dict?.slots) {
            dict.slots = dict.slots.map((slot) => ({ ...slot, style: "verbatim" }));
          }
        }
        if (version < 37 && state.settings) {
          // The floating recording indicator is gone: the notch, menu-bar
          // pill or taskbar pill is the one recording indicator, always on.
          delete (state.settings as Record<string, unknown>).showRecordingIndicator;
        }
        if (version < 38 && state.settings) {
          // The built-in slots shipped "Control+Shift+…" defaults, but global
          // shortcut registration folded Control into CommandOrControl, so on
          // macOS they fired on ⌘. Registration now keeps ⌃ distinct; store
          // the defaults as the ⌘ (Ctrl elsewhere) shortcut they always were.
          // Overrides in shortcutBindings were always recorded as
          // CommandOrControl and stay as they are.
          const dict = state.settings.dictation as
            | { slots?: Array<Record<string, unknown>> }
            | undefined;
          if (dict?.slots) {
            dict.slots = dict.slots.map((slot) =>
              typeof slot.defaultBinding === "string" && slot.defaultBinding.startsWith("Control+")
                ? { ...slot, defaultBinding: `CommandOrControl+${slot.defaultBinding.slice("Control+".length)}` }
                : slot,
            );
          }
        }
        if (version < 39 && state.settings) {
          // The Engineer prompt's rule 11 and some rule 7 examples led the model
          // to add guessed terms as the speaker's words. Built-in Engineer
          // slots still holding the old text get the new prompt; any edited
          // prompt stays as the user wrote it.
          const dict = state.settings.dictation as
            | { slots?: Array<Record<string, unknown>> }
            | undefined;
          if (dict?.slots) {
            dict.slots = dict.slots.map((slot) =>
              slot.id === "3" && slot.prompt === ENGINEER_PROMPT_UNTIL_V38
                ? { ...slot, prompt: ENGINEER_PROMPT }
                : slot,
            );
          }
        }
        return state as unknown as { settings: Settings };
      },
    },
  ),
);
}

// Pin the store into import.meta.hot.data so Vite HMR preserves runtime state
// (enginePhase, captureStatus, active session, etc.) across module reloads.
// Without this, every HMR tick resets enginePhase to "idle" until autoSetup's
// backend probe completes, causing dictation and other engine-gated features
// to flicker. See the HMR rehydration research notes for context.
const HMR_STORE_KEY = "__yapstack_app_store__";
type HmrStore = ReturnType<typeof createAppStore>;

function getOrCreateAppStore(): HmrStore {
  // In vitest, import.meta.hot exists but .data may be undefined. Fall back
  // to a fresh store in that case — HMR-persistence is a dev-server concern
  // that doesn't apply to test isolation.
  const hot = import.meta.hot?.data as
    | Record<string, HmrStore>
    | undefined;
  if (!hot) return createAppStore();
  if (!hot[HMR_STORE_KEY]) {
    hot[HMR_STORE_KEY] = createAppStore();
  }
  return hot[HMR_STORE_KEY];
}

export const useAppStore = getOrCreateAppStore();

// Auto-subscribe to backend `sync://applied` events at module load so pulled peer changes
// refresh the UI without an app restart (R6 item 2). Guarded to a real Tauri window so unit
// tests (jsdom, no `__TAURI_INTERNALS__`) don't register a live listener; those exercise
// `startSyncAppliedRefresh` directly with a mocked event API. Best-effort: a failure here
// must never break app boot.
if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
  void useAppStore.getState().startSyncAppliedRefresh();
}
