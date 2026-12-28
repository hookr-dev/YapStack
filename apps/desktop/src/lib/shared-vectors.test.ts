import { afterEach, describe, expect, it, vi } from "vitest";
import { isVisibleSegment } from "./ai";
import type { DbSegment } from "./db";
import { isSegmentHidden } from "./segment-visibility";
import { resolveSpeakerLabel } from "./speakers";

// The Rust crates test against the same files, so the two implementations can't
// drift apart.
const vectors = import.meta.glob<unknown[]>(
  [
    "../../../../crates/yapstack-library/vectors/*.json",
    "../../../../crates/yapstack-schema/vectors/*.json",
  ],
  { eager: true, import: "default" },
);

function load<T>(name: string): T[] {
  const entry = Object.entries(vectors).find(([path]) => path.endsWith(`/${name}`));
  if (!entry) throw new Error(`missing vector file ${name}`);
  return entry[1] as T[];
}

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

describe("shared device types", () => {
  afterEach(() => vi.unstubAllGlobals());

  it.each([
    ["Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15", "mac"],
    ["Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36", "windows"],
  ])("%s is %s", async (userAgent, type) => {
    vi.stubGlobal("navigator", { userAgent });
    vi.resetModules();
    const { thisDeviceType } = await import("./device-type");
    expect(thisDeviceType).toBe(type);
    expect(load<string>("device_types.json")).toContain(type);
  });
});

describe("shared visible segment vectors", () => {
  const cases = load<
    Pick<DbSegment, "deleted_at" | "hidden" | "auto_hidden_by" | "keep_visible"> & {
      visible: boolean;
    }
  >("visible_segments.json");

  it("loads every state", () => {
    expect(cases).toHaveLength(24);
  });

  it.each(cases)("%o", ({ visible, ...state }) => {
    expect(isVisibleSegment(state as DbSegment)).toBe(visible);
    if (!state.deleted_at) expect(isSegmentHidden(state)).toBe(!visible);
  });
});
