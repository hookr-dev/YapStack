import { describe, it, expect } from "vitest";
import failover from "@/test/fixtures/journal-failover.json";
import {
  formatJournalSession,
  groupJournalSessions,
  journalPhrase,
  type RecordingJournalEntry,
  type RecordingJournalEvent,
} from "./recording-journal";

function entry(
  session_id: string,
  ts_ms: number,
  elapsed_ms: number | null,
  event: RecordingJournalEvent,
): RecordingJournalEntry {
  return { session_id, ts_ms, elapsed_ms, event };
}

describe("recording journal", () => {
  it("tells the headphone-flap failover sequence in plain phrases", () => {
    // The same fixture the Rust replay of the failover test must produce.
    const events = failover as RecordingJournalEvent[];
    expect(events.map(journalPhrase)).toEqual([
      "Microphone switched to MacBook Pro Microphone",
      "Computer sound switched to MacBook Pro Speakers",
      "Microphone switched to AirPods Pro",
      "Computer sound stayed on MacBook Pro Speakers after a device change",
      "Microphone switched to MacBook Pro Microphone",
      "Computer sound stayed on MacBook Pro Speakers after a device change",
      "Microphone stayed on MacBook Pro Microphone after a device change",
      "Computer sound stayed on MacBook Pro Speakers after a device change",
    ]);
  });

  it("groups entries by session, newest session first", () => {
    const sessions = groupJournalSessions([
      entry("old", 1_000, 0, { kind: "started", source: "MicOnly", part_index: 0 }),
      entry("new", 9_000, 0, { kind: "started", source: "Mixed", part_index: 0 }),
      entry("old", 2_000, 65_000, { kind: "stopped", reason: "requested" }),
      entry("old", 50_000, null, { kind: "interrupted" }),
    ]);
    expect(sessions.map((s) => s.id)).toEqual(["new", "old"]);
    expect(sessions[1].entries).toHaveLength(3);
    expect(sessions[1].lengthMs).toBe(65_000);
  });

  it("copies the session id and one phrase per event", () => {
    const [session] = groupJournalSessions([
      entry("abc-123", 1_000, 0, { kind: "started", source: "Mixed", part_index: 0 }),
      entry("abc-123", 2_000, 1_000, {
        kind: "audio_saved",
        format: "mp3",
        seconds: 75,
        encode_ms: 2_200,
      }),
    ]);
    const text = formatJournalSession(session);
    expect(text.split("\n")[0]).toBe("Recording log · session abc-123");
    expect(text).toContain("Recording started (your mic + computer sound)");
    expect(text).toContain("Audio saved as MP3 (01:15, encoded in 2.2 s)");
  });
});
