import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  tauriCoreMock,
  tauriDpiMock,
  tauriEventMock,
  tauriSqlMock,
  tauriWebviewWindowMock,
  tauriWindowMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { commands } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import {
  INTERRUPTED_BODY,
  INTERRUPTED_TITLE,
  InterruptedRecordingNotice,
} from "./InterruptedRecordingNotice";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const mocked = commands as unknown as Record<string, ReturnType<typeof vi.fn>>;
const initialState = useAppStore.getState();

/// One app launch: the backend hands over what its boot sweep found once, then
/// nothing, the way `take_interrupted_recording` does.
function launch(found: { session_id: string; saved_seconds: number } | null) {
  useAppStore.setState(initialState, true);
  mocked.backendReady = vi.fn().mockResolvedValue(true);
  mocked.takeInterruptedRecording = vi
    .fn()
    .mockResolvedValueOnce(found)
    .mockResolvedValue(null);
  const openSession = vi.fn().mockResolvedValue(undefined);
  useAppStore.setState({ openSession });
  render(<InterruptedRecordingNotice />);
  return { openSession };
}

/// What AppLayout does on mount; React's dev double mount runs it twice.
const mountEffects = () =>
  act(async () => {
    await useAppStore.getState().takeInterruptedRecording();
    await useAppStore.getState().takeInterruptedRecording();
  });

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("InterruptedRecordingNotice", () => {
  it("shows one notice per launch with how much was saved", async () => {
    launch({ session_id: "s1", saved_seconds: 2530 });
    await mountEffects();

    expect(screen.getAllByText(INTERRUPTED_TITLE)).toHaveLength(1);
    expect(screen.getByText(INTERRUPTED_BODY("42:10"))).toBeInTheDocument();
  });

  it("opens the recording and goes away", async () => {
    const user = userEvent.setup();
    const { openSession } = launch({ session_id: "s1", saved_seconds: 61 });
    await mountEffects();

    await user.click(screen.getByRole("button", { name: "Open recording" }));

    expect(openSession).toHaveBeenCalledExactlyOnceWith("s1");
    expect(screen.queryByText(INTERRUPTED_TITLE)).toBeNull();
  });

  it("stays closed once dismissed", async () => {
    const user = userEvent.setup();
    launch({ session_id: "s1", saved_seconds: 61 });
    await mountEffects();

    await user.click(screen.getByRole("button", { name: "Dismiss" }));
    await mountEffects();

    expect(screen.queryByText(INTERRUPTED_TITLE)).toBeNull();
  });

  it("shows nothing after a clean exit", async () => {
    launch(null);
    await mountEffects();

    expect(screen.queryByText(INTERRUPTED_TITLE)).toBeNull();
  });
});
