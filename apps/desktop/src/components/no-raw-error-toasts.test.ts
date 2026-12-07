import { describe, expect, it } from "vitest";

const SOURCES = import.meta.glob<string>(
  [
    "./settings/**/*.{ts,tsx}",
    "./TitleBar.tsx",
    "./StatusCard.tsx",
    "./StatusItem.tsx",
    "./RecordingIndicator.tsx",
    "./RecordingBeacon.tsx",
    "./DictationBubble.tsx",
    "!./**/*.test.{ts,tsx}",
  ],
  { query: "?raw", import: "default", eager: true },
);

/// The text of each `toast.error(...)` / `toast.warning(...)` call's arguments.
function errorToastArgs(source: string): string[] {
  const calls: string[] = [];
  for (const match of source.matchAll(/toast\.(?:error|warning)\(/g)) {
    let depth = 1;
    let i = match.index + match[0].length;
    const start = i;
    while (depth > 0 && i < source.length) {
      if (source[i] === "(") depth++;
      if (source[i] === ")") depth--;
      i++;
    }
    calls.push(source.slice(start, i - 1));
  }
  return calls;
}

/// A toast title must be fixed copy: a string literal or a named constant, and
/// nothing taken from a caught error.
function isRawErrorToast(args: string): boolean {
  const title = args.trim();
  const fixedCopy = /^(["'`]|[A-Z][A-Z0-9_]*\b)/.test(title);
  const fromError = /\.message\b|String\((e|err|error)\)|\b(e|err|error|msg)\b(?!["'\w])/.test(
    title.replace(/(["'])(?:\\.|(?!\1).)*\1/g, ""),
  );
  return !fixedCopy || fromError;
}

describe("error toasts in settings and status components", () => {
  it("flags a raw message and accepts fixed copy", () => {
    expect(
      isRawErrorToast("e instanceof Error ? e.message : String(e)"),
    ).toBe(true);
    expect(isRawErrorToast('"Update failed: " + msg.slice(0, 100)')).toBe(true);
    expect(isRawErrorToast("err")).toBe(true);
    expect(isRawErrorToast("DETAILS_COPY_FAILED")).toBe(false);
    expect(isRawErrorToast('"Couldn\'t copy."')).toBe(false);
    expect(
      isRawErrorToast("`${formatGlobalShortcutDisplay(binding)} is taken.`"),
    ).toBe(false);
  });

  it("never shows a raw error message", () => {
    expect(Object.keys(SOURCES).length).toBeGreaterThan(5);
    const raw = Object.entries(SOURCES).flatMap(([file, source]) =>
      errorToastArgs(source)
        .filter(isRawErrorToast)
        .map((args) => `${file}: toast(${args})`),
    );
    expect(raw).toEqual([]);
  });
});
