import { describe, it, expect, beforeEach, vi } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import type { CaptureSourceDto, ScreenCapturePermissionDto } from "@/lib/types";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("sonner", () => ({
  toast: { info: vi.fn(), error: vi.fn(), warning: vi.fn(), success: vi.fn() },
}));
vi.mock("@/lib/db", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/db")>()),
  createSession: vi.fn().mockResolvedValue(undefined),
  listSessions: vi.fn().mockResolvedValue([]),
  listFolders: vi.fn().mockResolvedValue([]),
  listTags: vi.fn().mockResolvedValue([]),
}));

function seedPersisted(
  version: number,
  settings: Record<string, unknown> = {},
) {
  localStorage.setItem(
    "yapstack-settings",
    JSON.stringify({ state: { settings }, version }),
  );
}

/** Fresh store and command mocks, with macOS reporting `status`. */
async function launch(status: ScreenCapturePermissionDto) {
  const { commands } = await import("@/lib/tauri");
  const mocked = commands as unknown as Record<string, ReturnType<typeof vi.fn>>;
  mocked.backendReady = vi.fn().mockResolvedValue(true);
  mocked.checkScreenCapturePermission.mockResolvedValue({
    status: "ok",
    data: status,
  });
  const { useAppStore } = await import("./appStore");
  await useAppStore.getState().autoSetup();
  return { useAppStore, commands: mocked };
}

type Store = Awaited<ReturnType<typeof launch>>["useAppStore"];

async function startRecording(useAppStore: Store) {
  useAppStore.setState({
    captureStatus: {
      state: "Capturing",
      mic_active: true,
      system_audio_active: false,
      error_message: null,
      mic_device_name: null,
    },
  });
  await useAppStore.getState().createAndStartSession();
  useAppStore.setState({ activeSessionId: null });
}

function capturedSource(commands: Record<string, ReturnType<typeof vi.fn>>) {
  return commands.startCapture.mock.lastCall?.[1] as CaptureSourceDto;
}

function recordedSource(commands: Record<string, ReturnType<typeof vi.fn>>) {
  return commands.startLiveTranscription.mock.lastCall?.[0]
    .source as CaptureSourceDto;
}

beforeEach(() => {
  vi.resetModules();
  vi.clearAllMocks();
  localStorage.clear();
});

describe("Screen Recording permission at launch", () => {
  it("granted: Rewind and recordings keep system audio, nothing is requested", async () => {
    const { useAppStore, commands } = await launch("Granted");
    await startRecording(useAppStore);

    expect(capturedSource(commands)).toBe("Mixed");
    expect(recordedSource(commands)).toBe("Mixed");
    expect(commands.requestScreenCapturePermission).not.toHaveBeenCalled();
  });

  it("not yet decided: launch runs mic-only and asks only when a recording starts", async () => {
    const { useAppStore, commands } = await launch("NotDetermined");

    expect(commands.requestScreenCapturePermission).not.toHaveBeenCalled();
    expect(capturedSource(commands)).toBe("MicOnly");

    await startRecording(useAppStore);
    await startRecording(useAppStore);

    expect(commands.requestScreenCapturePermission).toHaveBeenCalledTimes(1);
    expect(recordedSource(commands)).toBe("MicOnly");
    expect(useAppStore.getState().settings.captureSource).toBe("Mixed");
    expect(useAppStore.getState().screenCapturePermission).toBe("Requested");
  });

  it("not yet decided: a mic-only user is never asked", async () => {
    seedPersisted(34, { captureSource: "MicOnly" });
    const { useAppStore, commands } = await launch("NotDetermined");
    await startRecording(useAppStore);

    expect(commands.requestScreenCapturePermission).not.toHaveBeenCalled();
    expect(recordedSource(commands)).toBe("MicOnly");
  });

  it("not yet decided: choosing a source with system audio asks once", async () => {
    seedPersisted(34, { captureSource: "MicOnly" });
    const { useAppStore, commands } = await launch("NotDetermined");

    useAppStore.getState().updateSettings({ captureSource: "Mixed" });
    useAppStore.getState().updateSettings({ captureSource: "SystemOnly" });

    expect(commands.requestScreenCapturePermission).toHaveBeenCalledTimes(1);
  });

  it("denied: never re-asks and runs mic-only without rewriting the preference", async () => {
    seedPersisted(34, {
      captureSource: "Mixed",
      screenCapturePermissionRequested: true,
    });
    const { useAppStore, commands } = await launch("NotDetermined");
    await startRecording(useAppStore);

    expect(useAppStore.getState().screenCapturePermission).toBe("Denied");
    expect(commands.requestScreenCapturePermission).not.toHaveBeenCalled();
    expect(capturedSource(commands)).toBe("MicOnly");
    expect(recordedSource(commands)).toBe("MicOnly");
    expect(useAppStore.getState().settings.captureSource).toBe("Mixed");
  });

  it("an upgrading user, asked on every earlier launch, counts as asked", async () => {
    seedPersisted(33, { captureSource: "Mixed" });
    const { useAppStore, commands } = await launch("NotDetermined");

    expect(useAppStore.getState().screenCapturePermission).toBe("Denied");
    expect(commands.requestScreenCapturePermission).not.toHaveBeenCalled();
  });

  it("off macOS: system audio needs no permission and capture is unchanged", async () => {
    const { useAppStore, commands } = await launch("Unavailable");
    await startRecording(useAppStore);

    expect(capturedSource(commands)).toBe("Mixed");
    expect(recordedSource(commands)).toBe("Mixed");
    expect(commands.requestScreenCapturePermission).not.toHaveBeenCalled();
  });
});
