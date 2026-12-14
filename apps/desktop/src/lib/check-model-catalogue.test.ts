import { describe, expect, it } from "vitest";
import catalogue from "./model-catalogue.json";
// @ts-expect-error -- a plain Node script, without types.
import { findings } from "../../../../scripts/check-model-catalogue.mjs";

type Api = Record<string, { models: Record<string, { status?: string; release_date?: string }> }>;

const KEYS = { openai: "openai", anthropic: "anthropic", gemini: "google", openrouter: "openrouter" } as const;

/** An API answer that lists exactly the catalogue's current ids. */
function upToDate(): Api {
  return Object.fromEntries(
    Object.entries(KEYS).map(([kind, key]) => [
      key,
      { models: Object.fromEntries(catalogue.kinds[kind as keyof typeof KEYS].families.map((f) => [f.current, {}])) },
    ]),
  );
}

describe("check-model-catalogue", () => {
  it("finds nothing when every current id is the newest", () => {
    expect(findings(catalogue, upToDate())).toEqual([]);
  });

  it("reports newer versions by number, but not specialist variants or deprecated models", () => {
    const api = upToDate();
    api.openai!.models["gpt-6.10-sol"] = { release_date: "2027-01-05" };
    api.openai!.models["gpt-9-luna-healthcare"] = {};
    api.anthropic!.models["claude-opus-6-20270101"] = { status: "deprecated" };
    expect(findings(catalogue, api)).toEqual([
      "openai: GPT Sol: `gpt-6.10-sol` is newer than `gpt-6.2-sol` (released 2027-01-05).",
    ]);
  });

  it("reports current ids that are gone or deprecated, families it can't find, and missing providers", () => {
    const api = upToDate();
    api.openai!.models["gpt-6-luna"] = { status: "deprecated" };
    delete api.openai!.models["gpt-6.2-sol"];
    api.openai!.models["gpt-6-sol"] = {};
    delete api.google!.models["gemini-4-neon"];
    delete api.openrouter;
    const lines: string[] = findings(catalogue, api);
    expect(lines).toHaveLength(4);
    expect(lines[0]).toContain("`gpt-6-luna` is deprecated");
    expect(lines[1]).toContain("`gpt-6.2-sol` isn't listed");
    expect(lines[2]).toContain("gemini: Gemini Neon: no model matches");
    expect(lines[3]).toContain('no models under "openrouter"');
  });
});
