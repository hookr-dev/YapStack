import { DatabaseSync } from "node:sqlite";
import { describe, it, expect, vi, beforeEach } from "vitest";

// Capturing db-backend mock: record every execute(query, values) so we can assert
// the recording_device_id attribution reaches the SQL (LIVE_SESSION_STATE D2).
const { executeMock, selectMock } = vi.hoisted(() => ({
  executeMock: vi.fn().mockResolvedValue({ rowsAffected: 1 }),
  selectMock: vi.fn().mockResolvedValue([]),
}));

vi.mock("@/lib/db-backend", () => ({
  default: {
    load: vi.fn().mockResolvedValue({
      execute: executeMock,
      select: selectMock,
    }),
  },
}));

vi.mock("@/lib/device-type", () => ({ thisDeviceType: "windows" }));

import {
  createSession,
  insertDictationHistory,
  markSessionRecording,
  markSessionCompleted,
  listSessions,
  setSegmentsHidden,
  type DbSession,
} from "@/lib/db";
import { isSegmentHidden, withoutHiddenByApp } from "@/lib/segment-visibility";

function lastCall() {
  return executeMock.mock.calls[executeMock.mock.calls.length - 1];
}

describe("createSession attribution (LIVE_SESSION_STATE D2)", () => {
  beforeEach(() => executeMock.mockClear());

  it("stamps the device fingerprint into recording_device_id", async () => {
    await createSession("s1", "MicOnly", "AAAABBBBCCCCDDDD");
    const [query, values] = lastCall();
    expect(query).toContain("recording_device_id");
    expect(values).toEqual(["s1", "MicOnly", "AAAABBBBCCCCDDDD", "windows"]);
  });

  it("without sync has no fingerprint, and still says what kind of device it was", async () => {
    await createSession("s2", "MicOnly");
    const [, values] = lastCall();
    expect(values).toEqual(["s2", "MicOnly", null, "windows"]);
  });
});

describe("insertDictationHistory", () => {
  it("saves the length and the kind of device it was made on", async () => {
    await insertDictationHistory({
      id: "d1",
      slot_id: "1",
      slot_name: "Dictate",
      input_text: "um hi",
      output_text: "Hi.",
      ai_enabled: 0,
      ai_prompt: null,
      output_action: "paste",
      wav_file_path: null,
      wav_duration_seconds: 4.5,
      session_id: null,
    });
    const [query, values] = lastCall();
    const db = new DatabaseSync(":memory:");
    db.exec(`CREATE TABLE dictation_history (id, slot_id, slot_name, input_text, output_text,
      ai_enabled, ai_prompt, output_action, wav_file_path, wav_duration_seconds, session_id,
      recording_device_type)`);
    db.prepare(query).run(Object.fromEntries(values.map((v: unknown, i: number) => [`$${i + 1}`, v])));
    expect(db.prepare("SELECT * FROM dictation_history").all()[0]).toMatchObject({
      id: "d1",
      wav_duration_seconds: 4.5,
      session_id: null,
      recording_device_type: "windows",
    });
  });
});

describe("markSessionRecording re-attribution (LIVE_SESSION_STATE D2)", () => {
  beforeEach(() => executeMock.mockClear());

  it("re-stamps the resuming device's fingerprint", async () => {
    await markSessionRecording("s3", "EEEEFFFFGGGGHHHH");
    const [query, values] = lastCall();
    expect(query).toContain("recording_device_id = $2");
    expect(values).toEqual(["s3", "EEEEFFFFGGGGHHHH"]);
  });

  it("writes NULL when sync is not configured", async () => {
    await markSessionRecording("s4");
    const [, values] = lastCall();
    expect(values).toEqual(["s4", null]);
  });
});

