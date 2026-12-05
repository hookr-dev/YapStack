import { useEffect, useState } from "react";
import { exit } from "@tauri-apps/plugin-process";
import { getCurrentWindow, availableMonitors } from "@tauri-apps/api/window";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { PhysicalPosition, PhysicalSize } from "@tauri-apps/api/dpi";
import { AppLayout } from "@/components/AppLayout";
import { useAppStore } from "@/stores/appStore";
import type { ThemeMode } from "@/stores/appStore";
import { useGlobalShortcuts } from "@/hooks/useGlobalShortcuts";
import { useDictation } from "@/hooks/useDictation";
import { useRecordingIndicator } from "@/hooks/useRecordingIndicator";
import { useInsightEngine } from "@/hooks/useInsightEngine";
import { useInsightOverlayController } from "@/hooks/useInsightOverlayController";
import { useUpdateCheck } from "@/hooks/useUpdateCheck";
import { usePresenceClaims } from "@/hooks/usePresenceClaims";
import { useTrayPanelFeed } from "@/hooks/useTrayPanelFeed";
import { useAmbientFeed } from "@/hooks/useAmbientFeed";
import { DictationPill } from "@/components/DictationPill";
import { RecordingIndicator } from "@/components/RecordingIndicator";
import { InsightOverlay } from "@/components/InsightOverlay";
import { QuitConfirmDialog } from "@/components/QuitConfirmDialog";
import { FirstCloseNotice, type FirstCloseChoice } from "@/components/FirstCloseNotice";
import { commands } from "@/lib/tauri";
import { isMac } from "@/lib/utils";
import { WINDOWS } from "@/lib/events";

const WINDOW_POS_KEY = "yapstack-window-position";

interface WindowPosition {
  x: number;
  y: number;
  width: number;
  height: number;
}

function applyThemeClass(theme: ThemeMode) {
  const root = document.documentElement;
  if (theme === "dark") {
    root.classList.add("dark");
  } else if (theme === "light") {
    root.classList.remove("dark");
  } else {
    const prefersDark = window.matchMedia(
      "(prefers-color-scheme: dark)",
    ).matches;
    root.classList.toggle("dark", prefersDark);
  }
  syncWindowBackground();
}

/** Paints the native window in the theme's `--background`, so showing,
 *  resizing or a slow first paint never flashes a different colour. The
 *  token is OKLch, so a canvas resolves it to the RGB the window takes. */
function syncWindowBackground() {
  const ctx = document.createElement("canvas").getContext("2d");
  if (!ctx) return;
  ctx.fillStyle = getComputedStyle(document.documentElement)
    .getPropertyValue("--background")
    .trim();
  ctx.fillRect(0, 0, 1, 1);
  const [r, g, b] = ctx.getImageData(0, 0, 1, 1).data;
  void getCurrentWebviewWindow().setBackgroundColor([r, g, b]);
}

// Determine window type from URL params
const params = new URLSearchParams(window.location.search);
const windowType = params.get("window");

function MainApp() {
  const theme = useAppStore((s) => s.settings.theme);
  useGlobalShortcuts();
  useDictation();
  useRecordingIndicator();
  useInsightEngine();
  useInsightOverlayController();
  useUpdateCheck();
  usePresenceClaims();
  useTrayPanelFeed();
  useAmbientFeed();

  // Apply theme on mount and when setting changes
  useEffect(() => {
    applyThemeClass(theme);

    if (theme === "system") {
      const mq = window.matchMedia("(prefers-color-scheme: dark)");
      const handler = () => applyThemeClass("system");
      mq.addEventListener("change", handler);
      return () => mq.removeEventListener("change", handler);
    }
  }, [theme]);

  // Restore window position on mount, save on move/resize
  useEffect(() => {
    const appWindow = getCurrentWindow();

    // Restore saved position — only if it still intersects a monitor.
    // macOS clamps off-screen frames back onto a display; Windows does
    // not, so stale coordinates (monitor unplugged/undocked since last
    // run) would restore the window fully off-screen with no visible
    // recovery path.
    const saved = localStorage.getItem(WINDOW_POS_KEY);
    if (saved) {
      (async () => {
        try {
          const pos: WindowPosition = JSON.parse(saved);
          const monitors = await availableMonitors();
          const visible = monitors.some((m) => {
            const mx = m.position.x;
            const my = m.position.y;
            const right = Math.min(pos.x + pos.width, mx + m.size.width);
            const left = Math.max(pos.x, mx);
            const bottom = Math.min(pos.y + pos.height, my + m.size.height);
            const top = Math.max(pos.y, my);
            // Require a meaningful overlap (enough titlebar to grab),
            // not a 1px sliver.
            return right - left >= 100 && bottom - top >= 50;
          });
          if (visible) {
            appWindow.setPosition(new PhysicalPosition(pos.x, pos.y));
            appWindow.setSize(new PhysicalSize(pos.width, pos.height));
          } else {
            appWindow.setSize(new PhysicalSize(pos.width, pos.height));
            await appWindow.center();
          }
        } catch {
          // Ignore invalid saved position
        }
      })();
    }

    // Persist position/size on every move or resize so it survives Cmd+Q
    let saveTimer: ReturnType<typeof setTimeout>;
    const savePosition = () => {
      clearTimeout(saveTimer);
      saveTimer = setTimeout(async () => {
        try {
          const pos = await appWindow.outerPosition();
          const size = await appWindow.innerSize();
          localStorage.setItem(
            WINDOW_POS_KEY,
            JSON.stringify({ x: pos.x, y: pos.y, width: size.width, height: size.height }),
          );
        } catch {
          // Ignore errors
        }
      }, 500);
    };

    const unlistenMoved = appWindow.onMoved(savePosition);
    const unlistenResized = appWindow.onResized(savePosition);

    return () => {
      clearTimeout(saveTimer);
      unlistenMoved.then((fn) => fn());
      unlistenResized.then((fn) => fn());
    };
  }, []);

  // Close-to-minimize: hide window instead of destroying it. The first close
  // with Rewind on explains that the mic stays open first.
  const [closeNotice, setCloseNotice] = useState(false);
  useEffect(() => {
    const appWindow = getCurrentWindow();
    const unlisten = appWindow.onCloseRequested(async (event) => {
      event.preventDefault();
      const { settings, captureStatus } = useAppStore.getState();
      if (!settings.closeNoticeShown && captureStatus?.state === "Capturing") {
        setCloseNotice(true);
        return;
      }
      await appWindow.hide();
    });

    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  const chooseOnClose = (choice: FirstCloseChoice) => {
    setCloseNotice(false);
    useAppStore.getState().updateSettings({ closeNoticeShown: true });
    if (choice === "quit") {
      void exit(0);
      return;
    }
    if (choice === "pause") void commands.stopCapture();
    void getCurrentWindow().hide();
  };

  return (
    <div className="h-screen w-screen overflow-hidden bg-background text-foreground">
      <AppLayout />
      <QuitConfirmDialog />
      <FirstCloseNotice open={closeNotice} isMac={isMac} onChoose={chooseOnClose} />
    </div>
  );
}

function App() {
  if (windowType === WINDOWS.DICTATION) return <DictationPill />;
  if (windowType === WINDOWS.RECORDING_INDICATOR) return <RecordingIndicator />;
  if (windowType === WINDOWS.INSIGHT) return <InsightOverlay />;
  return <MainApp />;
}

export default App;
