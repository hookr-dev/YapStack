import { beforeEach, describe, expect, it, vi } from "vitest";
import { tauriCommandsMock } from "@/test/tauri-mocks";

vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@tauri-apps/plugin-opener", () => ({ revealItemInDir: vi.fn() }));
vi.mock("sonner", () => ({ toast: { error: vi.fn() } }));

import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { toast } from "sonner";
import { commands } from "@/lib/tauri";
import { revealRecording } from "./reveal-file";

describe("revealRecording", () => {
  beforeEach(() => vi.clearAllMocks());

  it("reveals a recording in a recording folder", async () => {
    vi.mocked(commands.audioFilesExist).mockResolvedValue([true]);
    await revealRecording("/audio/s.0.wav");
    expect(revealItemInDir).toHaveBeenCalledWith("/audio/s.0.wav");
  });

  it("doesn't reveal a file outside the recording folders", async () => {
    vi.mocked(commands.audioFilesExist).mockResolvedValue([false]);
    await revealRecording("/elsewhere/s.0.wav");
    expect(revealItemInDir).not.toHaveBeenCalled();
    expect(toast.error).toHaveBeenCalled();
  });
});
