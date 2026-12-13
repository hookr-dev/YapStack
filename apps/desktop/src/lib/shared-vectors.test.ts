import { describe, expect, it } from "vitest";
import { toFts5Match } from "./db";
import { resolveSpeakerLabel } from "./speakers";

// The Rust library reader (crates/yapstack-library) tests against the same
// files, so the two implementations can't drift apart.
const vectors = import.meta.glob<unknown[]>("../../../../crates/yapstack-library/vectors/*.json", {
  eager: true,
  import: "default",
});

function load<T>(name: string): T[] {
  const entry = Object.entries(vectors).find(([path]) => path.endsWith(`/${name}`));
  if (!entry) throw new Error(`missing vector file ${name}`);
  return entry[1] as T[];
}

describe("shared FTS match vectors", () => {
  const cases = load<{ query: string; match: string | null }>("fts_match.json");

  it("loads the cases", () => {
    expect(cases.length).toBeGreaterThanOrEqual(10);
  });

  it.each(cases)("$query", ({ query, match }) => {
    expect(toFts5Match(query)).toBe(match);
  });
});

describe("shared speaker label vectors", () => {
  const cases = load<{ source: "Mic" | "System"; speaker_id: number | null; label: string }>(
    "speaker_labels.json",
  );

  it("loads the cases", () => {
    expect(cases.length).toBeGreaterThanOrEqual(6);
  });

  it.each(cases)("$source / $speaker_id", ({ source, speaker_id, label }) => {
    expect(resolveSpeakerLabel({ source, speaker_id }, undefined, "human")).toBe(label);
  });
});
