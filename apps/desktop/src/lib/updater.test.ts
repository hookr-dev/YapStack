import { beforeEach, describe, expect, it, vi } from "vitest";
import { check } from "@tauri-apps/plugin-updater";
import { downloadUpdate } from "./updater";

vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));

function release(version: string) {
  return { version, body: undefined, download: vi.fn().mockResolvedValue(undefined) };
}

describe("downloadUpdate", () => {
  beforeEach(() => vi.mocked(check).mockReset());

  it("downloads a version once, and a newer one when it ships", async () => {
    const first = release("2.0.0");
    const again = release("2.0.0");
    const newer = release("2.1.0");
    for (const update of [first, again, newer]) {
      vi.mocked(check).mockResolvedValueOnce(update as never);
      expect(await downloadUpdate()).toEqual({ version: update.version, body: undefined });
    }
    expect(first.download).toHaveBeenCalledTimes(1);
    expect(again.download).not.toHaveBeenCalled();
    expect(newer.download).toHaveBeenCalledTimes(1);
  });
});
