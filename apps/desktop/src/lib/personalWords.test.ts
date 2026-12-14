import { describe, it, expect } from "vitest";
import { MAX_PERSONAL_WORDS, addSoundsLike, canAddWord, parseSoundsLike } from "./personalWords";
import type { PersonalWord } from "@/stores/appStore";

const kube: PersonalWord = { id: "k", spelling: "Kubernetes", soundsLike: ["cooper netties"] };

describe("canAddWord", () => {
  const full: PersonalWord[] = Array.from({ length: MAX_PERSONAL_WORDS }, (_, i) => ({
    id: `${i}`,
    spelling: `w${i}`,
    soundsLike: [],
  }));

  it("allows a new word below the limit", () => {
    expect(canAddWord([kube], "YapStack")).toBe(true);
  });

  it("refuses a new word at the limit but still extends a saved one", () => {
    expect(canAddWord(full)).toBe(false);
    expect(canAddWord(full, "YapStack")).toBe(false);
    expect(canAddWord(full, "w7")).toBe(true);
  });
});

describe("parseSoundsLike", () => {
  it("splits on commas, tidies spaces and drops blanks and repeats", () => {
    expect(parseSoundsLike(" cooper  netties, ,Cooper Netties, cube a netties ")).toEqual([
      "cooper netties",
      "cube a netties",
    ]);
  });
});

describe("addSoundsLike", () => {
  it("adds a hint to the entry with that spelling", () => {
    const [word] = addSoundsLike([kube], "Kubernetes", "cube a netties");
    expect(word.soundsLike).toEqual(["cooper netties", "cube a netties"]);
  });

  it("creates the entry when no word has that spelling", () => {
    const words = addSoundsLike([kube], "YapStack", "yap stack");
    expect(words[1]).toMatchObject({ spelling: "YapStack", soundsLike: ["yap stack"] });
  });

  it("needs no hint when the heard text is the spelling in another case", () => {
    const words = addSoundsLike([], "Claude Code", "claude code");
    expect(words[0]).toMatchObject({ spelling: "Claude Code", soundsLike: [] });
  });

  it("leaves the list untouched when the hint is already saved", () => {
    const words = [kube];
    expect(addSoundsLike(words, "Kubernetes", "Cooper Netties")).toBe(words);
  });
});
