import type { ReactNode } from "react";
import { toast } from "sonner";
import { DictationPill } from "@/components/DictationPill";
import { RecordingBeacon } from "@/components/RecordingBeacon";
import { TitleBar } from "@/components/TitleBar";
import { NoteCardList } from "@/components/NoteCardList";
import { Toaster } from "@/components/ui/sonner";
import { EVENTS, emitEvent, type BubbleState, type DictationStateEvent } from "@/lib/events";
import type { useAppStore } from "@/stores/appStore";
import { seededLibrary, type Library } from "./library";
import { EmitOnMount } from "./EmitOnMount";
import { AGENT_STATES } from "./agent-states";
import { COPIED_LINE_STATES } from "./copied-line-states";
import { INSIGHT_STATES } from "./insight-states";
import { STATS_STATES } from "./stats-states";
import { SESSION_AUDIO_STATES } from "./session-audio-states";
import { SESSION_STATS_STATES } from "./session-stats-states";
import { RECOVERY_CODE_STATES } from "./recovery-code-states";
import { KEY_STOP_STATES, SIDEBAR_SYNC_STATES, SYNC_STATES } from "./sync-states";

type AppState = ReturnType<typeof useAppStore.getState>;

/** One named UI state. A frame renders it in isolation: `store` is merged into
 *  the app store, `library` backs the database and `commands` answers other
 *  commands by name before `render` mounts. */
export interface GalleryState {
  id: string;
  label: string;
  width: number;
  height: number;
  store?: () => Partial<AppState>;
  library?: (now: number) => Library;
  commands?: () => Record<string, unknown>;
  render: () => ReactNode;
  /** Clicks and types its way to the state after mounting, for one that is only reached so. */
  drive?: () => Promise<void>;
}

export interface GalleryGroup {
  title: string;
  states: GalleryState[];
}

const capturing = { state: "Capturing", mic_active: true, system_audio_active: true, error_message: null, mic_device_name: null } as const;
const engineReady: () => Partial<AppState> = () => ({ enginePhase: "ready", captureStatus: capturing });

// Keyed by BubbleState so a new bubble state fails typecheck until it is added here.
const bubbleLabels: Record<BubbleState, string> = {
  recording: "Recording",
  transcribing: "Transcribing",
  processing: "Processing (AI rewrite)",
  "no-speech": "No speech",
  "no-input": "No audio input",
  error: "Failed",
  cancelled: "Cancelled",
};

const retryShortcut = { keys: "⌃⇧D", hold: true };

// Framed at the overlay window's real size, 360 × 104.
function bubble(id: string, label: string, payload: DictationStateEvent): GalleryState {
  const emit = () => void emitEvent(EVENTS.DICTATION_STATE, { shortcut: retryShortcut, ...payload });
  return {
    id,
    label,
    width: 360,
    height: 104,
    render: () => (
      <>
        <DictationPill />
        <EmitOnMount run={emit} />
      </>
    ),
  };
}

const sessionList = (): ReactNode => (
  <div className="flex h-screen flex-col bg-background">
    <NoteCardList />
  </div>
);

function showToast(fire: () => void): () => ReactNode {
  return () => (
    <>
      <Toaster position="top-center" offset={16} />
      <EmitOnMount run={fire} />
    </>
  );
}

const persistent = { duration: Infinity } as const;

