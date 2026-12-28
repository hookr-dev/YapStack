import { beforeEach, describe, expect, it, vi } from "vitest";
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
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));
vi.mock("@/lib/db", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/db")>()),
  listSessionAudioParts: vi.fn(async () => [{ file_path: "/audio/s1.0.mp3" }]),
  deleteSession: vi.fn(async () => {}),
  listSessions: vi.fn(async () => []),
}));

import { toast } from "sonner";
import { commands } from "@/lib/tauri";
import { useAppStore } from "./appStore";

describe("deleting a note's recording", () => {
  beforeEach(() => vi.clearAllMocks());

  it("names the note each file belongs to", async () => {
    await useAppStore.getState().deleteSession("s1");
    expect(commands.deleteAudioFiles).toHaveBeenCalledWith([
      { owner_id: "s1", path: "/audio/s1.0.mp3" },
    ]);
    expect(toast.error).not.toHaveBeenCalled();
  });

  it("says when a recording is left behind", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.mocked(commands.deleteAudioFiles).mockResolvedValueOnce({
      status: "ok",
      data: ["/audio/s1.0.mp3"],
    });
    await useAppStore.getState().deleteSession("s1");
    expect(toast.error).toHaveBeenCalledWith(
      "Some audio files were not deleted",
      expect.anything(),
    );
  });
});
