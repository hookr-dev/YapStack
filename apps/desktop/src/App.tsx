import { useEffect, useState } from "react";
import { exit } from "@tauri-apps/plugin-process";
import { getCurrentWindow, availableMonitors } from "@tauri-apps/api/window";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { PhysicalPosition, PhysicalSize } from "@tauri-apps/api/dpi";
import { AppLayout } from "@/components/AppLayout";
import { useAppStore } from "@/stores/appStore";
import { applyTheme } from "@/lib/theme";
import { useGlobalShortcuts } from "@/hooks/useGlobalShortcuts";
import { useDictation } from "@/hooks/useDictation";
import { usePolishLexicon } from "@/hooks/usePolishLexicon";
import { useInsightEngine } from "@/hooks/useInsightEngine";
import { useInsightController } from "@/hooks/useInsightController";
import { useUpdateCheck } from "@/hooks/useUpdateCheck";
import { usePresenceClaims } from "@/hooks/usePresenceClaims";
import { useTrayPanelFeed } from "@/hooks/useTrayPanelFeed";
import { useAmbientFeed } from "@/hooks/useAmbientFeed";
import { DictationPill } from "@/components/DictationPill";
import { InsightCard } from "@/components/insight/InsightCard";
import { QuitConfirmDialog } from "@/components/QuitConfirmDialog";
import { FirstCloseNotice, type FirstCloseChoice } from "@/components/FirstCloseNotice";
import { isMac } from "@/lib/utils";
import { syncCommands } from "@/lib/sync";
import { WINDOWS } from "@/lib/events";

const WINDOW_POS_KEY = "yapstack-window-position";

interface WindowPosition {
  x: number;
  y: number;
  width: number;
  height: number;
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

/** True from the start of a recording until it is saved: capture must stay on. */
function isRecording() {
  const { activeSessionId, creatingSession } = useAppStore.getState();
  return activeSessionId !== null || creatingSession;
}

function MainApp() {
  const theme = useAppStore((s) => s.settings.theme);
  useGlobalShortcuts();
  useDictation();
  usePolishLexicon();
  useInsightEngine();
  useInsightController();
  useUpdateCheck();
  usePresenceClaims();
  useTrayPanelFeed();
  useAmbientFeed();

  // Apply theme on mount and when setting changes
  useEffect(() => applyTheme(theme, syncWindowBackground), [theme]);

  // A paired computer whose question was put off with "Not now" is asked again when the
  // app opens (CRYPTO_SPEC §15.4): Settings > Sync opens setup, which resumes at it.
  useEffect(() => {
    void (async () => {
      const question = await syncCommands.pairedQuestion().catch(() => null);
      if (!question) return;
      const { setSettingsRequest, navigateTo } = useAppStore.getState();
      setSettingsRequest("sync-setup");
      navigateTo("settings");
    })();
  }, []);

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
  // with Rewind on explains that the mic stays open first. It offers to pause
  // Rewind, so during a recording it waits for a later close.
  const [closeNotice, setCloseNotice] = useState(false);
  useEffect(() => {
    const appWindow = getCurrentWindow();
    const unlisten = appWindow.onCloseRequested(async (event) => {
      event.preventDefault();
      const { settings, captureStatus } = useAppStore.getState();
      if (!settings.closeNoticeShown && captureStatus?.state === "Capturing" && !isRecording()) {
        setCloseNotice(true);
        return;
      }
      await appWindow.hide();
    });

    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  const chooseOnClose = async (choice: FirstCloseChoice) => {
    setCloseNotice(false);
    // A recording started (by shortcut or tray) while the notice was open.
    if (choice === "pause" && isRecording()) return;
    useAppStore.getState().updateSettings({ closeNoticeShown: true });
    if (choice === "quit") {
      void exit(0);
      return;
    }
    // A failed pause keeps the window up, where its toast says why.
    if (choice === "pause" && !(await useAppStore.getState().pauseRewind())) return;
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
  if (windowType === WINDOWS.INSIGHT) return <InsightCard />;
  return <MainApp />;
}

export default App;
