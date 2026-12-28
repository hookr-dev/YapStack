import { listen, emit, emitTo } from "@tauri-apps/api/event";
import type {
  AgentConnections,
  AgentRequest,
  AudioDeviceInfoDto,
  CaptureStatusDto,
  BufferStatusDto,
  EngineKindDto,
  LiveSourceKind,
  LiveTranscriptionStatus,
  PresenceActionKind,
  ShellPresence,
} from "@/lib/tauri";
import type { LiveSegmentEvent } from "@/lib/tauri";

// --- Payload types for events not covered by specta-generated DTOs ---

export type ModelDownloadProgress = {
  percent: number;
  size: string;
};

export type SessionPartReadyEvent = {
  session_id: string;
  part_index: number;
  file_path: string;
  format: "wav" | "mp3";
  duration_seconds: number;
  sample_rate: number;
};

export type SessionWavErrorEvent = {
  session_id: string;
  message: string;
};

export type SessionWavWarningEvent = {
  session_id: string;
  message: string;
};

export type LiveTranscriptionWarningEvent = {
  message: string;
  source_kind: LiveSourceKind;
  session_id: string | null;
};

export type StreamHealthEvent = {
  source: "Mic" | "System";
  /**
   * `fell_back`: at capture start the chosen mic couldn't be opened, so the
   * system default is recording instead. `message` names both.
   */
  status: "restarted" | "restart_failed" | "restart_abandoned" | "fell_back";
  message: string;
  /**
   * Human-readable name of the device the Stream is bound to after the
   * event. Set on successful auto-failover so the UI can render
   * "Switched to {name}" toasts. `null` for failures or when the underlying
   * capture didn't report a device name.
   */
  bound_device_name?: string | null;
};

/**
 * Emitted by the device broker whenever the device list changes or any
 * system default flips. Payload is the freshly enumerated device list
 * — input devices first, then output, with `is_default` flags
 * recomputed against the current OS state. Subscribers should replace
 * their cached device list and reconcile the user's persisted
 * selection if the chosen device is no longer present.
 */
export type DevicesChangedEvent = AudioDeviceInfoDto[];

/**
 * Emitted right after a transcription client successfully initializes,
 * carrying the resolved acceleration provider and model directory the
 * sidecar actually loaded. Lets the FE display "Parakeet · WebGPU"
 * keyed to ground truth instead of FE-side state. Defined manually
 * because specta only generates types reachable from a registered
 * command's args/return — event-only payloads have to be declared
 * here.
 */
export type TranscriptionEngineLoadedEvent = {
  engine: EngineKindDto;
  accel: string | null;
  model_dir: string | null;
  /** Why the attempted accelerator failed to load, when `accel` is a CPU
   *  fallback. Optional: older hosts don't send it. */
  accel_fallback?: string | null;
  /** `accel` is a GPU EP that leaves part of the model's heavy ops on the
   *  CPU. Optional: older hosts don't send it. */
  accel_partial?: boolean;
};

/**
 * Per-chunk transcription pressure telemetry. Fires after every transcribe
 * attempt (success or failure). RTFx < 1 means the pipeline is slower than
 * real time; sustained low RTFx + rising lag is the failure mode that Stage 1
 * exists to surface.
 */
export type LiveTranscriptionPressureEvent = {
  source: "Mic" | "System";
  chunk_index: number;
  chunk_audio_seconds: number;
  wall_ms: number;
  /** Null when the transcribe call failed or wall_ms was 0. */
  rtfx: number | null;
  engine: "Parakeet";
  /** Priority tier the scheduler ran this chunk at. Distinguishes live
   *  throughput from backfill drain rate in pressure telemetry. */
  origin: "live" | "backfill" | "final_flush";
  /** Null when the chunk did not produce a successful transcription. */
  lag_seconds: number | null;
  /** Source-local preserved audio backlog after this live chunk dispatch. */
  drain_backlog_seconds: number;
  /** Resolved accelerator (e.g. "webgpu", "cpu")
   *  captured at session start. Null if the sidecar didn't report one. */
  accel: string | null;
  /** Variant directory name (e.g. "parakeet-tdt-v3-int8"). Null when the
   *  sidecar didn't report a model_dir. */
  variant: string | null;
};

