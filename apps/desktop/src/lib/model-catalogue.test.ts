import { describe, expect, it } from "vitest";
import type { AIProviderKind } from "./ai";
import {
  catalogueFor,
  defaultModelFor,
  isTextModel,
  modelDisplayName,
  rankModels,
  type ModelGroup,
  type SearchEntry,
} from "./model-catalogue";
import vectors from "./model-catalogue-vectors.json";
import { OPENAI_LIKE_MODELS } from "@/test/fixtures/openai-like-models";

type ClassifyCase = {
  name: string;
  kind: AIProviderKind;
  availableModels: string[] | null;
  customModels?: string[];
  hiddenModels?: string[];
  expect: { models: [string, ModelGroup][]; hidden: [string, ModelGroup][]; notText: string[]; default: string };
};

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

  for (const c of vectors.search.cases) {
    it(`search "${c.query}"`, () => {
      const entries = vectors.search.entries as SearchEntry[];
      expect(rankModels(c.query, entries).map((e) => e.id)).toEqual(c.expect);
    });
  }
});

describe("an OpenAI-sized list", () => {
  const catalogue = catalogueFor({ kind: "openai", availableModels: OPENAI_LIKE_MODELS });
  const upFront = catalogue.models.filter((m) => m.group === "recommended");

  it("offers a handful up front and folds the rest", () => {
    expect(OPENAI_LIKE_MODELS.length).toBeGreaterThanOrEqual(100);
    expect(upFront.map((m) => m.name)).toEqual(["GPT-5.4 mini", "GPT-5.4", "GPT-5.4 nano"]);
    expect(catalogue.models.filter((m) => m.group === "older").length).toBeGreaterThan(30);
  });

  it("never offers a model that can't write text", () => {
    const offered = catalogue.models.map((m) => m.id);
    for (const id of ["text-embedding-3-large", "tts-1-hd", "whisper-1", "dall-e-3", "gpt-image-1",
      "omni-moderation-latest", "gpt-realtime", "gpt-audio", "gpt-4o-mini-transcribe", "gpt-5-codex",
      "o3-pro", "sora-2", "computer-use-preview"]) {
      expect(offered).not.toContain(id);
      expect(catalogue.notText).toContain(id);
    }
  });

  it("puts every dated snapshot in Older", () => {
    const dated = catalogue.models.filter((m) => /-(\d{4}-\d{2}-\d{2}|\d{4})$/.test(m.id));
    expect(dated.length).toBeGreaterThan(10);
    expect(dated.every((m) => m.group === "older")).toBe(true);
  });
});

describe("names and text filtering", () => {
  it("names curated models and leaves others as their id", () => {
    expect(modelDisplayName("openai", "gpt-5.4-mini")).toBe("GPT-5.4 mini");
    expect(modelDisplayName("openai", "gpt-9")).toBe("gpt-9");
    expect(modelDisplayName("openrouter", "anthropic/claude-haiku-4.5")).toBe("Claude Haiku 4.5");
  });

  it("filters non-text models for every kind, and kind rules only for their kind", () => {
    expect(isTextModel("ollama", "nomic-embed-text")).toBe(false);
    expect(isTextModel("lmstudio", "whisper-large-v3")).toBe(false);
    expect(isTextModel("openai", "gpt-5.4-pro")).toBe(false);
    expect(isTextModel("openrouter", "google/gemini-2.5-pro")).toBe(true);
    expect(isTextModel("custom", "my-search-model")).toBe(true);
  });
});
