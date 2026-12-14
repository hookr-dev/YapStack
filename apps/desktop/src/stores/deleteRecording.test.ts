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
  getDictationHistoryEntry: vi.fn(async (id: string) => ({ id, wav_file_path: `/audio/${id}.wav` })),
  deleteDictationHistoryEntry: vi.fn(async () => {}),
  clearDictationHistory: vi.fn(async () => {}),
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
      status: "error",
      error: { kind: "Internal", message: "failed to delete 1 audio file(s)" },
    });
    await useAppStore.getState().deleteSession("s1");
    expect(toast.error).toHaveBeenCalledWith(
      "Some audio files were not deleted",
      expect.anything(),
    );
  });

  it("names the dictation a recording belongs to", async () => {
    await useAppStore.getState().deleteDictationHistoryEntry("d1");
    expect(commands.deleteAudioFiles).toHaveBeenCalledWith([
      { owner_id: "d1", path: "/audio/d1.wav" },
    ]);
  });

  it("names each dictation when the history is cleared", async () => {
    useAppStore.setState({
      dictationHistory: [
        { id: "d1", wav_file_path: "/audio/d1.wav" },
        { id: "d2", wav_file_path: null },
        { id: "d3", wav_file_path: "/audio/d3.mp3" },
      ] as never,
    });
    await useAppStore.getState().clearDictationHistory();
    expect(commands.deleteAudioFiles).toHaveBeenCalledWith([
      { owner_id: "d1", path: "/audio/d1.wav" },
      { owner_id: "d3", path: "/audio/d3.mp3" },
    ]);
  });
});
