import { describe, expect, it } from "vitest";
import { SETTINGS_INDEX, searchSettings } from "./settings-index";

const ids = (query: string) => searchSettings(query).map((e) => e.id);

describe("searchSettings", () => {
  it.each([
    ["parakeet", ["speech-details"]],
    ["whisper", ["speech-details"]],
    ["neural engine", ["speech-details"]],
    ["model download", ["speech-details"]],
    ["profile", ["providers", "models", "dictation-slot-ai", "insight-model"]],
    ["connection", ["providers", "sync", "agent-setup"]],
  ])("finds where %s lives now", (query, expected) => {
    expect(ids(query)).toEqual(expected);
  });

  it("finds the accelerator in Advanced", () => {
    expect(ids("accelerator")).toEqual(["speech-details", "diagnostics"]);
  });

  it("finds the speech model download and delete in Advanced", () => {
    for (const query of ["model download", "delete model", "transcription"]) {
      const [first] = searchSettings(query);
      expect(first).toMatchObject({ id: "speech-details", page: "advanced" });
    }
  });

  it("finds model settings in AI as well as the speech engine", () => {
    expect(ids("model")).toEqual(
      expect.arrayContaining(["models", "speech-details", "dictation-slot-ai", "insight-model"]),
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
