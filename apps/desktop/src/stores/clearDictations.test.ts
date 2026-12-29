import { beforeEach, describe, expect, it, vi } from "vitest";
import { DatabaseSync } from "node:sqlite";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import type { RecordingFile } from "@/lib/types";

/** Deleting dictations and their audio, against a real SQLite database. */

const { state } = vi.hoisted(() => ({
  state: { db: null as DatabaseSync | null, undeletable: new Set<string>() },
}));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn(), dismiss: vi.fn() } }));
vi.mock("@/lib/tauri", () => {
  const mock = tauriCommandsMock();
  return { commands: { ...mock.commands, backendReady: vi.fn(async () => true) } };
});
vi.mock("@/lib/db-backend", () => {
  const numbered = (sql: string) => sql.replace(/\$(\d+)/g, "?$1");
  return {
    default: {
      load: async () => ({
        select: async (sql: string, params: unknown[] = []) =>
          state.db!.prepare(numbered(sql)).all(...(params as never[])),
        execute: async (sql: string, params: unknown[] = []) =>
          state.db!.prepare(numbered(sql)).run(...(params as never[])),
      }),
    },
  };
});

import { toast } from "sonner";
import { commands } from "@/lib/tauri";
import { useAppStore } from "./appStore";

const deleted: RecordingFile[] = [];
const rows = () =>
  state.db!.prepare("SELECT id FROM dictation_history ORDER BY id").all().map((r) => (r as { id: string }).id);
const store = () => useAppStore.getState();

function add(id: string, path: string | null, hoursAgo = 0) {
  state.db!
    .prepare("INSERT INTO dictation_history VALUES (?, datetime('2026-12-27', '-' || ? || ' hours'), ?)")
    .run(id, hoursAgo, path);
}

beforeEach(async () => {
  vi.clearAllMocks();
  deleted.length = 0;
  state.undeletable.clear();
  state.db = new DatabaseSync(":memory:");
  state.db.exec(`
    CREATE TABLE dictation_history (id TEXT PRIMARY KEY, created_at TEXT, wav_file_path TEXT);
    CREATE TABLE sessions (id TEXT PRIMARY KEY, wav_file_path TEXT);
    CREATE TABLE session_audio_parts (id TEXT PRIMARY KEY, file_path TEXT);
  `);
  vi.mocked(commands.deleteAudioFiles).mockImplementation(async (files) => {
    const left = files.map((f) => f.path).filter((path) => state.undeletable.has(path));
    deleted.push(...files.filter((f) => !left.includes(f.path)));
    return { status: "ok", data: left };
  });
});

