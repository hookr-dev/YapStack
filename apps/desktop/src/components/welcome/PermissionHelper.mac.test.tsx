import { render, screen, within, cleanup, act, waitFor } from "@testing-library/react";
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
import type { CaptureSourceDto, PermissionStatusDto } from "@/lib/tauri";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/api/app", () => ({ getVersion: vi.fn().mockResolvedValue("1.0.0") }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@/lib/utils", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/utils")>()),
  isMac: true,
  isWindows: false,
}));

import { commands } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { usePermissionRecheck } from "@/hooks/usePermissionRecheck";
import { WelcomePage } from "./WelcomePage";
import * as copy from "./welcome-copy";

const mocked = commands as unknown as Record<string, ReturnType<typeof vi.fn>>;
const initial = useAppStore.getState();

function osReports(p: {
  microphone?: PermissionStatusDto;
  accessibility?: PermissionStatusDto;
  automation?: PermissionStatusDto;
  screen?: "Granted" | "NotDetermined";
}) {
  mocked.checkMicrophonePermission.mockResolvedValue({ status: "ok", data: p.microphone ?? "Granted" });
  mocked.checkAccessibilityPermission.mockResolvedValue({ status: "ok", data: p.accessibility ?? "Granted" });
  mocked.checkAutomationPermission.mockResolvedValue({ status: "ok", data: p.automation ?? "Granted" });
  mocked.checkScreenCapturePermission.mockResolvedValue({ status: "ok", data: p.screen ?? "NotDetermined" });
}

function seed(captureSource: CaptureSourceDto, screenRequestedBefore = false) {
  useAppStore.setState({
    ...initial,
    welcomeVisibility: "auto",
    screenCapturePermission: null,
    osPermissions: null,
    pasteBlocked: false,
    settings: {
      ...initial.settings,
      captureSource,
      screenCapturePermissionRequested: screenRequestedBefore,
      onboarding: { completedFlows: {} },
    },
  });
}

/// The main window as it runs: launch setup, the focus re-check, the welcome.
function App() {
  usePermissionRecheck();
  return <WelcomePage />;
}

async function launch() {
  mocked.backendReady = vi.fn().mockResolvedValue(true);
  render(<App />);
  await act(() => useAppStore.getState().autoSetup());
  await waitFor(() => expect(useAppStore.getState().osPermissions).not.toBeNull());
}

function row(title: string) {
  return screen.getByRole("heading", { name: title }).closest("li")!;
}

async function regainFocus() {
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  setupMatchMedia();
});

afterEach(() => cleanup());

describe("Screen Recording on a Mac", () => {
  it("a mic-only user is never asked for Screen Recording, at launch, in the welcome or on focus", async () => {
    seed("MicOnly");
    osReports({ screen: "NotDetermined" });
    await launch();
    await regainFocus();
    await regainFocus();

    expect(screen.queryByRole("heading", { name: copy.SYSTEM_AUDIO_TITLE })).not.toBeInTheDocument();
    expect(mocked.requestScreenCapturePermission).not.toHaveBeenCalled();
    // The spy can see a request: the same launch with system audio asks on Allow.
    await act(async () => useAppStore.getState().updateSettings({ captureSource: "Mixed" }));
    expect(mocked.requestScreenCapturePermission).toHaveBeenCalledTimes(1);
  });

  it("asks once from the row, then offers the pane and a relaunch instead of asking again", async () => {
    seed("Mixed");
    osReports({ screen: "NotDetermined" });
    await launch();
    expect(mocked.requestScreenCapturePermission).not.toHaveBeenCalled();

    await userEvent.click(within(row(copy.SYSTEM_AUDIO_TITLE)).getByRole("button", { name: copy.SYSTEM_AUDIO_ALLOW }));
    expect(mocked.requestScreenCapturePermission).toHaveBeenCalledTimes(1);

    const helper = within(row(copy.SYSTEM_AUDIO_TITLE));
    expect(helper.getByText(copy.HELPER_STEP_RELAUNCH)).toBeInTheDocument();
    await userEvent.click(helper.getByRole("button", { name: copy.OPEN_SYSTEM_SETTINGS }));
    expect(mocked.openPrivacySettings).toHaveBeenCalledWith("ScreenRecording");
    expect(helper.getByRole("button", { name: copy.QUIT_AND_REOPEN })).toBeInTheDocument();

    await regainFocus();
    expect(mocked.requestScreenCapturePermission).toHaveBeenCalledTimes(1);
  });

  it("a user who denied before is never re-asked at launch", async () => {
    seed("Mixed", true);
    osReports({ screen: "NotDetermined" });
    await launch();
    await regainFocus();

    expect(mocked.requestScreenCapturePermission).not.toHaveBeenCalled();
    expect(within(row(copy.SYSTEM_AUDIO_TITLE)).getByText(copy.SYSTEM_AUDIO_BLOCKED)).toBeInTheDocument();
  });
});

describe("the mic on a Mac", () => {
  it("denied: the helper links to the Microphone pane, and coming back after allowing clears it", async () => {
    seed("MicOnly");
    osReports({ microphone: "Denied" });
    await launch();

    const mic = within(row(copy.MIC_TITLE));
    expect(mic.getByText(copy.MIC_BLOCKED)).toBeInTheDocument();
    await userEvent.click(mic.getByRole("button", { name: copy.OPEN_SYSTEM_SETTINGS }));
    expect(mocked.openPrivacySettings).toHaveBeenCalledWith("Microphone");

    osReports({ microphone: "Granted" });
    await regainFocus();
    await waitFor(() => expect(screen.queryByText(copy.MIC_BLOCKED)).not.toBeInTheDocument());
  });
});

describe("paste on a Mac", () => {
  it("Accessibility not allowed: the paste row links to the Accessibility pane", async () => {
    seed("MicOnly");
    osReports({ accessibility: "NotDetermined", automation: "NotDetermined" });
    await launch();

    const paste = within(row(copy.PASTE_TITLE));
    expect(paste.getByText(copy.PASTE_OPEN)).toBeInTheDocument();
    await userEvent.click(paste.getByRole("button", { name: copy.OPEN_SYSTEM_SETTINGS }));
    expect(mocked.openPrivacySettings).toHaveBeenCalledWith("Accessibility");
  });

  it("System Events turned off: the row is blocked and links to the Automation pane", async () => {
    seed("MicOnly");
    osReports({ automation: "Denied" });
    await launch();

    const paste = within(row(copy.PASTE_TITLE));
    expect(paste.getByText(copy.PASTE_ROW_BLOCKED)).toBeInTheDocument();
    await userEvent.click(paste.getByRole("button", { name: copy.OPEN_SYSTEM_SETTINGS }));
    expect(mocked.openPrivacySettings).toHaveBeenCalledWith("Automation");
  });

  it("a paste stopped this launch clears once both permissions read as allowed on focus", async () => {
    seed("MicOnly");
    osReports({ accessibility: "NotDetermined" });
    await launch();
    act(() => useAppStore.getState().setPasteBlocked(true));
    expect(within(row(copy.PASTE_TITLE)).getByText(copy.PASTE_ROW_BLOCKED)).toBeInTheDocument();

    osReports({ accessibility: "Granted" });
    await regainFocus();
    await waitFor(() => expect(useAppStore.getState().pasteBlocked).toBe(false));
    expect(within(row(copy.PASTE_TITLE)).getByText(copy.PASTE_DONE)).toBeInTheDocument();
  });
});
