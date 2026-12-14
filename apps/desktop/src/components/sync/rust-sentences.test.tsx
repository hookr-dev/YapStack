import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import syncRs from "../../../src-tauri/src/sync.rs?raw";
import { ActionError, InlineError } from "./ConfirmAction";

// What a format placeholder can hold at worst: another error, with a technical shape.
const QUOTED = "database is locked (os error 32)";

/** The sentences `sync.rs` writes for people, read from its source so that new or reworded ones
 *  are covered: string literals that end with a full stop, outside tests, comments and logs. */
function sentencesIn(source: string): string[] {
  const code = source
    .slice(0, source.indexOf("\nmod tests {"))
    .replace(/^\s*\/\/.*$/gm, "")
    .replace(/tracing::\w+!\((?:"(?:[^"\\]|\\[^])*"|[^"])*?\);/g, "");
  const written = [...code.matchAll(/"((?:[^"\\]|\\[^])*)"/g)]
    .map((m) => m[1].replace(/\\\n\s*/g, ""))
    .filter((l) => / .*[a-z)]\.$/s.test(l));
  return [...new Set(written.map((l) => l.replace(/\{[^}]*\}/g, QUOTED)))];
}

const sentences = sentencesIn(syncRs);

afterEach(cleanup);

describe("what sync.rs says to people reaches the screen", () => {
  it("finds the sentences in the source", () => {
    expect(sentences.length).toBeGreaterThan(20);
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
