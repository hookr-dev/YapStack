import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
  tauriGlobalShortcutMock,
  tauriPathMock,
  tauriOpenerMock,
  tauriDialogMock,
} from "@/test/tauri-mocks";
import { setupMatchMedia } from "@/test/match-media";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { exit } from "@tauri-apps/plugin-process";
import { invoke } from "@tauri-apps/api/core";
import { commands } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import App from "./App";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/api/path", () => tauriPathMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@tauri-apps/plugin-global-shortcut", () => tauriGlobalShortcutMock());
vi.mock("@tauri-apps/plugin-opener", () => tauriOpenerMock());
vi.mock("@tauri-apps/plugin-dialog", () => tauriDialogMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@tauri-apps/plugin-process", () => ({ exit: vi.fn() }));

beforeEach(() => {
  vi.clearAllMocks();
  setupMatchMedia();
});

/**
 * `<App />` mounts a tree of effects (autoSetup, hydrate from localStorage,
 * Radix tooltip/scroll registrations, ...) that schedule state updates after
 * the synchronous render returns. Each test renders inside `act` and awaits a
 * microtask flush so those updates land before the assertion runs — without
 * this the render counts as "outside act" and vitest spams the suite output
 * with React `act(...)` warnings.
 */
async function renderApp() {
  await act(async () => {
    render(<App />);
  });
}

describe("App", () => {
  it("renders the sidebar navigation", async () => {
    await renderApp();
    expect(screen.getAllByText("All Sessions").length).toBeGreaterThan(0);
  });

  it("renders the settings button", async () => {
    await renderApp();
    expect(screen.getByLabelText("Settings")).toBeInTheDocument();
  });

  it("shows waiting message when engine is not ready", async () => {
    await renderApp();
    expect(
      screen.getByText(
        "Getting ready…",
      ),
    ).toBeInTheDocument();
  });
});

describe("a pairing question put off with Not now", () => {
  it("comes back in setup when the app opens", async () => {
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "sync_paired_question"
        ? { number: "1735", name: "Studio Mac", email: "a@example.com", relay: "r", serverUrl: "https://r" }
        : null,
    );
    useAppStore.setState({ settingsRequest: null, currentView: "note-list" });
    await renderApp();
    await vi.waitFor(() => expect(useAppStore.getState().currentView).toBe("settings"));
    expect(
      await screen.findByRole("heading", { name: /Does its device list show Studio Mac/ }),
    ).toBeInTheDocument();
    vi.mocked(invoke).mockResolvedValue(null);
  });
});

describe("closing the main window", () => {
  const close = async () => {
    const win = getCurrentWindow();
    const handler = vi.mocked(win.onCloseRequested).mock.calls[0][0];
    await act(async () => {
      await handler({ preventDefault: vi.fn() } as never);
    });
    return win;
  };

  const rewindOn = (closeNoticeShown: boolean) =>
    useAppStore.setState((s) => ({
      captureStatus: { ...s.captureStatus!, state: "Capturing" },
      settings: { ...s.settings, closeNoticeShown },
    }));

  it("explains once that YapStack keeps running while Rewind is on", async () => {
    const user = userEvent.setup();
    await renderApp();
    rewindOn(false);
    const win = await close();
    expect(win.hide).not.toHaveBeenCalled();
    expect(screen.getByText("YapStack is still running")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Got it" }));
    expect(win.hide).toHaveBeenCalled();
    expect(useAppStore.getState().settings.closeNoticeShown).toBe(true);

    vi.mocked(win.hide).mockClear();
    await close();
    expect(win.hide).toHaveBeenCalled();
    expect(screen.queryByText("YapStack is still running")).not.toBeInTheDocument();
  });

  it("keeps the window up when Rewind fails to pause", async () => {
    vi.mocked(commands.stopCapture).mockResolvedValueOnce({
      status: "error",
      error: { kind: "Audio", message: "busy" },
    });
    const user = userEvent.setup();
    await renderApp();
    rewindOn(false);
    const win = await close();
    vi.mocked(win.hide).mockClear();
    await user.click(screen.getByRole("button", { name: "Pause Rewind" }));
    await act(async () => {});
    expect(commands.stopCapture).toHaveBeenCalled();
    expect(win.hide).not.toHaveBeenCalled();
  });

  it("pauses Rewind or quits from the notice", async () => {
    const user = userEvent.setup();
    await renderApp();
    rewindOn(false);
    await close();
    await user.click(screen.getByRole("button", { name: "Pause Rewind" }));
    expect(commands.stopCapture).toHaveBeenCalled();

    rewindOn(false);
    await close();
    await user.click(screen.getByRole("button", { name: "Quit YapStack" }));
    expect(exit).toHaveBeenCalledWith(0);
  });

  it.each([
    ["runs", { activeSessionId: "s1" }],
    ["is starting", { creatingSession: true }],
  ])("keeps the notice for later while a recording %s", async (_, recording) => {
    await renderApp();
    rewindOn(false);
    useAppStore.setState(recording);
    const win = await close();
    expect(win.hide).toHaveBeenCalled();
    expect(screen.queryByText("YapStack is still running")).not.toBeInTheDocument();
    expect(useAppStore.getState().settings.closeNoticeShown).toBe(false);

    useAppStore.setState({ activeSessionId: null, creatingSession: false });
    vi.mocked(win.hide).mockClear();
    await close();
    expect(win.hide).not.toHaveBeenCalled();
    expect(screen.getByText("YapStack is still running")).toBeInTheDocument();
  });

  it("doesn't pause Rewind under a recording that started while the notice was open", async () => {
    const user = userEvent.setup();
    await renderApp();
    rewindOn(false);
    const win = await close();
    act(() => useAppStore.setState({ activeSessionId: "s1" }));
    await user.click(screen.getByRole("button", { name: "Pause Rewind" }));
    expect(commands.stopCapture).not.toHaveBeenCalled();
    expect(win.hide).not.toHaveBeenCalled();
    expect(useAppStore.getState().settings.closeNoticeShown).toBe(false);
    act(() => useAppStore.setState({ activeSessionId: null }));
  });

  it("just hides when Rewind is off", async () => {
    await renderApp();
    useAppStore.setState((s) => ({ settings: { ...s.settings, closeNoticeShown: false } }));
    const win = await close();
    expect(win.hide).toHaveBeenCalled();
  });
});
