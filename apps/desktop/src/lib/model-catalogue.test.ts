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
    expect(modelDisplayName("openai", "gpt-6-luna")).toBe("GPT-6 Luna");
    expect(modelDisplayName("openai", "gpt-9")).toBe("gpt-9");
    expect(modelDisplayName("openrouter", "anthropic/claude-haiku-5.5")).toBe("Claude Haiku 5.5");
  });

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