/** What the dictation pill shows, on a display without a notch. A delivered
 *  dictation closes the pill and tells its outcome on the ambient surface
 *  instead ({@link DeliveryFlash}). */
export type BubbleState =
  | "recording" | "transcribing" | "processing"
  | "no-speech" | "no-input" | "error" | "cancelled";

/** Payload for {@link EVENTS.AUDIO_LEVEL}: one source's smoothed level
 *  (0..1), 15 times a second while capture runs and a level-drawing surface
 *  is on screen. `seq` counts up per source. */
export type AudioLevelEvent = {
  source: "mic" | "system";
  level: number;
  seq: number;
};

/** Whether any display still has a notch, after displays changed. */
export type ScreensChanged = { notch: boolean };

export type DictationStateEvent = {
  state: BubbleState;
  slotName?: string;
  /** The slot's shortcut, display-formatted, for "try again" hints. */
  shortcut?: { keys: string; hold: boolean };
  /** Why the AI rewrite failed, when it did and the pill stays up anyway
   *  (a failed paste), so the reason isn't lost. */
  reason?: string;
  /** The dictation failed as a whole, and its audio was saved and kept. */
  audioKept?: boolean;
};

/** Where a dictation shown in the notch is; `idle` ends it. Its outcome
 *  arrives as a flash ({@link DeliveryFlash}, {@link DictationIssueFlash}). */
export type DictationPhase = "recording" | "transcribing" | "processing" | "idle";

/** Payload for {@link EVENTS.AMBIENT_DICTATION}. */
export type AmbientDictationEvent = {
  state: DictationPhase;
  slotName?: string;
};

// --- Centralized window label constants ---

export const WINDOWS = {
  MAIN: "main",
  DICTATION: "dictation",
  INSIGHT: "insight",
  TRAY_PANEL: "tray-panel",
  AMBIENT: "ambient",
} as const;

// --- Centralized event name constants ---

