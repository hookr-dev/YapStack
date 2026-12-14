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
} from "@/test/tauri-mocks";
import { emit, listen } from "@tauri-apps/api/event";
import { useAppStore } from "@/stores/appStore";
import { EVENTS } from "@/lib/events";
import { QuitConfirmDialog } from "./QuitConfirmDialog";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

let askToQuit: () => void;
const confirmed = () =>
  vi.mocked(emit).mock.calls.filter(([name]) => name === EVENTS.APP_QUIT_CONFIRMED);

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    if (event === EVENTS.APP_CONFIRM_QUIT) {
      askToQuit = () => handler({ payload: undefined } as Parameters<typeof handler>[0]);
    }
    return () => {};
  });
});

async function ask(state: { sessionStopping: boolean; stop?: () => Promise<void> }) {
  const stopActiveSession = vi.fn(
    state.stop ??
      (async () => {
        useAppStore.setState({ sessionStopping: true });
      }),
  );
  useAppStore.setState({
    activeSessionId: "s1",
    sessionStopping: state.sessionStopping,
    stopActiveSession,
  });
  render(<QuitConfirmDialog />);
  await vi.waitFor(() => expect(askToQuit).toBeDefined());
  act(() => askToQuit());
  return stopActiveSession;
}

describe("QuitConfirmDialog", () => {
  it("stops the recording, then lets Rust quit once it is saved", async () => {
    const user = userEvent.setup();
    const stop = await ask({ sessionStopping: false });
    expect(screen.getByText("Stop recording and quit?")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Stop and quit" }));
    expect(stop).toHaveBeenCalled();
    expect(confirmed()).toHaveLength(1);
  });

  it("keeps recording on cancel", async () => {
    const user = userEvent.setup();
    const stop = await ask({ sessionStopping: false });
    await user.click(screen.getByRole("button", { name: "Keep recording" }));
    expect(stop).not.toHaveBeenCalled();
    expect(confirmed()).toHaveLength(0);
  });

  it("offers to quit after saving while a recording is saving", async () => {
    const user = userEvent.setup();
    await ask({ sessionStopping: true, stop: async () => {} });
    expect(screen.getByText("Quit when saving finishes?")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Quit when saved" }));
    expect(confirmed()).toHaveLength(1);
  });

  it("stays open when stopping the recording fails", async () => {
    const user = userEvent.setup();
    await ask({ sessionStopping: false, stop: async () => {} });
    await user.click(screen.getByRole("button", { name: "Stop and quit" }));
    expect(confirmed()).toHaveLength(0);
  });
});
