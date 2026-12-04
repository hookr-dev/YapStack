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

import { relaunch } from "@tauri-apps/plugin-process";
import { commands } from "@/lib/tauri";
import { focusedDictationTarget } from "@/lib/dictation-target";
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

/// The main window as it runs: launch setup, the focus re-check, setup.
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

function heading() {
  return screen.getByRole("heading", { level: 1 }).textContent;
}

async function press(name: string) {
  await userEvent.click(screen.getByRole("button", { name }));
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

describe("the mic on a Mac", () => {
  it("not yet asked: Allow Microphone opens the mic, which is what makes macOS ask", async () => {
    seed("MicOnly");
    osReports({ microphone: "NotDetermined" });
    await launch();
    await press(copy.GET_STARTED);
    expect(heading()).toBe(copy.MIC_TITLE);
    mocked.startCapture.mockClear();

    await press(copy.MIC_ALLOW);
    expect(mocked.startCapture).toHaveBeenCalledTimes(1);
    expect(screen.getByText(copy.MIC_ASKING)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: copy.MIC_ALLOW })).toBeDisabled();
  });

  it("denied: shown calmly, with the pane one click away, and it clears on its own after allowing", async () => {
    seed("MicOnly");
    osReports({ microphone: "Denied" });
    await launch();
    await press(copy.GET_STARTED);

    const dialog = screen.getByRole("dialog");
    expect(screen.getByText(copy.MIC_OFF)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(dialog.querySelector(".text-destructive, .bg-destructive, .border-destructive")).toBeNull();
    expect(screen.getByRole("button", { name: copy.SKIP_FOR_NOW })).toBeEnabled();

    await press(copy.OPEN_SYSTEM_SETTINGS);
    expect(mocked.openPrivacySettings).toHaveBeenCalledWith("Microphone");
    expect(screen.getByText(copy.MIC_WAITING)).toBeInTheDocument();

    osReports({ microphone: "Granted" });
    mocked.startCapture.mockClear();
    await regainFocus();
    await waitFor(() => expect(screen.getByText(copy.MIC_SAY_SOMETHING)).toBeInTheDocument());
    // The newly allowed mic reaches capture only when it reopens.
    await waitFor(() => expect(mocked.startCapture).toHaveBeenCalledTimes(1));
  });
});

describe("this computer's audio on a Mac", () => {
  it("a mic-only user is never asked, at launch, in setup or on focus", async () => {
    seed("MicOnly");
    osReports({ screen: "NotDetermined" });
    await launch();
    await regainFocus();
    await press(copy.GET_STARTED);
    await press(copy.SKIP);

    expect(heading()).toBe(copy.SPEECH_TITLE);
    expect(mocked.requestScreenCapturePermission).not.toHaveBeenCalled();
  });

  it("asks once on Allow, then offers a relaunch at the end instead of asking again", async () => {
    seed("Mixed");
    osReports({ screen: "NotDetermined" });
    await launch();
    expect(mocked.requestScreenCapturePermission).not.toHaveBeenCalled();
    await press(copy.GET_STARTED);
    await press(copy.SKIP);
    expect(heading()).toBe(copy.SYSTEM_AUDIO_TITLE);

    await press(copy.SYSTEM_AUDIO_ALLOW);
    expect(mocked.requestScreenCapturePermission).toHaveBeenCalledTimes(1);
    expect(screen.getByText(copy.SYSTEM_AUDIO_NOTE_ASKED)).toBeInTheDocument();
    await regainFocus();
    expect(mocked.requestScreenCapturePermission).toHaveBeenCalledTimes(1);

    await press(copy.CONTINUE);
    await press(copy.CONTINUE);
    await press(copy.SKIP);
    await press(copy.AI_SKIP);
    expect(heading()).toBe(copy.DONE_TITLE);
    await press(copy.QUIT_AND_REOPEN);
    expect(relaunch).toHaveBeenCalled();
  });

  it("someone who said no before sees it as off, calmly, with the pane to change it", async () => {
    seed("Mixed", true);
    osReports({ screen: "NotDetermined" });
    await launch();
    await press(copy.GET_STARTED);
    await press(copy.SKIP);

    expect(screen.getByText(copy.SYSTEM_AUDIO_NOTE_OFF)).toBeInTheDocument();
    expect(mocked.requestScreenCapturePermission).not.toHaveBeenCalled();
    await press(copy.OPEN_SYSTEM_SETTINGS);
    expect(mocked.openPrivacySettings).toHaveBeenCalledWith("ScreenRecording");
  });
});

describe("paste on a Mac", () => {
  async function practiceOnce() {
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    await press(copy.GET_STARTED);
    await press(copy.SKIP);
    await press(copy.CONTINUE);
    expect(heading()).toBe(copy.PRACTICE_TITLE);
    act(() => screen.getByRole("textbox", { name: copy.PRACTICE_FIELD }).focus());
    act(() => focusedDictationTarget()?.("hello there"));
    await screen.findByText(copy.PRACTICE_DONE);
  }

  it("is asked for only after the first dictation lands", async () => {
    seed("MicOnly");
    osReports({ accessibility: "NotDetermined", automation: "NotDetermined" });
    await launch();
    await press(copy.GET_STARTED);
    await press(copy.SKIP);
    await press(copy.CONTINUE);
    expect(screen.queryByText(copy.PASTE_ASK)).not.toBeInTheDocument();
    cleanup();

    seed("MicOnly");
    await launch();
    await practiceOnce();
    expect(screen.getByText(copy.PASTE_ASK_OPEN)).toBeInTheDocument();
    await press(copy.OPEN_SYSTEM_SETTINGS);
    expect(mocked.openPrivacySettings).toHaveBeenCalledWith("Accessibility");

    osReports({ accessibility: "Granted" });
    await regainFocus();
    await waitFor(() => expect(screen.getByText(copy.ALLOWED)).toBeInTheDocument());
  });

  it("System Events turned off links to the Automation pane", async () => {
    seed("MicOnly");
    osReports({ automation: "Denied" });
    await launch();
    await practiceOnce();
    expect(screen.getByText(copy.PASTE_ASK_OFF)).toBeInTheDocument();
    await press(copy.OPEN_SYSTEM_SETTINGS);
    expect(mocked.openPrivacySettings).toHaveBeenCalledWith("Automation");
  });

  it("a stopped paste opens setup at the practice step", async () => {
    seed("MicOnly");
    osReports({ accessibility: "NotDetermined" });
    useAppStore.setState((s) => ({
      settings: { ...s.settings, onboarding: { completedFlows: { initial: "2026-01-01T00:00:00.000Z" } } },
    }));
    await launch();
    act(() => {
      useAppStore.getState().setPasteBlocked(true);
      useAppStore.getState().setWelcomeVisibility("open-at-blocked");
    });
    expect(heading()).toBe(copy.PRACTICE_TITLE);
  });
});