export const EVENTS = {
  // Capture
  CAPTURE_STATUS: "capture-status",
  BUFFER_INFO: "buffer-info",
  AUDIO_LEVEL: "audio-level",

  // Live transcription
  LIVE_TRANSCRIPTION_SEGMENT: "live-transcription-segment",
  LIVE_TRANSCRIPTION_STATUS: "live-transcription-status",
  LIVE_TRANSCRIPTION_WARNING: "live-transcription-warning",
  LIVE_TRANSCRIPTION_PRESSURE: "live-transcription-pressure",
  TRANSCRIPTION_ENGINE_LOADED: "transcription-engine-loaded",
  TRANSCRIPTION_ENGINE_DROPPED: "transcription-engine-dropped",
  BACKFILL_COMPLETE: "backfill-complete",
  SESSION_PART_READY: "session-part-ready",
  SESSION_WAV_ERROR: "session-wav-error",
  SESSION_WAV_WARNING: "session-wav-warning",
  STREAM_HEALTH: "stream-health",
  DEVICES_CHANGED: "devices-changed",

  // Presence (Rust-derived; see commands/presence.rs)
  SHELL_PRESENCE: "shell-presence",

  // Local agent access (agents/monitor.rs)
  AGENT_CONNECTIONS: "agent-connections",
  AGENT_REQUESTS: "agent-requests",

  // Model
  MODEL_DOWNLOAD_PROGRESS: "model-download-progress",

  // Tray
  TRAY_NEW_SESSION: "tray:new-session",
  TRAY_NEW_SESSION_ALL: "tray:new-session-all",
  TRAY_STOP_SESSION: "tray:stop-session",

  // Tray panel. Rust emits opened/closed; main answers with snapshots and
  // handles the panel's requests.
  TRAY_PANEL_OPENED: "tray-panel:opened",
  TRAY_PANEL_CLOSED: "tray-panel:closed",
  TRAY_PANEL_SNAPSHOT: "tray-panel:snapshot",
  TRAY_PANEL_SET_HIDE_TEXT: "tray-panel:set-hide-text",

  // Requests any shell window (tray panel, ambient) sends to main.
  SHELL_OPEN_MAIN: "shell:open-main",
  SHELL_RUN: "shell:run",

  // Ambient notch or pill. Rust reports hover and the pointer
  // settling on another display; main pushes snapshots and flashes, and
  // answers the window's snapshot request when it loads.
  AMBIENT_HOVER: "ambient:hover",
  AMBIENT_DISPLAY_CHANGED: "ambient:display-changed",
  AMBIENT_SNAPSHOT: "ambient:snapshot",
  AMBIENT_REQUEST_SNAPSHOT: "ambient:request-snapshot",
  AMBIENT_FLASH: "ambient:flash",
  /** Main → ambient: where a dictation shown in the notch is. */
  AMBIENT_DICTATION: "ambient:dictation",

  /** Rust → every window: an overlay panel was shown or hidden. */
  OVERLAY_PANEL_VISIBILITY: "overlay-panel:visibility",
  /** Rust → every window, macOS only: a display was added, removed or
   *  rearranged. */
  SCREENS_CHANGED: "screens:changed",

  // Quit guard. Rust asks main to confirm a quit that would cut off a
  // recording; main answers once the user confirms.
  APP_CONFIRM_QUIT: "app:confirm-quit",
  APP_QUIT_CONFIRMED: "app:quit-confirmed",

  // Dictation
  DICTATION_STATE: "dictation:state",
  /** Any window → main: open the settings for the AI provider a dictation
   *  rewrite failed on. */
  DICTATION_OPEN_AI_SETTINGS: "dictation:open-ai-settings",

  // Live insights. Main owns the state and pushes it to the torn-off card
  // (and, docked, to the ambient surface inside its snapshot); the surfaces
  // send back the user's picks.
  INSIGHT_STATE: "insight:state",
  /** Card → main: send the current state, as the card just loaded. */
  INSIGHT_REQUEST_STATE: "insight:request-state",
  INSIGHT_HIDE_REQUEST: "insight:hide-request",
  INSIGHT_CHANGE_ACTIVE: "insight:change-active",
  /** Surface → main: dock the insight in the ambient surface, or tear it
   *  off into its own card. */
  INSIGHT_PLACE: "insight:place",
} as const;

/** Where live insights show: hung from the ambient surface, or in a card of
 *  their own the user tore off. */
export type InsightPlacement = "docked" | "torn";

/** Payload for {@link EVENTS.INSIGHT_STATE}: the Current Insight's runtime
 *  state, projected by the main window for surfaces that don't load the
 *  store. */
export interface InsightStateEvent {
  insightName: string;
  status: "idle" | "running" | "error";
  content: string | null;
  /** `content` as sanitized HTML, rendered in main so the surfaces don't
   *  load the Markdown pipeline. */
  html: string | null;
  generatedAt: string | null;
  error: string | null;
  /** Current Insight id (or `null` when no insight is running). Reflects
   *  the runtime `currentInsightId` from the main window's store; the
   *  in-header picker marks it. */
  currentInsightId: string | null;
  /** Every Insight slot, for the in-header picker. */
  slots: { id: string; name: string }[];
  /** Draw the result as neutral bars (the Hide text setting). */
  hideText: boolean;
}

/** One row in the tray panel, projected by the main window from its loaded
 *  history. `text` is the full dictation (Copy needs it) or the session
 *  title; the panel clamps it. `meta` is display-ready. */
export interface TrayPanelItem {
  kind: "dictation" | "session";
  id: string;
  text: string;
  at: number;
  meta: string | null;
}