describe("clearing the dictation history", () => {
  it("deletes the audio of every dictation, not only of the loaded ones", async () => {
    for (let i = 0; i < 650; i++) add(`d${i}`, i % 2 ? `/a/d${i}.wav` : null, i);
    await store().loadDictationHistory();
    expect(store().dictationHistory).toHaveLength(200);
    await store().clearDictationHistory();
    expect(deleted).toHaveLength(325);
    expect(deleted).toContainEqual({ owner_id: "d649", path: "/a/d649.wav" });
    expect(rows()).toEqual([]);
    expect(store().dictationHistory).toEqual([]);
    expect(toast.error).not.toHaveBeenCalled();
  });

  it("keeps a dictation whose audio is left behind, says so, and can try again", async () => {
    for (let i = 0; i < 300; i++) add(`d${i}`, `/a/d${i}.wav`, i);
    state.undeletable.add("/a/d3.wav").add("/a/d299.wav");
    await store().loadDictationHistory();
    await store().clearDictationHistory();
    expect(rows()).toEqual(["d299", "d3"]);
    expect(store().dictationHistory.map((d) => d.id)).toEqual(["d3", "d299"]);
    expect(toast.error).toHaveBeenCalledWith(
      "2 dictations were kept because their audio couldn't be deleted",
      expect.anything(),
    );
    state.undeletable.clear();
    await store().clearDictationHistory();
    expect(rows()).toEqual([]);
  });

  it("offers to delete the text alone", async () => {
    add("d1", "/gone-disk/d1.wav");
    state.undeletable.add("/gone-disk/d1.wav");
    await store().clearDictationHistory();
    const options = vi.mocked(toast.error).mock.calls[0]![1] as unknown as {
      action: { onClick: () => void };
    };
    options.action.onClick();
    await vi.waitFor(() => expect(rows()).toEqual([]));
  });

  it("leaves a dictation that arrives while it runs", async () => {
    add("d1", "/a/d1.wav");
    vi.mocked(commands.deleteAudioFiles).mockImplementationOnce(async () => {
      add("new", "/a/new.wav");
      return { status: "ok", data: [] };
    });
    await store().clearDictationHistory();
    expect(rows()).toEqual(["new"]);
  });

  it("never deletes a file that a session still uses", async () => {
    add("d1", "/a/d1.wav");
    add("d2", "/a/d2.wav");
    add("d3", "/a/d3.wav");
    state.db!.exec(`
      INSERT INTO session_audio_parts VALUES ('p', '/a/d1.wav');
      INSERT INTO sessions VALUES ('s', '/a/d2.wav'), ('no-audio', NULL);
    `);
    await store().clearDictationHistory();
    expect(deleted).toEqual([{ owner_id: "d3", path: "/a/d3.wav" }]);
    expect(rows()).toEqual([]);
  });

  it("deletes nothing when the audio can't be asked about", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    add("d1", "/a/d1.wav");
    vi.mocked(commands.deleteAudioFiles).mockResolvedValueOnce({
      status: "error",
      error: { kind: "Internal", message: "no" },
    });
    await store().clearDictationHistory();
    expect(rows()).toEqual(["d1"]);
    expect(toast.error).toHaveBeenCalled();
  });
});

describe("deleting one dictation", () => {
  it("deletes its audio and leaves the others", async () => {
    add("d1", "/a/d1.wav");
    add("d2", "/a/d2.wav");
    await store().deleteDictationHistoryEntry("d1");
    expect(deleted).toEqual([{ owner_id: "d1", path: "/a/d1.wav" }]);
    expect(rows()).toEqual(["d2"]);
  });

  it("keeps it when its audio is left behind", async () => {
    add("d1", "/a/d1.wav");
    state.undeletable.add("/a/d1.wav");
    await store().deleteDictationHistoryEntry("d1");
    expect(rows()).toEqual(["d1"]);
    expect(toast.error).toHaveBeenCalledWith(
      "A dictation was kept because its audio couldn't be deleted",
      expect.anything(),
    );
  });

  it("keeps a file that another dictation uses", async () => {
    add("d1", "/a/d1.wav");
    add("d2", "/a/d1.wav");
    await store().deleteDictationHistoryEntry("d1");
    expect(deleted).toEqual([]);
    expect(rows()).toEqual(["d2"]);
  });
});

describe("the notice about kept dictations", () => {
  const NOTICE = "dictation-audio-cleanup";

  beforeEach(async () => {
    add("d1", "/a/d1.wav");
    add("d2", "/a/d2.wav");
    state.undeletable.add("/a/d1.wav").add("/a/d2.wav");
    await store().clearDictationHistory();
    expect(toast.error).toHaveBeenCalledWith(expect.any(String), expect.objectContaining({ id: NOTICE }));
    vi.mocked(toast.dismiss).mockClear();
    state.undeletable.clear();
  });

  it("goes when clearing again deletes them", async () => {
    await store().clearDictationHistory();
    expect(rows()).toEqual([]);
    expect(toast.dismiss).toHaveBeenCalledWith(NOTICE);
  });

  it("stays until the last of them is deleted", async () => {
    add("other", null);
    await store().deleteDictationHistoryEntry("other");
    await store().deleteDictationHistoryEntry("d1");
    expect(toast.dismiss).not.toHaveBeenCalled();
    await store().deleteDictationHistoryEntry("d2");
    expect(toast.dismiss).toHaveBeenCalledWith(NOTICE);
  });

  it("stays when they are kept again", async () => {
    state.undeletable.add("/a/d1.wav");
    await store().clearDictationHistory();
    expect(rows()).toEqual(["d1"]);
    expect(toast.dismiss).not.toHaveBeenCalled();
  });
});
