import { useEffect } from "react";
import { primaryMonitor } from "@tauri-apps/api/window";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { LogicalPosition } from "@tauri-apps/api/dpi";
import { useAppStore } from "@/stores/appStore";
import { commands } from "@/lib/tauri";
import {
  EVENTS,
  WINDOWS,
  emitEventTo,
  listenEvent,
  type InsightStateEvent,
} from "@/lib/events";
import { markdownToBasicHtml } from "@/lib/ai";
import { shouldShowInsight } from "@/lib/insights";
import { isMac } from "@/lib/utils";
import { log } from "@/lib/logger";
import { INSIGHT_CARD_WIDTH } from "@/components/insight/dock";

type StoreState = ReturnType<typeof useAppStore.getState>;

let lastMarkdown: { content: string; html: string } | null = null;
/** Markdown to sanitized HTML, for the last content only: the store changes
 *  far more often than the result does. */
function toHtml(content: string): string {
  if (lastMarkdown?.content !== content) {
    lastMarkdown = { content, html: markdownToBasicHtml(content) };
  }
  return lastMarkdown.html;
}

/** The Current Insight as the live surfaces draw it, or null while live
 *  insights should not show. */
export function insightView(s: StoreState): InsightStateEvent | null {
  const { enabled, slots } = s.settings.insights;
  const live = shouldShowInsight({
    enabled,
    liveTranscriptionActive: s.liveTranscriptionActive,
    currentInsightId: s.currentInsightId,
    slots,
  });
  if (!live) return null;
  const content = s.liveInsightResult?.content ?? null;
  return {
    insightName: slots.find((slot) => slot.id === s.currentInsightId)?.name ?? "Insight",
    status: s.liveInsightStatus,
    content,
    html: content ? toHtml(content) : null,
    generatedAt: s.liveInsightResult?.generatedAt ?? null,
    error: s.liveInsightError,
    currentInsightId: s.currentInsightId,
    slots: slots.map(({ id, name }) => ({ id, name })),
    hideText: s.settings.hideText,
  };
}

/** Whether the torn-off card shows: insights are live and torn off. */
export function cardShows(s: StoreState): boolean {
  return s.insightPlacement === "torn" && insightView(s) !== null;
}

/** First spot for the torn-off card: the primary display's top right on a
 *  Mac, right of centre above a Windows taskbar. Showing carries it to the
 *  display under the pointer, keeping its gaps to the edges. */
async function seedCardPosition(win: WebviewWindow) {
  const monitor = await primaryMonitor();
  if (!monitor) return;
  const scale = monitor.scaleFactor;
  const left = monitor.position.x / scale;
  const top = monitor.position.y / scale;
  const width = monitor.size.width / scale;
  const height = monitor.size.height / scale;
  const x = left + width - INSIGHT_CARD_WIDTH - 22;
  const y = top + (isMac ? 52 : Math.round(height * 0.42));
  await win.setPosition(new LogicalPosition(x, y));
}

/**
 * Owns live insights for the surfaces that show them: the picks they send
 * back (switch, off for this recording, dock or tear off), and the torn-off
 * card's window, which shows while insights are live and torn off and gets
 * the state pushed to it. Docked, the ambient feed carries the state.
 * Mounted in MainApp.
 */
export function useInsightController() {
  useEffect(() => {
    const store = useAppStore.getState;
    const unlisteners = [
      listenEvent(EVENTS.INSIGHT_HIDE_REQUEST, () => store().setCurrentInsightId(null)),
      listenEvent(EVENTS.INSIGHT_CHANGE_ACTIVE, ({ insightId }) =>
        store().setCurrentInsightId(insightId),
      ),
      listenEvent(EVENTS.INSIGHT_PLACE, (placement) => store().setInsightPlacement(placement)),
    ];

    let shown = false;
    let seeded = false;
    let sent = "";
    const show = async () => {
      try {
        const win = await WebviewWindow.getByLabel(WINDOWS.INSIGHT);
        if (!win) return;
        if (!seeded) {
          seeded = true;
          await seedCardPosition(win).catch(() => {});
        }
        // It may have been docked again while the window was placed.
        if (shown) await commands.showOverlayPanel(WINDOWS.INSIGHT);
      } catch (e) {
        log.warn(`insight card: show failed — ${String(e)}`, "insights");
      }
    };
    const sync = (force: boolean) => {
      const s = store();
      const torn = cardShows(s);
      const flip = torn !== shown;
      shown = torn;
      if (torn) {
        const view = insightView(s);
        const key = JSON.stringify(view);
        if (view && (force || flip || key !== sent)) {
          sent = key;
          void emitEventTo(WINDOWS.INSIGHT, EVENTS.INSIGHT_STATE, view);
        }
      }
      if (!flip) return;
      if (torn) void show();
      else void commands.hideOverlayPanel(WINDOWS.INSIGHT).catch(() => {});
    };

    const unsubscribe = useAppStore.subscribe(() => sync(false));
    unlisteners.push(listenEvent(EVENTS.INSIGHT_REQUEST_STATE, () => sync(true)));
    sync(true);

    return () => {
      unsubscribe();
      for (const unlisten of unlisteners) void unlisten.then((fn) => fn());
      if (shown) void commands.hideOverlayPanel(WINDOWS.INSIGHT).catch(() => {});
    };
  }, []);
}