/** Payload for {@link EVENTS.TRAY_PANEL_SNAPSHOT}: everything the panel shows
 *  that isn't presence, which it reads from Rust directly. */
export interface TrayPanelSnapshot {
  theme: "light" | "dark" | "system";
  hideText: boolean;
  canRecord: boolean;
  session: {
    id: string;
    title: string;
    startedAt: number | null;
    saving: boolean;
  } | null;
  latest: TrayPanelItem | null;
  recent: TrayPanelItem[];
  /** The update pill, or null when no update is ready. `queued` once the
   *  user chose to update after the recording. */
  update: { label: string; queued: boolean } | null;
  /** Why the last "Turn on Rewind" failed, or null. */
  rewindError: string | null;
}

export type TrayPanelDestination = "app" | "settings" | { session: string };

/** Work the panel hands to main: its own "Turn on Rewind" and update pill,
 *  or the action a needs-you presence offers. */
export type TrayPanelAction = "start_rewind" | "install_update" | PresenceActionKind;

/** Payload for {@link EVENTS.AMBIENT_SNAPSHOT}: what the ambient surface
 *  needs from the store. `session` is the recording in progress, null once
 *  it is stopping. */
export interface AmbientSnapshot {
  session: { title: string; startedAt: number | null } | null;
  /** Live insights docked in the surface, or null while they are off or
   *  torn off. */
  insight: InsightStateEvent | null;
}

/** Payload for {@link EVENTS.AMBIENT_FLASH}: something that just happened,
 *  shown on the ambient surface for a moment. */
export type AmbientFlash =
  | { kind: "saved"; title: string; seconds: number }
  | DeliveryFlash
  | DictationIssueFlash
  | { kind: "update" };

/** Where a dictation's text went. */
export type Delivery = "pasted" | "copied" | "note-created";

/** A dictation was delivered. `reason`: why its AI rewrite failed, so the
 *  words went out as spoken; null when the rewrite ran or wasn't asked for. */
export interface DeliveryFlash {
  kind: "delivered";
  delivery: Delivery;
  reason: string | null;
}

/** A dictation shown in the notch heard nothing or failed. `no-input` comes
 *  mid-recording, which carries on; the others end the dictation. `retry` is
 *  the slot's shortcut, display-formatted, for the "try again" hint. */
export interface DictationIssueFlash {
  kind: "dictation-issue";
  issue: "no-input" | "no-speech" | "error";
  retry: { keys: string; hold: boolean } | null;
  /** Why the AI rewrite failed, when the paste then failed too. */
  reason?: string;
  /** The dictation failed as a whole, and its audio was saved and kept. */
  audioKept?: boolean;
}

export interface OverlayPanelVisibility {
  label: string;
  visible: boolean;
}

/** Payload for {@link EVENTS.INSIGHT_CHANGE_ACTIVE}: the user picked another
 *  Insight in a surface's header. Main writes it to the runtime Current
 *  Insight only. */
export interface InsightChangeActiveEvent {
  insightId: string | null;
}

// --- Type-safe event payload map ---

