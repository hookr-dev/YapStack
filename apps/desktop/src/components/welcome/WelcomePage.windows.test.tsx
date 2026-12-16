import { render, screen, cleanup, act, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { setupMatchMedia } from "@/test/match-media";
import { PRESENCE_FIXTURES } from "@/test/presence-fixtures";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@/lib/utils", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/utils")>()),
  isMac: false,
  isWindows: true,
}));

import { commands, type PermissionStatusDto } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { usePermissionRecheck } from "@/hooks/usePermissionRecheck";
import { StatusCard } from "@/components/StatusCard";
import { WelcomePage } from "./WelcomePage";
import * as copy from "./welcome-copy";

const mocked = commands as unknown as Record<string, ReturnType<typeof vi.fn>>;
const initial = useAppStore.getState();

function seed(microphone: PermissionStatusDto) {
  mocked.checkMicrophonePermission.mockResolvedValue({ status: "ok", data: microphone });
  useAppStore.setState({
    ...initial,
    welcomeVisibility: "auto",
    enginePhase: "ready",
    osPermissions: { microphone, accessibility: "Unavailable", automation: "Unavailable" },
    settings: { ...initial.settings, captureSource: "Mixed", onboarding: { completedFlows: {} } },
  });
}

function App() {
  usePermissionRecheck();
  return <WelcomePage />;
}

function heading() {
  return screen.getByRole("heading", { level: 1 }).textContent;
}

async function press(name: string) {
  await userEvent.click(screen.getByRole("button", { name }));
}

beforeEach(() => {
  vi.clearAllMocks();
  setupMatchMedia();
});

afterEach(() => cleanup());

describe("setup on Windows", () => {
  it("checks the Windows mic switch first and never asks about Mac-only permissions", async () => {
    seed("Granted");
    render(<App />);
    await press(copy.GET_STARTED);
    expect(heading()).toBe(copy.WINDOWS_MIC_TITLE);
    expect(screen.getByText(copy.WINDOWS_MIC_ON)).toBeInTheDocument();

    await press(copy.CONTINUE);
    expect(heading()).toBe(copy.MIC_TITLE_WINDOWS);
    expect(screen.getByText(copy.MIC_BODY_WINDOWS)).toBeInTheDocument();
    await press(copy.SKIP);
    expect(heading()).toBe(copy.SPEECH_TITLE);
    expect(screen.queryByText(copy.SYSTEM_AUDIO_TITLE)).not.toBeInTheDocument();
  });

  it("waits while capture hasn't opened the mic yet", async () => {
    seed("NotDetermined");
    render(<App />);
    await press(copy.GET_STARTED);
    expect(screen.getByRole("button", { name: copy.OPEN_WINDOWS_SETTINGS })).toBeDisabled();
  });

  it("the switch off: shown calmly, links to its page, and reopens capture on coming back", async () => {
    seed("Denied");
    render(<App />);
    await press(copy.GET_STARTED);

    expect(screen.getByText(copy.WINDOWS_MIC_OFF)).toBeInTheDocument();
    expect(screen.getByText(copy.WINDOWS_MIC_BLOCKED)).toBeInTheDocument();
    expect(screen.getByRole("dialog").querySelector(".text-destructive, .bg-destructive")).toBeNull();

    await press(copy.OPEN_WINDOWS_SETTINGS);
    expect(commands.openPrivacySettings).toHaveBeenCalledWith("Microphone");
    expect(screen.getByText(copy.WINDOWS_MIC_WAITING)).toBeInTheDocument();

    // Windows reads the switch from capture, so coming back reopens it.
    mocked.checkMicrophonePermission.mockResolvedValue({ status: "ok", data: "Granted" });
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(commands.startCapture).toHaveBeenCalled();
    await waitFor(() => expect(screen.getByText(copy.WINDOWS_MIC_ON)).toBeInTheDocument());
    expect(screen.getByRole("button", { name: copy.CONTINUE })).toBeEnabled();
  });

  it("the done step says the tray, not the menu bar, and has no paste row", async () => {
    seed("Granted");
    useAppStore.setState({ dictationHistory: [{ id: "d1" }] as never });
    render(<App />);
    await press(copy.AI_SKIP);
    expect(screen.getByText(copy.DONE_WHERE(copy.DONE_WHERE_WINDOWS))).toBeInTheDocument();
    expect(screen.queryByText(copy.DONE_COPIES)).not.toBeInTheDocument();
  });
});

describe("the status card on Windows", () => {
  it("links the mic problem to the privacy page when Windows blocks the mic", async () => {
    seed("Denied");
    const onOpenSettings = vi.fn();
    render(<StatusCard presence={PRESENCE_FIXTURES["Microphone unavailable"]} onOpenSettings={onOpenSettings} />);

    expect(screen.getByText(copy.HELPER_STEP)).toBeInTheDocument();
    await press(copy.OPEN_WINDOWS_SETTINGS);
    expect(commands.openPrivacySettings).toHaveBeenCalledWith("Microphone");
    expect(onOpenSettings).not.toHaveBeenCalled();
  });

  it("still opens audio settings when the mic is allowed", async () => {
    seed("Granted");
    const onOpenSettings = vi.fn();
    render(<StatusCard presence={PRESENCE_FIXTURES["Microphone unavailable"]} onOpenSettings={onOpenSettings} />);

    await press("Open settings");
    expect(onOpenSettings).toHaveBeenCalledWith("audio");
  });
});
