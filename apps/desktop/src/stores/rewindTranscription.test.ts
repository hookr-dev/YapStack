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

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/api/app", () => ({ getVersion: vi.fn().mockResolvedValue("1.0.0") }));
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("sonner", () => ({
  toast: { info: vi.fn(), error: vi.fn(), warning: vi.fn(), success: vi.fn() },
}));

import { useAppStore } from "./appStore";
import { commands } from "@/lib/tauri";

const CAPTURING = {
  state: "Capturing",
  mic_active: true,
  system_audio_active: true,
} as const;

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({
    enginePhase: "idle",
    captureStatus: null,
    activeSessionId: null,
    creatingSession: false,
  });
});

describe("Rewind keeps sound in memory and transcribes nothing", () => {
  it("starts capture at launch without starting transcription", async () => {
    const mocked = commands as unknown as Record<string, ReturnType<typeof vi.fn>>;
    mocked.backendReady = vi.fn().mockResolvedValue(true);
    mocked.getRecommendedParakeetVariant = vi
      .fn()
      .mockResolvedValue({ status: "ok", data: "TdtV3Int8" });
    mocked.getParakeetModels = vi.fn().mockResolvedValue({
      status: "ok",
      data: [{ variant: "TdtV3Int8", downloaded: true, display_name: "", approximate_size_bytes: 1 }],
    });
    await useAppStore.getState().autoSetup();

    expect(commands.startCapture).toHaveBeenCalled();
    expect(useAppStore.getState().enginePhase).toBe("ready");
    expect(commands.startLiveTranscription).not.toHaveBeenCalled();
  });

  it("restarts Rewind on a settings change without starting transcription", async () => {
    useAppStore.setState({
      enginePhase: "ready",
      captureStatus: { ...useAppStore.getState().captureStatus, ...CAPTURING } as never,
    });
    const { updateSettings } = useAppStore.getState();
    updateSettings({ bufferMaxSeconds: 600 });
    updateSettings({ captureSource: "MicOnly" });

    await vi.waitFor(() =>
      expect(commands.startCapture).toHaveBeenCalledWith(null, "MicOnly", 600),
    );
    expect(commands.startLiveTranscription).not.toHaveBeenCalled();
  });
});
