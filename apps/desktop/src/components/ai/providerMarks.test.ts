import { describe, expect, it } from "vitest";
import type { AIProviderKind } from "@/lib/ai";
import { providerGlyphs } from "./providerMarks";

const p = (id: string, kind: AIProviderKind, label: string) => ({ id, kind, label });

describe("provider glyphs", () => {
  it("draws a kind's mark once, and never two providers the same", () => {
    const glyphs = providerGlyphs([
      p("a", "openai", "OpenAI"),
      p("b", "openai", "OpenAI (work)"),
      p("c", "ollama", "Ollama"),
      p("d", "llamacpp", "llama.cpp"),
      p("e", "custom", "Mac mini"),
      p("f", "custom", "Media server"),
      p("g", "lmstudio", "LM Studio"),
      p("h", "openrouter", "OpenRouter"),
      p("i", "anthropic", "Anthropic"),
      p("j", "gemini", "Google Gemini"),
    ]);
    expect(Object.fromEntries(glyphs)).toEqual({
      a: { mark: "openai" },
      b: { monogram: "W" },
      c: { mark: "ollama" },
      d: { monogram: "L" },
      e: { monogram: "M" },
      f: { monogram: "M2" },
      g: { mark: "lmstudio" },
      h: { mark: "openrouter" },
      i: { mark: "anthropic" },
      j: { mark: "gemini" },
    });
    const keys = [...glyphs.values()].map((g) => JSON.stringify(g));
    expect(new Set(keys).size).toBe(keys.length);
  });
});
