import { describe, expect, it } from "vitest";
import type { AIProviderKind } from "./ai";
import {
  catalogueFor,
  defaultModelFor,
  isTextModel,
  modelDisplayName,
  pickerSections,
  rankModels,
  type ModelGroup,
  type SearchEntry,
} from "./model-catalogue";
import data from "./model-catalogue.json";
import vectors from "./model-catalogue-vectors.json";
import { OPENAI_LIKE_MODELS } from "@/test/fixtures/openai-like-models";

type ClassifyCase = {
  name: string;
  kind: AIProviderKind;
  availableModels: string[] | null;
  customModels?: string[];
  hiddenModels?: string[];
  expect: { models: [string, ModelGroup][]; hidden: [string, ModelGroup][]; notText: string[]; default: string | null };
};

type ListCase<Expect> = {
  name: string;
  kind: AIProviderKind;
  availableModels: string[] | null;
  hiddenModels?: string[];
  expect: Expect;
};
type SectionsCase = ListCase<[string, boolean, string[]][]> & { current: string | null; recents: string[] };

const listOf = (c: ListCase<unknown>) => catalogueFor({ ...c, availableModels: c.availableModels ?? undefined });

describe("model catalogue vectors (shared with the iPhone)", () => {
  for (const c of vectors.classify as unknown as ClassifyCase[]) {
    it(c.name, () => {
      const catalogue = catalogueFor({
        kind: c.kind,
        availableModels: c.availableModels ?? undefined,
        customModels: c.customModels,
        hiddenModels: c.hiddenModels,
      });
      expect(catalogue.models.map((m) => [m.id, m.group])).toEqual(c.expect.models);
      expect(catalogue.hidden.map((m) => [m.id, m.group])).toEqual(c.expect.hidden);
      expect(catalogue.notText).toEqual(c.expect.notText);
      expect(defaultModelFor(catalogue)).toBe(c.expect.default);
    });
  }

  for (const c of vectors.families as unknown as ListCase<[string, string, string][]>[]) {
    it(`families: ${c.name}`, () => {
      const recommended = listOf(c).models.filter((m) => m.group === "recommended");
      expect(recommended.map((m) => [m.id, m.name, m.role])).toEqual(c.expect);
    });
  }

  for (const c of vectors.names) {
    it(`names ${c.id}`, () => {
      expect(modelDisplayName(c.kind as AIProviderKind, c.id)).toBe(c.expect);
    });
  }

  for (const c of vectors.sections as unknown as SectionsCase[]) {
    it(`sections: ${c.name}`, () => {
      const sections = pickerSections(c.kind, listOf(c), c);
      expect(sections.map((s) => [s.key, s.collapsed, s.models.map((m) => m.id)])).toEqual(c.expect);
    });
  }

  for (const c of vectors.search.cases) {
    it(`search "${c.query}"`, () => {
      const entries = vectors.search.entries as SearchEntry[];
      expect(rankModels(c.query, entries).map((e) => e.id)).toEqual(c.expect);
    });
  }
});

describe("the catalogue file", () => {
  it("names every family's current id, and has a default family wherever it has families", () => {
    for (const [kind, { families }] of Object.entries(data.kinds)) {
      for (const family of families) {
        const never = catalogueFor({ kind: kind as AIProviderKind });
        const entry = never.models.find((m) => m.id === family.current);
        expect(entry?.name).not.toBe(family.current);
      }
      if (families.length > 0) {
        expect(families.filter((f) => "isDefault" in f && f.isDefault)).toHaveLength(1);
      }
    }
  });
});

describe("an OpenAI-sized list", () => {
  const catalogue = catalogueFor({ kind: "openai", availableModels: OPENAI_LIKE_MODELS });
  const upFront = catalogue.models.filter((m) => m.group === "recommended");

  it("offers a handful up front and folds the rest", () => {
    expect(OPENAI_LIKE_MODELS.length).toBeGreaterThanOrEqual(100);
    expect(upFront.map((m) => m.name)).toEqual(["GPT-6 Luna", "GPT-6.1 Terra", "GPT-6.2 Sol", "GPT-6.2 Astra"]);
    expect(catalogue.models.filter((m) => m.group === "older").length).toBeGreaterThan(30);
  });

  it("lists Older models newest first, not alphabetically", () => {
    const older = catalogue.models.filter((m) => m.group === "older").map((m) => m.id);
    expect(older.slice(0, 3)).toEqual(["gpt-6.1-sol", "gpt-6-sol", "gpt-6-astra"]);
    expect(older.indexOf("gpt-5.4")).toBeLessThan(older.indexOf("gpt-4o"));
    expect(older.indexOf("gpt-4o-2024-11-20")).toBeLessThan(older.indexOf("gpt-4o-2024-08-06"));
    expect(older[older.length - 1]).toBe("gpt-3.5-turbo-0125");
    expect(older).not.toEqual([...older].sort());
  });

  it("never offers a model that can't write text", () => {
    const offered = catalogue.models.map((m) => m.id);
    for (const id of ["text-embedding-3-large", "tts-1-hd", "whisper-1", "dall-e-3", "gpt-image-1",
      "omni-moderation-latest", "gpt-realtime", "gpt-audio", "gpt-4o-mini-transcribe", "gpt-5-codex",
      "o3-pro", "sora-2", "computer-use-preview", "gpt-live-1"]) {
      expect(offered).not.toContain(id);
      expect(catalogue.notText).toContain(id);
    }
  });

  it("puts every dated snapshot in Older", () => {
    const dated = catalogue.models.filter((m) => /-(\d{4}-\d{2}-\d{2}|\d{8}|\d{4})$/.test(m.id));
    expect(dated.length).toBeGreaterThan(10);
    expect(dated.every((m) => m.group === "older")).toBe(true);
  });
});

describe("text filtering", () => {
  it("filters non-text models for every kind, and kind rules only for their kind", () => {
    expect(isTextModel("ollama", "nomic-embed-text")).toBe(false);
    expect(isTextModel("lmstudio", "whisper-large-v3")).toBe(false);
    expect(isTextModel("openai", "gpt-5.4-pro")).toBe(false);
    expect(isTextModel("openrouter", "google/gemini-2.5-pro")).toBe(true);
    expect(isTextModel("custom", "my-search-model")).toBe(true);
    // Search models answer on Chat Completions, so they are offered (folded), not left out.
    expect(isTextModel("openai", "gpt-4o-search-preview")).toBe(true);
    // OpenRouter serves -pro variants on its chat endpoint; its :batch ids are Batch API only.
    expect(isTextModel("openrouter", "openai/gpt-6-luna-pro")).toBe(true);
    expect(isTextModel("openrouter", "openai/gpt-6-luna:batch")).toBe(false);
  });
});