export const GALLERY: GalleryGroup[] = [
  { title: "Sync settings", states: SYNC_STATES },
  { title: "Sync stopped over a key", states: KEY_STOP_STATES },
  { title: "Replacing the recovery code", states: RECOVERY_CODE_STATES },
  { title: "Sidebar sync status", states: SIDEBAR_SYNC_STATES },
  {
    title: "Dictation pill",
    states: [
      ...(Object.keys(bubbleLabels) as BubbleState[]).map((s) =>
        bubble(`bubble-${s}`, bubbleLabels[s], { state: s }),
      ),
      bubble("bubble-recording-slot", "Recording, named slot", { state: "recording", slotName: "Clean up" }),
      bubble("bubble-transcribing-slot", "Transcribing, named slot", { state: "transcribing", slotName: "Clean up" }),
      bubble("bubble-error-reason-slot", "Failed with a reason, named slot", {
        state: "error",
        slotName: "Clean up",
        reason: "The API key was rejected.",
      }),
    ],
  },
  {
    title: "Recording beacon",
    states: [
      {
        id: "beacon-recording",
        label: "Recording",
        width: 280,
        height: 64,
        store: () => ({ activeSessionId: "ses-live", activeSessionStartTime: Date.now() - 754_000 }),
        render: () => <div className="p-2"><RecordingBeacon /></div>,
      },
      {
        id: "beacon-finalizing",
        label: "Finalizing",
        width: 280,
        height: 64,
        store: () => ({ activeSessionId: "ses-live", activeSessionStartTime: Date.now(), sessionStopping: true }),
        render: () => <div className="p-2"><RecordingBeacon /></div>,
      },
    ],
  },
  {
    title: "Title bar status",
    states: ([
      { id: "titlebar-setting-up", label: "Setting up", store: () => ({ enginePhase: "idle" }) },
      { id: "titlebar-downloading", label: "Downloading model", store: () => ({ enginePhase: "downloading", modelDownloadProgress: 42 }) },
      { id: "titlebar-loading", label: "Loading engine", store: () => ({ enginePhase: "initializing" }) },
      {
        id: "titlebar-preparing",
        label: "Preparing model (first load)",
        store: () => ({
          enginePhase: "initializing",
          initializingParakeet: { variant: "TdtV3CoreMl", startedAt: Date.now() - 10_000 },
        }),
      },
      { id: "titlebar-engine-error", label: "Engine error", store: () => ({ enginePhase: "error", engineError: "Couldn't load the speech model" }) },
      { id: "titlebar-ready", label: "Engine ready, capture off", store: () => ({ enginePhase: "ready" }) },
      { id: "titlebar-listening", label: "Listening (Rewind on)", store: engineReady },
      {
        id: "titlebar-capture-error",
        label: "Capture error",
        store: () => ({
          enginePhase: "ready",
          captureStatus: { ...capturing, state: "Error", error_message: "Microphone access was denied" },
        }),
      },
    ] satisfies Omit<GalleryState, "width" | "height" | "render">[]).map((s) => ({
      ...s,
      width: 760,
      height: 38,
      render: () => <TitleBar />,
    })),
  },
  { title: "Connected AI apps", states: AGENT_STATES },
  { title: "Live insights", states: INSIGHT_STATES },
  {
    title: "Session list",
    states: ([
      { id: "list-waiting", label: "Empty, engine not ready", render: sessionList },
      { id: "list-empty", label: "Empty, ready", store: engineReady, render: sessionList },
      {
        id: "list-empty-rewind",
        label: "Empty, ready with Rewind buffer",
        store: () => ({
          ...engineReady(),
          bufferInfo: {
            mic: {
              capacity_samples: 0,
              samples_written: 0,
              available_samples: 0,
              capacity_seconds: 300,
              available_seconds: 300,
              sample_rate: 16_000,
              channels: 1,
            },
            system: null,
          },
        }),
        render: sessionList,
      },
      { id: "list-pinned-empty", label: "No pinned notes", store: () => ({ listFilter: { type: "pinned" } }), render: sessionList },
      {
        id: "list-seeded",
        label: "Seeded library",
        library: seededLibrary,
        store: () => ({ ...engineReady(), sessions: seededLibrary(Date.now()).sessions }),
        render: sessionList,
      },
      { id: "dictations-empty", label: "Dictation history, empty", store: () => ({ listFilter: { type: "dictation" } }), render: sessionList },
      {
        id: "dictations-seeded",
        label: "Dictation history, seeded",
        library: seededLibrary,
        store: () => ({ listFilter: { type: "dictation" } }),
        render: sessionList,
      },
    ] satisfies Omit<GalleryState, "width" | "height">[]).map((s) => ({ ...s, width: 380, height: 460 })),
  },
  { title: "Copied lines", states: COPIED_LINE_STATES },
  { title: "Stats", states: STATS_STATES },
  { title: "Session stats", states: SESSION_STATS_STATES },
  { title: "Session audio that isn't here", states: SESSION_AUDIO_STATES },
  {
    title: "Toasts",
    states: ([
      { id: "toast-success", label: "Success", render: showToast(() => toast.success("Saved to notes", persistent)) },
      { id: "toast-info", label: "Info", render: showToast(() => toast.info("Note updated on another device — your version was saved", persistent)) },
      {
        id: "toast-warning",
        label: "Warning with description",
        render: showToast(() =>
          toast.warning("Some shortcuts couldn't be registered", {
            ...persistent,
            description: "Dictate may be in use by another app. Change them in Settings › Shortcuts.",
          }),
        ),
      },
      { id: "toast-error", label: "Error", render: showToast(() => toast.error("Speech recognition isn't ready yet.", persistent)) },
    ] satisfies Omit<GalleryState, "width" | "height">[]).map((s) => ({ ...s, width: 420, height: 120 })),
  },
];

export const STATES_BY_ID = new Map(GALLERY.flatMap((g) => g.states).map((s) => [s.id, s]));
