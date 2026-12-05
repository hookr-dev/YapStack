import { useEffect, useMemo, useRef, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { exit } from "@tauri-apps/plugin-process";
import { commands, type BufferStatusDto } from "@/lib/tauri";
import {
  EVENTS,
  emitEvent,
  listenEvent,
  type TrayPanelSnapshot,
} from "@/lib/events";
import { useShellPresence } from "@/hooks/useShellPresence";
import { useOverlayStyles } from "@/hooks/useOverlayStyles";
import { isMac } from "@/lib/utils";
import {
  TrayPanelView,
  type ItemOutcome,
  type RewindWaveform,
  type TrayPanelActions,
} from "./TrayPanelView";
import { REWIND_BINS } from "./RewindStrip";

/** How long a row says "Copied" before its time comes back. */
const OUTCOME_MS = 1500;

const ACCESSIBILITY_SETTINGS =
  "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

function applyTheme(theme: TrayPanelSnapshot["theme"]) {
  const query = window.matchMedia("(prefers-color-scheme: dark)");
  const apply = () =>
    document.documentElement.classList.toggle(
      "dark",
      theme === "dark" || (theme === "system" && query.matches),
    );
  apply();
  if (theme !== "system") return;
  query.addEventListener("change", apply);
  return () => query.removeEventListener("change", apply);
}

function availableSeconds(buffer: BufferStatusDto): number {
  return Math.max(
    buffer.mic?.available_seconds ?? 0,
    buffer.system?.available_seconds ?? 0,
  );
}

/** The Rewind length set in Settings, as the buffers report it. */
function capacitySeconds(buffer: BufferStatusDto): number {
  return Math.max(
    buffer.mic?.capacity_seconds ?? 0,
    buffer.system?.capacity_seconds ?? 0,
  );
}

/** The menu bar / tray panel window. Presence comes from Rust; everything
 *  else comes from the main window as snapshots, so this webview never
 *  loads the store or the database. */
export function TrayPanel() {
  useOverlayStyles();
  const presence = useShellPresence();
  const [snapshot, setSnapshot] = useState<TrayPanelSnapshot | null>(null);
  const [opens, setOpens] = useState(0);
  const [open, setOpen] = useState(false);
  const [rewindSeconds, setRewindSeconds] = useState(0);
  const [waveform, setWaveform] = useState<RewindWaveform | null>(null);
  const [rewindCapacity, setRewindCapacity] = useState(0);
  const [now, setNow] = useState(() => Date.now());
  const [outcome, setOutcome] = useState<ItemOutcome | null>(null);
  const [needsAccessibility, setNeedsAccessibility] = useState(false);
  const outcomeTimer = useRef<ReturnType<typeof setTimeout>>(undefined);

  useEffect(() => {
    const unlisteners = [
      listenEvent(EVENTS.TRAY_PANEL_SNAPSHOT, setSnapshot),
      listenEvent(EVENTS.TRAY_PANEL_OPENED, () => {
        setOpen(true);
        setOpens((n) => n + 1);
        setNeedsAccessibility(false);
        setNow(Date.now());
      }),
      listenEvent(EVENTS.TRAY_PANEL_CLOSED, () => setOpen(false)),
    ];
    return () => {
      for (const unlisten of unlisteners) void unlisten.then((fn) => fn());
    };
  }, []);

  const theme = snapshot?.theme ?? "system";
  useEffect(() => applyTheme(theme), [theme]);

  // Rewind, its waveform and the clock only matter while the panel is on
  // screen. The waveform follows the clock, so the strip scrolls once a
  // second at most.
  useEffect(() => {
    if (!open) return;
    let active = true;
    const take = (buffer: BufferStatusDto) => {
      if (!active) return;
      setRewindSeconds(availableSeconds(buffer));
      setRewindCapacity(capacitySeconds(buffer));
    };
    const sample = () => {
      void commands.getRewindWaveform(REWIND_BINS).then((r) => {
        if (active && r.status === "ok") setWaveform(r.data);
      });
    };
    const unlisten = listenEvent(EVENTS.BUFFER_INFO, take);
    void commands.getBufferInfo().then((r) => {
      if (r.status === "ok") take(r.data);
    });
    sample();
    const clock = setInterval(() => {
      setNow(Date.now());
      sample();
    }, 1000);
    return () => {
      active = false;
      clearInterval(clock);
      void unlisten.then((fn) => fn());
    };
  }, [open]);

  useEffect(() => () => clearTimeout(outcomeTimer.current), []);

  // The window hugs the content, so its native corners and shadow do too.
  const content = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = content.current;
    if (!el) return;
    let fitted = 0;
    const observer = new ResizeObserver(() => {
      const height = Math.ceil(el.getBoundingClientRect().height);
      if (height === fitted) return;
      fitted = height;
      void commands.fitTrayPanel(height);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const actions = useMemo<TrayPanelActions>(() => {
    const flash = (next: ItemOutcome) => {
      clearTimeout(outcomeTimer.current);
      setOutcome(next);
      outcomeTimer.current = setTimeout(() => setOutcome(null), OUTCOME_MS);
    };
    return {
      record: () => void emitEvent(EVENTS.TRAY_NEW_SESSION, 0),
      stop: () => void emitEvent(EVENTS.TRAY_STOP_SESSION),
      startFromEarlier: (seconds) =>
        void (seconds === "all"
          ? emitEvent(EVENTS.TRAY_NEW_SESSION_ALL)
          : emitEvent(EVENTS.TRAY_NEW_SESSION, seconds)),
      run: (action) => void emitEvent(EVENTS.TRAY_PANEL_RUN, action),
      copy: (item) => {
        void commands.clipboardPaste(item.text, false).then((r) => {
          const ok = r.status === "ok";
          flash({ id: item.id, ok, label: ok ? "Copied" : "Couldn't copy" });
        });
      },
      paste: (item) => {
        void commands.pasteFromPanel(item.text).then((r) => {
          if (r.status === "error") {
            flash({ id: item.id, ok: false, label: "Couldn't paste" });
          } else if (r.data === "needs_accessibility") {
            setNeedsAccessibility(true);
          } else {
            setNeedsAccessibility(false);
            flash({ id: item.id, ok: true, label: "Pasted" });
          }
        });
      },
      openAccessibilitySettings: () => {
        void openUrl(ACCESSIBILITY_SETTINGS);
        void commands.hideTrayPanel();
      },
      open: (destination) => {
        void emitEvent(EVENTS.TRAY_PANEL_OPEN_MAIN, destination);
        void commands.hideTrayPanel();
      },
      setHideText: (hide) => void emitEvent(EVENTS.TRAY_PANEL_SET_HIDE_TEXT, hide),
      close: () => void commands.hideTrayPanel(),
      // Goes through the quit guard in Rust, which asks first in the main
      // window while a recording would be cut off.
      quit: () => {
        void commands.hideTrayPanel();
        void exit(0);
      },
    };
  }, []);

  return (
    <div ref={content} className="w-screen">
      <TrayPanelView
        key={opens}
        presence={presence}
        snapshot={snapshot}
        rewindSeconds={rewindSeconds}
        waveform={waveform}
        rewindCapacity={rewindCapacity}
        now={now}
        outcome={outcome}
        needsAccessibility={needsAccessibility}
        isMac={isMac}
        actions={actions}
      />
    </div>
  );
}
