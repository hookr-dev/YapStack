import { describe, expect, it } from "vitest";
import { SETTINGS_INDEX, searchSettings } from "./settings-index";

const ids = (query: string) => searchSettings(query).map((e) => e.id);

describe("searchSettings", () => {
  it.each([
    ["parakeet", ["speech-flow", "speech-details"]],
    ["whisper", ["speech-flow", "speech-details"]],
    ["neural engine", ["speech-flow", "speech-details"]],
    ["vad", ["speech-flow"]],
    ["profile", ["providers", "models", "dictation-slot-ai", "insight-model"]],
    ["connection", ["providers", "sync", "agent-setup"]],
  ])("finds where %s lives now", (query, expected) => {
    expect(ids(query)).toEqual(expected);
  });

  it("finds the accelerator on Transcription and in Advanced", () => {
    expect(ids("accelerator")).toEqual(["speech-flow", "diagnostics", "speech-details"]);
  });

  it("finds model settings in AI as well as the speech engine", () => {
    expect(ids("model")).toEqual(
      expect.arrayContaining(["models", "speech-flow", "speech-details", "dictation-slot-ai", "insight-model"]),
    );
  });

  it("ranks a title match above a synonym match", () => {
    expect(ids("models")[0]).toBe("models");
    expect(ids("mic")[0]).toBe("mic-boost");
  });

  it("ignores case and accents", () => {
    expect(ids("RÉTROACTIVE")).toEqual(["buffer-size"]);
  });

  it("returns nothing for an empty query", () => {
    expect(ids("   ")).toEqual([]);
  });

  it("gives every row a unique id", () => {
    const all = SETTINGS_INDEX.map((e) => e.id);
    expect(new Set(all).size).toBe(all.length);
  });
});
