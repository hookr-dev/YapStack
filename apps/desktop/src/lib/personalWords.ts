import type { PersonalWord } from "@/stores/appStore";

export const MAX_PERSONAL_WORDS = 500;

/** Whether saving `spelling` fits under the limit. Without a spelling, whether a new word fits. */
export function canAddWord(words: PersonalWord[], spelling?: string): boolean {
  return words.length < MAX_PERSONAL_WORDS || words.some((w) => w.spelling === spelling);
}

const sameText = (a: string, b: string) =>
  a.localeCompare(b, undefined, { sensitivity: "accent" }) === 0;

/** Splits the comma-separated "sounds like" field into phrases, dropping blanks and repeats. */
export function parseSoundsLike(text: string): string[] {
  const phrases: string[] = [];
  for (const raw of text.split(",")) {
    const phrase = raw.trim().replace(/\s+/g, " ");
    if (phrase && !phrases.some((p) => sameText(p, phrase))) phrases.push(phrase);
  }
  return phrases;
}

/**
 * Saves `heard` as a sounds-like phrase of the entry spelled `spelling`,
 * creating the entry when there is none. A phrase that is just the spelling
 * in another letter case needs no hint: the spelling already matches it.
 */
export function addSoundsLike(
  words: PersonalWord[],
  spelling: string,
  heard: string,
): PersonalWord[] {
  const hints = sameText(heard, spelling) ? [] : parseSoundsLike(heard);
  const existing = words.find((w) => w.spelling === spelling);
  if (!existing) {
    return [...words, { id: crypto.randomUUID(), spelling, soundsLike: hints }];
  }
  const added = hints.filter((h) => !existing.soundsLike.some((s) => sameText(s, h)));
  if (added.length === 0) return words;
  return words.map((w) =>
    w === existing ? { ...w, soundsLike: [...w.soundsLike, ...added] } : w,
  );
}
