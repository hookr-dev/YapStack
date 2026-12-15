import { describe, it, expect, vi, beforeEach } from "vitest";
import { DatabaseSync } from "node:sqlite";
import type { ModelRef } from "./ai";

/**
 * The `model_ref` backfill and the rename move, run against a real SQLite
 * database. The schema is chat_context_settings as Rust migrations v17 and v32
 * leave it (apps/desktop/src-tauri/src/db.rs).
 */

const { state } = vi.hoisted(() => ({
  state: { db: null as DatabaseSync | null, failOnUpdate: 0 },
}));

// `$1`-style placeholders become SQLite's numbered `?1`.
const numbered = (sql: string) => sql.replace(/\$(\d+)/g, "?$1");

vi.mock("@/lib/db-backend", () => ({
  default: {
    load: vi.fn(async () => ({
      execute: async (sql: string, params: unknown[] = []) => {
        if (state.failOnUpdate > 0 && sql.startsWith("UPDATE") && --state.failOnUpdate === 0) {
          throw new Error("interrupted");
        }
        const r = state.db!.prepare(numbered(sql)).run(...(params as never[]));
        return { rowsAffected: Number(r.changes) };
      },
      select: async (sql: string, params: unknown[] = []) =>
        state.db!.prepare(numbered(sql)).all(...(params as never[])),
    })),
  },
}));

vi.mock("@/lib/tauri", () => ({
  commands: {
    backendReady: vi.fn().mockResolvedValue(true),
    logFrontend: vi.fn().mockResolvedValue(null),
  },
}));

const FAST: ModelRef = { kind: "openai", label: "OpenAI", model: "gpt-fast" };
const LOCAL: ModelRef = { kind: "custom", label: "Ollama", model: "llama3" };

function freshDb() {
  const db = new DatabaseSync(":memory:");
  db.exec(`
    CREATE TABLE chat_context_settings (
      context_key TEXT PRIMARY KEY,
      profile_id  TEXT NULL,
      updated_at  TEXT NOT NULL
    );
    ALTER TABLE chat_context_settings ADD COLUMN model_ref TEXT NULL;
  `);
  const insert = db.prepare(
    "INSERT INTO chat_context_settings (context_key, profile_id, updated_at) VALUES (?, ?, 'now')",
  );
  insert.run("ctx-fast", "p-fast");
  insert.run("ctx-local", "p-local");
  insert.run("ctx-gone", "p-deleted");
  insert.run("ctx-default", null);
  return db;
}

function rows() {
  return state.db!
    .prepare("SELECT context_key, profile_id, model_ref FROM chat_context_settings ORDER BY context_key")
    .all();
}

const MAP = { "p-fast": FAST, "p-local": LOCAL };
const EXPECTED = [
  { context_key: "ctx-fast", profile_id: null, model_ref: JSON.stringify(FAST) },
  { context_key: "ctx-local", profile_id: null, model_ref: JSON.stringify(LOCAL) },
];

beforeEach(() => {
  vi.resetModules();
  state.db = freshDb();
  state.failOnUpdate = 0;
});

describe("chat_context_settings model_ref backfill", () => {
  it("translates known Profiles, drops unknown and empty rows", async () => {
    const db = await import("./db");
    await db.backfillChatContextModelRefs(MAP);
    expect(rows()).toEqual(EXPECTED);
    expect(await db.getChatContextModelRef("ctx-fast")).toEqual(FAST);
    expect(await db.getChatContextModelRef("ctx-gone")).toBeNull();
  });

  it("is idempotent", async () => {
    const db = await import("./db");
    await db.backfillChatContextModelRefs(MAP);
    await db.backfillChatContextModelRefs(MAP);
    expect(rows()).toEqual(EXPECTED);
  });

  it("finishes on the next run after an interruption", async () => {
    const db = await import("./db");
    state.failOnUpdate = 2;
    await expect(db.backfillChatContextModelRefs(MAP)).rejects.toThrow("interrupted");
    expect(rows()).not.toEqual(EXPECTED);
    await db.backfillChatContextModelRefs(MAP);
    expect(rows()).toEqual(EXPECTED);
  });
});

describe("chat_context_settings model refs", () => {
  it("writes, reads and clears an override", async () => {
    const db = await import("./db");
    await db.setChatContextModelRef("ctx-new", LOCAL);
    expect(await db.getChatContextModelRef("ctx-new")).toEqual(LOCAL);
    await db.clearChatContextModelRef("ctx-new");
    expect(await db.getChatContextModelRef("ctx-new")).toBeNull();
  });

  it("lists every chat's override", async () => {
    const db = await import("./db");
    await db.backfillChatContextModelRefs(MAP);
    expect(await db.listChatContextModelRefs()).toEqual([FAST, LOCAL]);
  });

  it("moves only the overrides that name a renamed provider", async () => {
    const db = await import("./db");
    await db.backfillChatContextModelRefs(MAP);
    await db.moveChatContextModelRefs(FAST, { kind: "openai", label: "OpenAI (home)" });
    expect(await db.getChatContextModelRef("ctx-fast")).toEqual({ ...FAST, label: "OpenAI (home)" });
    expect(await db.getChatContextModelRef("ctx-local")).toEqual(LOCAL);
  });
});
