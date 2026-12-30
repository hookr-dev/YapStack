import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { ActionError, InlineError } from "./ConfirmAction";

// What a format placeholder can hold at worst: another error, with a technical shape.
const QUOTED = "database is locked (os error 32)";

// The desktop's sync code, and the crate the apps share.
const SOURCES = import.meta.glob<string>(
  [
    "../../../src-tauri/src/sync.rs",
    "../../../src-tauri/src/sync_*.rs",
    "!../../../src-tauri/src/sync_*_tests.rs",
    "../../../../../crates/yapstack-sync-client/src/**/*.rs",
  ],
  { query: "?raw", import: "default", eager: true },
);

/** How many sentences the sources below hold. Change it when you add or remove one. If it fell
 *  because code moved to another file, read that file here too. */
const EXPECTED = 84;

/** The sentences the source writes for people, read from it so that new or reworded ones are
 *  covered: string literals that end with a full stop, outside tests, comments and logs. */
function sentencesIn(source: string): string[] {
  const code = source
    .split("\nmod tests {")[0]
    .replace(/^\s*\/\/.*$/gm, "")
    .replace(/tracing::\w+!\((?:"(?:[^"\\]|\\[^])*"|[^"])*?\);/g, "");
  const written = [...code.matchAll(/"((?:[^"\\]|\\[^])*)"/g)]
    .map((m) => m[1].replace(/\\\n\s*/g, ""))
    .filter((l) => / .*[a-z)]\.$/s.test(l));
  return written.map((l) => l.replace(/\{[^}]*\}/g, QUOTED));
}

const sentences = [...new Set(Object.values(SOURCES).flatMap(sentencesIn))];

afterEach(cleanup);

describe("what the sync code says to people reaches the screen", () => {
  it("finds the sentences in the source", () => {
    expect(sentences).toHaveLength(EXPECTED);
    for (const s of sentences) expect(s).not.toContain("\n");
  });

  it.each(sentences)("%s", (sentence) => {
    render(
      <>
        <ActionError title="Couldn't do it" reason={sentence} refused="Not this." />
        <InlineError reason={sentence} />
      </>,
    );
    expect(screen.getAllByText(sentence)).toHaveLength(2);
    expect(screen.queryByRole("button", { name: "Details" })).not.toBeInTheDocument();
  });
});
