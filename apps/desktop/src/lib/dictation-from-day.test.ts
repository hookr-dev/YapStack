import { beforeEach, describe, expect, it, vi } from "vitest";
import { DatabaseSync } from "node:sqlite";
import { listDictationHistoryFromDay } from "./db";

const { state } = vi.hoisted(() => ({ state: { db: null as DatabaseSync | null } }));

vi.mock("@/lib/db-backend", () => ({
  default: {
    load: vi.fn(async () => ({
      select: async (sql: string, params: unknown[] = []) =>
        state.db!.prepare(sql.replace(/\$(\d+)/g, "?$1")).all(...(params as never[])),
    })),
  },
}));
vi.mock("@/lib/tauri", () => ({ commands: {} }));

const DAY = { startUtc: "2026-12-01 06:00:00", endUtc: "2026-12-02 06:00:00" };

/** `count` rows a second apart, from `from` on. */
function add(prefix: string, from: string, count: number) {
  const insert = state.db!.prepare("INSERT INTO dictation_history VALUES (?, ?)");
  const start = Date.parse(`${from.replace(" ", "T")}Z`);
  for (let i = 0; i < count; i++) {
    const at = new Date(start + i * 1000).toISOString().slice(0, 19).replace("T", " ");
    insert.run(`${prefix}${i}`, at);
  }
}

beforeEach(() => {
  state.db = new DatabaseSync(":memory:");
  state.db.exec("CREATE TABLE dictation_history (id TEXT PRIMARY KEY, created_at TEXT)");
});

describe("listDictationHistoryFromDay", () => {
  it("leaves out later days, then fills up to 200 from earlier ones", async () => {
    add("later", DAY.endUtc, 300);
    add("day", DAY.startUtc, 50);
    add("earlier", "2026-11-20 12:00:00", 400);
    const ids = (await listDictationHistoryFromDay(DAY)).map((r) => r.id);
    expect(ids).toHaveLength(200);
    expect(ids[0]).toBe("day49");
    expect(ids[50]).toBe("earlier399");
  });

  it("keeps all of a day with more than 200", async () => {
    add("day", DAY.startUtc, 260);
    add("earlier", "2026-11-20 12:00:00", 5);
    const ids = (await listDictationHistoryFromDay(DAY)).map((r) => r.id);
    expect(ids).toHaveLength(260);
    expect(ids[259]).toBe("day0");
  });

  it("returns everything when there are fewer than 200", async () => {
    add("day", DAY.startUtc, 1);
    add("earlier", "2026-11-20 12:00:00", 5);
    expect(await listDictationHistoryFromDay(DAY)).toHaveLength(6);
  });
});