describe("markSessionCompleted escape hatch (LIVE_SESSION_STATE Q1)", () => {
  beforeEach(() => executeMock.mockClear());

  it("is a plain LWW status flip: status + updated_at only, id-bound", async () => {
    await markSessionCompleted("s5");
    const [query, values] = lastCall();
    expect(query).toContain("status = 'completed'");
    expect(query).toContain("updated_at = datetime('now')");
    expect(query).toContain("WHERE id = $1");
    expect(values).toEqual(["s5"]);
  });

  it("does NOT recompute totals (no destructive duration/total_segments rewrite)", async () => {
    // A non-owner must not derive totals from partial synced data — unlike
    // completeSession, this write leaves duration_seconds/total_segments untouched
    // so the real recorder's completeSession rewrite wins by LWW.
    await markSessionCompleted("s6");
    const [query] = lastCall();
    expect(query).not.toContain("duration_seconds");
    expect(query).not.toContain("total_segments");
    expect(query).not.toMatch(/SUM\(/i);
  });
});

describe("hiding segments (ADR 0016)", () => {
  const states = [
    { hidden: 0, auto_hidden_by: null, keep_visible: null },
    { hidden: 0, auto_hidden_by: "duplicate:x", keep_visible: null },
    { hidden: 0, auto_hidden_by: "duplicate:x", keep_visible: 1 },
    { hidden: 1, auto_hidden_by: "duplicate:x", keep_visible: null },
    { hidden: 1, auto_hidden_by: null, keep_visible: null },
  ];

  /** Runs what `write` sent against a row in `state`. */
  async function after(state: (typeof states)[number], write: () => Promise<void>) {
    executeMock.mockClear();
    await write();
    const [query, values] = lastCall();
    const db = new DatabaseSync(":memory:");
    db.exec("CREATE TABLE segments (id TEXT, hidden INTEGER, auto_hidden_by TEXT, keep_visible INTEGER)");
    db.prepare("INSERT INTO segments VALUES ('a', ?, ?, ?)").run(
      state.hidden,
      state.auto_hidden_by,
      state.keep_visible,
    );
    db.prepare(query.replace(/\$(\d+)/g, "?$1")).run(...values);
    const [row] = db.prepare("SELECT hidden, auto_hidden_by, keep_visible FROM segments").all();
    return row as typeof state;
  }

  it.each(states)("never writes the app's mark, and does what was asked: %o", async (state) => {
    const hidden = await after(state, () => setSegmentsHidden(["a"], true));
    expect(isSegmentHidden(hidden)).toBe(true);
    const shown = await after(state, () => setSegmentsHidden(["a"], false));
    expect(isSegmentHidden(shown)).toBe(false);
    expect(shown.keep_visible).toBe(1);
    for (const row of [hidden, shown]) {
      expect(row.auto_hidden_by).toBe(state.auto_hidden_by);
    }
  });
});

describe("a listed session's line count", () => {
  it("is what its transcript shows", async () => {
    selectMock.mockClear();
    await listSessions();
    const db = new DatabaseSync(":memory:");
    db.exec(`CREATE TABLE sessions (id TEXT, created_at TEXT, total_segments INTEGER);
      CREATE TABLE segments (id INTEGER PRIMARY KEY, session_id TEXT, text TEXT, deleted_at TEXT,
        hidden INTEGER, auto_hidden_by TEXT, keep_visible INTEGER);
      INSERT INTO sessions VALUES ('s', '', 99), ('empty', '', 99);`);
    const add = db.prepare(
      "INSERT INTO segments (session_id, text, deleted_at, hidden, auto_hidden_by, keep_visible) VALUES ('s', ?, ?, ?, ?, ?)",
    );
    for (const text of ["words", " \n"])
      for (const deleted of [null, "2026-01-01"])
        for (const hidden of [0, 1])
          for (const by of [null, "duplicate:x"])
            for (const keep of [null, 0, 1]) add.run(text, deleted, hidden, by, keep);
    const rows = db.prepare("SELECT * FROM segments WHERE deleted_at IS NULL").all();
    const shown = withoutHiddenByApp(rows as never).filter((s) => s.text.trim() !== "");

    const listed = db.prepare(selectMock.mock.calls[0][0]).all() as unknown as DbSession[];
    expect(shown.length).toBeGreaterThan(0);
    expect(listed.map((s) => [s.id, s.shown_segments])).toEqual([
      ["s", shown.length],
      ["empty", 0],
    ]);
  });
});
