import { useEffect } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useAppStore } from "@/stores/appStore";
import { parseDbTimestampMs } from "@/lib/db";
import { pressUpdatePill, updatePillLabel } from "@/hooks/useUpdateCheck";
import {
  EVENTS,
  WINDOWS,
  emitEventTo,
  listenEvent,
  type TrayPanelDestination,
  type TrayPanelItem,
  type TrayPanelSnapshot,
} from "@/lib/events";

type StoreState = ReturnType<typeof useAppStore.getState>;

/** The latest-dictation card shows a dictation this recent. */
const LATEST_WINDOW_MS = 15 * 60_000;
const RECENT_LIMIT = 8;

/** Everything the snapshot reads. The store hands out new references only
 *  when these change, so equal references mean an equal snapshot. */
const INPUTS = [
  "dictationHistory",
  "sessions",
  "activeSessionId",
  "activeSessionStartTime",
  "sessionStopping",
  "creatingSession",
  "enginePhase",
  "captureStatus",
  "updateAvailable",
  "updateDismissedVersion",
  "updateReady",
  "updateAfterRecording",
  "settings",
  "rewindError",
] as const satisfies readonly (keyof StoreState)[];

/** The recording in progress, as the shell windows show it. */
export function activeSessionOf(s: StoreState): TrayPanelSnapshot["session"] {
  if (!s.activeSessionId) return null;
  const active = s.sessions.find((x) => x.id === s.activeSessionId);
  return {
    id: s.activeSessionId,
    title: active?.title ?? "",
    startedAt: s.activeSessionStartTime,
    saving: s.sessionStopping,
  };
}

export function projectTrayPanel(s: StoreState, now: number): TrayPanelSnapshot {
  const dictations: TrayPanelItem[] = s.dictationHistory.map((d) => ({
    kind: "dictation",
    id: d.id,
    text: d.output_text || d.input_text,
    at: parseDbTimestampMs(d.created_at),
    meta: d.slot_name || null,
  }));
  const sessions: TrayPanelItem[] = s.sessions
    .filter((x) => x.session_type === "transcription" && x.id !== s.activeSessionId)
    .map((x) => ({
      kind: "session",
      id: x.id,
      text: x.title,
      at: parseDbTimestampMs(x.created_at),
      meta: x.duration_seconds
        ? `${Math.max(1, Math.round(x.duration_seconds / 60))} min`
        : null,
    }));

  const newest = dictations.reduce<TrayPanelItem | null>(
    (best, d) => (!best || d.at > best.at ? d : best),
    null,
  );
  const latest = newest && now - newest.at <= LATEST_WINDOW_MS ? newest : null;
  const recent = [...dictations, ...sessions]
    .filter((item) => item !== latest)
    .sort((a, b) => b.at - a.at)
    .slice(0, RECENT_LIMIT);

  const updateLabel = updatePillLabel(s);

  return {
    theme: s.settings.theme,
    hideText: s.settings.hideText,
    canRecord:
      s.enginePhase === "ready" &&
      s.captureStatus?.state === "Capturing" &&
      !s.activeSessionId &&
      !s.creatingSession,
    session: activeSessionOf(s),
    rewindError: s.rewindError,
    latest,
    recent,
    update: updateLabel ? { label: updateLabel, queued: s.updateAfterRecording } : null,
  };
}

function openMain(destination: TrayPanelDestination) {
  const { navigateTo } = useAppStore.getState();
  if (destination === "settings") navigateTo("settings");
  else if (typeof destination === "object") {
    navigateTo("note-detail", destination.session);
  }
  const appWindow = getCurrentWindow();
  void appWindow.show();
  void appWindow.setFocus();
}

/** Feeds the tray panel from the store's loaded data and carries out its
 *  requests. The panel never opens the database: while it is open, main
 *  pushes a fresh snapshot whenever one of its inputs changes. Mounted in
 *  MainApp. */
export function useTrayPanelFeed() {
  useEffect(() => {
    let stopFeed: (() => void) | null = null;

    const startFeed = () => {
      stopFeed?.();
      let seen: unknown[] = [];
      const push = (state: StoreState) => {
        const inputs = INPUTS.map((key) => state[key]);
        if (inputs.every((value, i) => value === seen[i])) return;
        seen = inputs;
        void emitEventTo(
          WINDOWS.TRAY_PANEL,
          EVENTS.TRAY_PANEL_SNAPSHOT,
          projectTrayPanel(state, Date.now()),
        );
      };
      push(useAppStore.getState());
      stopFeed = useAppStore.subscribe(push);
    };

    const unlisteners = [
      listenEvent(EVENTS.TRAY_PANEL_OPENED, startFeed),
      listenEvent(EVENTS.TRAY_PANEL_CLOSED, () => {
        stopFeed?.();
        stopFeed = null;
      }),
      listenEvent(EVENTS.TRAY_PANEL_OPEN_MAIN, openMain),
      listenEvent(EVENTS.TRAY_PANEL_RUN, (action) => {
        const { autoSetup, startRewind } = useAppStore.getState();
        switch (action) {
          case "retry_speech":
            void autoSetup({ retry: true });
            break;
          case "install_update":
            pressUpdatePill();
            break;
          case "open_audio_settings":
            openMain("settings");
            break;
          case "start_rewind":
            void startRewind();
            break;
          default:
            action satisfies never;
        }
      }),
      listenEvent(EVENTS.TRAY_PANEL_SET_HIDE_TEXT, (hideText) => {
        useAppStore.getState().updateSettings({ hideText });
      }),
    ];

    return () => {
      stopFeed?.();
      for (const unlisten of unlisteners) void unlisten.then((fn) => fn());
    };
  }, []);
}
