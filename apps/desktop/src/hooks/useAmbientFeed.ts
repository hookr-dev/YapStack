import { useEffect } from "react";
import { useAppStore } from "@/stores/appStore";
import { updatePillLabel } from "@/hooks/useUpdateCheck";
import { insightView } from "@/hooks/useInsightController";
import {
  EVENTS,
  WINDOWS,
  emitEventTo,
  listenEvent,
  type AmbientFlash,
  type AmbientSnapshot,
} from "@/lib/events";

type StoreState = ReturnType<typeof useAppStore.getState>;

/** The recording in progress, until it starts stopping. */
function session(s: StoreState): AmbientSnapshot["session"] {
  if (!s.activeSessionId || s.sessionStopping) return null;
  const active = s.sessions.find((x) => x.id === s.activeSessionId);
  return { title: active?.title ?? "", startedAt: s.activeSessionStartTime };
}

/** What just happened between two store states, if it is worth a flash. */
export function flashBetween(prev: StoreState, s: StoreState, now: number): AmbientFlash | null {
  // A stop that finished ends the session in the same update that clears
  // `sessionStopping`. A stop that failed clears it and keeps the session.
  if (prev.sessionStopping && prev.activeSessionId && !s.activeSessionId) {
    const title = prev.sessions.find((x) => x.id === prev.activeSessionId)?.title ?? "";
    const started = prev.activeSessionStartTime;
    return { kind: "saved", title, seconds: started === null ? 0 : (now - started) / 1000 };
  }
  if (!prev.updateReady && s.updateReady && updatePillLabel(s)) return { kind: "update" };
  return null;
}

/** Feeds the ambient window from the store: the recording in progress,
 *  docked live insights, and a flash when a recording is saved or an update
 *  is ready. The window
 *  never loads the store; it asks for a snapshot when it loads. Mounted in
 *  MainApp. */
export function useAmbientFeed() {
  useEffect(() => {
    let sent = "";
    const push = (force: boolean) => {
      const s = useAppStore.getState();
      const snapshot: AmbientSnapshot = {
        session: session(s),
        insight: s.insightPlacement === "docked" ? insightView(s) : null,
      };
      const key = JSON.stringify(snapshot);
      if (!force && key === sent) return;
      sent = key;
      void emitEventTo(WINDOWS.AMBIENT, EVENTS.AMBIENT_SNAPSHOT, snapshot);
    };

    const unsubscribe = useAppStore.subscribe((s, prev) => {
      const flash = flashBetween(prev, s, Date.now());
      if (flash) void emitEventTo(WINDOWS.AMBIENT, EVENTS.AMBIENT_FLASH, flash);
      push(false);
    });
    const unlisten = listenEvent(EVENTS.AMBIENT_REQUEST_SNAPSHOT, () => push(true));
    push(true);

    return () => {
      unsubscribe();
      void unlisten.then((fn) => fn());
    };
  }, []);
}
