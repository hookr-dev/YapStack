import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { assembleDictationContext, assembleSessionCandidates } from "./ai";
import type { DbDictationHistory } from "./db";

// Six hours behind UTC, so these evenings are already the next day in the database.
beforeEach(() => vi.stubEnv("TZ", "America/Chicago"));
afterEach(() => vi.unstubAllEnvs());

describe("times given to the AI", () => {
  it("puts a dictation at the user's local day and hour", () => {
    const entry: DbDictationHistory = {
      id: "d1",
      slot_id: "1",
      slot_name: "Dictate",
      input_text: "hello",
      output_text: "hello",
      ai_enabled: 0,
      ai_prompt: null,
      output_action: "paste",
      wav_file_path: null,
      wav_duration_seconds: 4,
      session_id: null,
      created_at: "2026-12-05 03:15:00",
    };
    const spoken = new Date(Date.UTC(2026, 11, 5, 3, 15));
    const day = spoken.toLocaleDateString(undefined, { month: "short", day: "numeric" });
    const time = spoken.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
    expect(spoken.getDate()).toBe(4);
    expect(assembleDictationContext([entry])).toContain(`(${day} · ${time} · 4s)`);
  });

  it("dates a session by the user's local day", () => {
    const spoken = new Date(Date.UTC(2026, 11, 5, 3, 15));
    expect(
      assembleSessionCandidates([
        { id: "s1", title: "Call", date: "2026-12-05 03:15:00", folderPath: null },
      ]),
    ).toContain(`date=${spoken.toLocaleDateString()}`);
  });
});
