import { useEffect, useRef, useState } from "react";
import { currentMonitor, getCurrentWindow } from "@tauri-apps/api/window";
import { LogicalSize } from "@tauri-apps/api/dpi";
import { ArrowDownToLine, ArrowUpToLine, GripVertical } from "lucide-react";
import { EVENTS, emitEvent, listenEvent, type InsightStateEvent } from "@/lib/events";
import { useOverlayStyles } from "@/hooks/useOverlayStyles";
import { cn, isMac } from "@/lib/utils";
import {
  HudIconButton,
  InsightContent,
  InsightHeader,
  InsightPicker,
  type InsightActions,
} from "./InsightParts";
import { INSIGHT_CARD_WIDTH, inDockZone } from "./dock";
import { press } from "./util";

/** How long the card has to stay put after a move before a drag counts as
 *  released. The window reports moves, not the end of a drag. */
export const RELEASE_MS = 300;
/** The tallest the result grows before it scrolls. */
const CONTENT_MAX = 360;

const dock = () => void emitEvent(EVENTS.INSIGHT_PLACE, "docked");

/**
 * Live insights torn off into a card of their own, which the user drags
 * anywhere by its header. The dock button, or dropping it back where the
 * ambient surface hangs, puts it back. The window is exactly the card, so
 * nothing around it catches clicks; its height follows the content.
 */
export function InsightCard() {
  useOverlayStyles();
  const [insight, setInsight] = useState<InsightStateEvent | null>(null);
  const [picking, setPicking] = useState(false);

  useEffect(() => {
    const unlisten = listenEvent(EVENTS.INSIGHT_STATE, setInsight);
    void unlisten.then(() => emitEvent(EVENTS.INSIGHT_REQUEST_STATE));
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);

  const rootRef = useRef<HTMLDivElement>(null);
  const ready = insight !== null;
  useEffect(() => {
    const root = rootRef.current;
    if (!root) return;
    let height = 0;
    const observer = new ResizeObserver(() => {
      const next = Math.ceil(root.getBoundingClientRect().height);
      if (next === height || next === 0) return;
      height = next;
      void getCurrentWindow().setSize(new LogicalSize(INSIGHT_CARD_WIDTH, next));
    });
    observer.observe(root);
    return () => observer.disconnect();
  }, [ready]);

  // A drag that ends where the ambient surface hangs docks the card.
  useEffect(() => {
    const win = getCurrentWindow();
    let timer = 0;
    const released = async () => {
      const [position, size, monitor] = await Promise.all([
        win.outerPosition(),
        win.outerSize(),
        currentMonitor(),
      ]);
      if (!monitor) return;
      const card = { ...position, ...size };
      const work = { ...monitor.workArea.position, ...monitor.workArea.size };
      if (inDockZone(card, work, isMac ? "top" : "bottom", monitor.scaleFactor)) dock();
    };
    const unlisten = win.onMoved(() => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => void released().catch(() => {}), RELEASE_MS);
    });
    return () => {
      window.clearTimeout(timer);
      void unlisten.then((fn) => fn());
    };
  }, []);

  if (!insight) return null;
  const actions: InsightActions = {
    pick: (insightId) => {
      setPicking(false);
      void emitEvent(EVENTS.INSIGHT_CHANGE_ACTIVE, { insightId });
    },
    off: () => void emitEvent(EVENTS.INSIGHT_HIDE_REQUEST),
    openSettings: () => void emitEvent(EVENTS.TRAY_PANEL_OPEN_MAIN, "settings"),
  };
  return (
    <div
      ref={rootRef}
      role="region"
      aria-label="Live insight"
      className={cn(
        "w-screen overflow-hidden bg-notch text-hud-foreground shadow-[inset_0_0_0_0.5px_var(--hud-edge)] select-none",
        isMac ? "rounded-2xl" : "rounded-lg",
      )}
    >
      <InsightHeader
        data-tauri-drag-region
        insight={insight}
        picking={picking}
        onTogglePicker={() => setPicking((p) => !p)}
        className="cursor-grab px-3.5 pt-1"
        lead={
          <span
            data-tauri-drag-region
            aria-hidden
            className="-ml-1.5 grid size-[26px] shrink-0 place-items-center text-hud-muted [&_svg]:pointer-events-none"
          >
            <GripVertical className="size-3.5" />
          </span>
        }
        tools={
          <HudIconButton
            title={isMac ? "Dock under the notch" : "Dock above the taskbar"}
            aria-label="Dock"
            onClick={press(dock)}
          >
            {isMac ? <ArrowUpToLine aria-hidden /> : <ArrowDownToLine aria-hidden />}
          </HudIconButton>
        }
      />
      <div
        style={{ maxHeight: CONTENT_MAX }}
        className="hud-scroll overflow-y-auto px-3.5 pt-1.5 pb-3.5 select-text"
      >
        {picking ? (
          <InsightPicker insight={insight} actions={actions} />
        ) : (
          <InsightContent insight={insight} actions={actions} />
        )}
      </div>
    </div>
  );
}
