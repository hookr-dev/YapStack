import { describe, it, expect } from "vitest";
import { addSoundsLike, parseSoundsLike } from "./personalWords";
import type { PersonalWord } from "@/stores/appStore";

const kube: PersonalWord = { id: "k", spelling: "Kubernetes", soundsLike: ["cooper netties"] };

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
