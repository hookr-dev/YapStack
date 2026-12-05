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
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("sonner", () => ({
  toast: { info: vi.fn(), error: vi.fn(), warning: vi.fn(), success: vi.fn() },
}));

beforeEach(() => {
  vi.resetModules();
  localStorage.clear();
});

describe("retiring the floating recording indicator", () => {
  it.each([false, true])(
    "drops a persisted showRecordingIndicator (%s) and keeps the other settings",
    async (shown) => {
      localStorage.setItem(
        "yapstack-settings",
        JSON.stringify({
          state: { settings: { showRecordingIndicator: shown, language: "de", hideText: true } },
          version: 33,
        }),
      );
      const { useAppStore } = await import("./appStore");
      const settings = useAppStore.getState().settings as unknown as Record<string, unknown>;
      expect(settings).not.toHaveProperty("showRecordingIndicator");
      expect(settings.language).toBe("de");
      expect(settings.hideText).toBe(true);

      const saved = JSON.parse(localStorage.getItem("yapstack-settings") ?? "{}");
      expect(saved.version).toBe(34);
      expect(saved.state.settings).not.toHaveProperty("showRecordingIndicator");
    },
  );
});
