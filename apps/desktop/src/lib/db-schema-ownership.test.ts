import { describe, it, expect, vi } from "vitest";

/**
 * The Rust migration list owns the whole local schema (ADR 0014): the renderer
 * sends queries only. A DDL statement here would be a second schema owner again.
 */

const { executeMock, selectMock } = vi.hoisted(() => ({
  executeMock: vi.fn().mockResolvedValue({ rowsAffected: 0 }),
  selectMock: vi.fn().mockResolvedValue([]),
}));

vi.mock("@/lib/db-backend", () => ({
  default: {
    load: vi.fn(async () => ({
      execute: executeMock,
      select: selectMock,
      search: vi.fn().mockResolvedValue({ hits: [], allWordsFirst: true }),
    })),
  },
}));

vi.mock("@/lib/tauri", () => ({
  commands: {
    backendReady: vi.fn().mockResolvedValue(true),
    logFrontend: vi.fn().mockResolvedValue(null),
  },
}));

const DDL = /^\s*(CREATE|ALTER|DROP)\b/i;

describe("renderer schema ownership", () => {
  it("issues no DDL on first load, reads, writes or search", async () => {
    const db = await import("@/lib/db");
    await db.listSessions();
    await db.createSession("s1", "MicOnly");
    await db.listSessionAudioParts("s1");
    await db.searchLibrary("revenue");
    await db.setChatContextModelRef("ctx", { kind: "openai", label: "OpenAI", model: "m" });
    await db.backfillChatContextModelRefs({});

    const statements = [...executeMock.mock.calls, ...selectMock.mock.calls].map(
      ([q]) => q as string,
    );
    expect(statements.length).toBeGreaterThan(0);
    expect(statements.filter((q) => DDL.test(q))).toEqual([]);
  });
});