type EventPayloadMap = {
  [EVENTS.CAPTURE_STATUS]: CaptureStatusDto;
  [EVENTS.BUFFER_INFO]: BufferStatusDto;
  [EVENTS.AUDIO_LEVEL]: AudioLevelEvent;
  [EVENTS.LIVE_TRANSCRIPTION_SEGMENT]: LiveSegmentEvent;
  [EVENTS.LIVE_TRANSCRIPTION_STATUS]: LiveTranscriptionStatus;
  [EVENTS.LIVE_TRANSCRIPTION_WARNING]: LiveTranscriptionWarningEvent;
  [EVENTS.LIVE_TRANSCRIPTION_PRESSURE]: LiveTranscriptionPressureEvent;
  [EVENTS.TRANSCRIPTION_ENGINE_LOADED]: TranscriptionEngineLoadedEvent;
  [EVENTS.TRANSCRIPTION_ENGINE_DROPPED]: void;
  [EVENTS.BACKFILL_COMPLETE]: void;
  [EVENTS.SESSION_PART_READY]: SessionPartReadyEvent;
  [EVENTS.SESSION_WAV_ERROR]: SessionWavErrorEvent;
  [EVENTS.SESSION_WAV_WARNING]: SessionWavWarningEvent;
  [EVENTS.STREAM_HEALTH]: StreamHealthEvent;
  [EVENTS.DEVICES_CHANGED]: DevicesChangedEvent;
  [EVENTS.SHELL_PRESENCE]: ShellPresence;
  [EVENTS.AGENT_CONNECTIONS]: AgentConnections;
  /** The requests logged since the last event, oldest first. */
  [EVENTS.AGENT_REQUESTS]: AgentRequest[];
  [EVENTS.MODEL_DOWNLOAD_PROGRESS]: ModelDownloadProgress;
  [EVENTS.TRAY_NEW_SESSION]: number;
  [EVENTS.TRAY_NEW_SESSION_ALL]: void;
  [EVENTS.TRAY_STOP_SESSION]: void;
  [EVENTS.TRAY_PANEL_OPENED]: void;
  [EVENTS.TRAY_PANEL_CLOSED]: void;
  [EVENTS.TRAY_PANEL_SNAPSHOT]: TrayPanelSnapshot;
  [EVENTS.SHELL_OPEN_MAIN]: TrayPanelDestination;
  [EVENTS.SHELL_RUN]: TrayPanelAction;
  [EVENTS.TRAY_PANEL_SET_HIDE_TEXT]: boolean;
  [EVENTS.AMBIENT_HOVER]: boolean;
  [EVENTS.AMBIENT_DISPLAY_CHANGED]: void;
  [EVENTS.AMBIENT_SNAPSHOT]: AmbientSnapshot;
  [EVENTS.AMBIENT_REQUEST_SNAPSHOT]: void;
  [EVENTS.AMBIENT_FLASH]: AmbientFlash;
  [EVENTS.AMBIENT_DICTATION]: AmbientDictationEvent;
  [EVENTS.DICTATION_OPEN_AI_SETTINGS]: void;
  [EVENTS.OVERLAY_PANEL_VISIBILITY]: OverlayPanelVisibility;
  [EVENTS.SCREENS_CHANGED]: ScreensChanged;
  [EVENTS.APP_CONFIRM_QUIT]: void;
  [EVENTS.APP_QUIT_CONFIRMED]: void;
  [EVENTS.DICTATION_STATE]: DictationStateEvent;
  [EVENTS.INSIGHT_STATE]: InsightStateEvent;
  [EVENTS.INSIGHT_REQUEST_STATE]: void;
  [EVENTS.INSIGHT_HIDE_REQUEST]: void;
  [EVENTS.INSIGHT_CHANGE_ACTIVE]: InsightChangeActiveEvent;
  [EVENTS.INSIGHT_PLACE]: InsightPlacement;
};

type EventName = keyof EventPayloadMap;

/**
 * Type-safe wrapper around Tauri's `listen`. Enforces the correct payload type
 * for each event name.
 */
export function listenEvent<E extends EventName>(
  event: E,
  handler: (payload: EventPayloadMap[E]) => void,
) {
  return listen<EventPayloadMap[E]>(event, (e) => handler(e.payload));
}

/**
 * Type-safe wrapper around Tauri's `emit`. Enforces the correct payload type
 * for each event name.
 */
export function emitEvent<E extends EventName>(
  event: E,
  ...args: EventPayloadMap[E] extends void ? [] : [EventPayloadMap[E]]
) {
  return emit(event, args[0]);
}

/** {@link emitEvent} delivered to one window only. */
export function emitEventTo<E extends EventName>(
  target: (typeof WINDOWS)[keyof typeof WINDOWS],
  event: E,
  ...args: EventPayloadMap[E] extends void ? [] : [EventPayloadMap[E]]
) {
  return emitTo(target, event, args[0]);
}
