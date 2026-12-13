// Locks the design tokens in index.css to design-tokens.manifest.json. A token that is added,
// removed or changed in one file and not the other fails here, so every token change carries a
// written `why` and the decision it came from. See docs/DESIGN.md, section Changing the system.
import { describe, expect, it } from "vitest";
// Node builtin, read from disk rather than `?raw`: Vitest stubs CSS imports to an empty string.
// Whether @types/node is visible depends on the workspace (apps/web brings it in), so the import
// is typed locally either way.
const { readFileSync } = (await import("node:fs" as string)) as {
  readFileSync: (path: URL, encoding: "utf8") => string;
};

const read = (relative: string): string => readFileSync(new URL(relative, import.meta.url), "utf8");
const cssText = read("./index.css");
const manifestText = read("../design-tokens.manifest.json");
const baselineText = read("../design-tokens.baseline.json");
const designDoc = read("../../../docs/DESIGN.md");

/** No `why`/`decision` marks a baseline token, unchanged since the lock at main @ 80f6a6d. */
interface ManifestToken {
  values: Record<string, string>;
  why?: string;
  decision?: string;
}

interface Manifest {
  tokens: Record<string, ManifestToken>;
  singleTheme: Record<string, string>;
  literalAllowList: { selector: string; property: string; value: string; why: string; decision: string }[];
  contrast: { foreground: string; background: string; min: number; why: string }[];
}

interface Declaration {
  path: string[];
  property: string;
  value: string;
}

const manifest = JSON.parse(manifestText) as Manifest;
const baseline = (JSON.parse(baselineText) as { tokens: Record<string, Record<string, string>> }).tokens;

const sameValues = (a: Record<string, string>, b: Record<string, string> | undefined) =>
  b !== undefined &&
  Object.keys(a).length === Object.keys(b).length &&
  Object.entries(a).every(([block, value]) => b[block] === value);

/** An entry may omit `why` and `decision` only when it is a baseline token with its lock-time values. */
function justificationProblems(
  tokens: Record<string, ManifestToken>,
  frozen: Record<string, Record<string, string>>,
): string[] {
  return Object.entries(tokens).flatMap(([name, entry]) => {
    const justified = Boolean(entry.why?.trim() && entry.decision?.trim());
    if (justified) return [];
    if (entry.why !== undefined || entry.decision !== undefined) {
      return [`${name} needs a non-empty \`why\` and \`decision\``];
    }
    if (!(name in frozen)) return [`${name} is new since the lock and needs a \`why\` and \`decision\``];
    if (!sameValues(entry.values, frozen[name])) {
      return [`${name} changed since the lock and needs a \`why\` and \`decision\``];
    }
    return [];
  });
}
const UPDATE_HINT =
  "Update apps/desktop/design-tokens.manifest.json in the same PR: give the token its values, " +
  "a `why` and a `decision` (the PR or owner decision it came from), and ask the owner to review. " +
  "See docs/DESIGN.md, section Changing the system.";

const squash = (text: string) => text.replace(/\s+/g, " ").trim();

/** Every declaration in a stylesheet with the chain of selectors and at-rules around it.
 * Comments are dropped; quoted strings are kept whole so a brace or semicolon inside one
 * (`content: "}"`) can't end a block. */
function declarations(css: string): Declaration[] {
  const found: Declaration[] = [];
  const path: string[] = [];
  let buffer = "";
  let quote: string | null = null;

  const flush = () => {
    const match = /^([-\w]+)\s*:\s*([\s\S]+)$/.exec(buffer.trim());
    if (match && path.length > 0) {
      found.push({ path: [...path], property: match[1], value: squash(match[2]) });
    }
    buffer = "";
  };

  for (let index = 0; index < css.length; index += 1) {
    const char = css[index];
    if (quote) {
      buffer += char;
      if (char === "\\") buffer += css[++index] ?? "";
      else if (char === quote) quote = null;
    } else if (char === '"' || char === "'") {
      quote = char;
      buffer += char;
    } else if (char === "/" && css[index + 1] === "*") {
      const end = css.indexOf("*/", index + 2);
      index = end === -1 ? css.length : end + 1;
    } else if (char === "{") {
      path.push(squash(buffer));
      buffer = "";
    } else if (char === "}") {
      flush();
      path.pop();
    } else if (char === ";") {
      flush();
    } else {
      buffer += char;
    }
  }
  return found;
}

const blockName = (path: string[]) => path.join(" > ");
const isTokenBlock = (selector: string) =>
  selector.startsWith(":root") || selector === ".dark" || selector.startsWith("@theme");
const isDarkBlock = (block: string) => /(^|[\s>:])\.dark\b|:root\.dark\b/.test(block);

const COLOR_LITERAL =
  /#[0-9a-f]{3,8}\b|\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(|\b(?:white|black|red|green|blue|yellow|orange|purple|pink|gr[ae]y)\b/i;

// Custom property names are stripped first so `var(--tt-color-highlight-yellow)` isn't read as
// the named colour `yellow`.
const hasColorLiteral = (value: string) => COLOR_LITERAL.test(value.replace(/--[\w-]+/g, ""));

const all = declarations(cssText);

/** token name -> block -> value, for every custom property in index.css. */
const cssTokens = new Map<string, Map<string, string>>();
for (const { path, property, value } of all) {
  if (!property.startsWith("--")) continue;
  const blocks = cssTokens.get(property) ?? new Map<string, string>();
  blocks.set(blockName(path), value);
  cssTokens.set(property, blocks);
}

const isColorToken = (name: string) =>
  [...(cssTokens.get(name)?.values() ?? [])].some(hasColorLiteral);

function themesMissing(name: string): string[] {
  const blocks = [...(cssTokens.get(name)?.keys() ?? [])];
  const missing: string[] = [];
  if (!blocks.some((block) => !isDarkBlock(block))) missing.push("light (`:root`)");
  if (!blocks.some(isDarkBlock)) missing.push("dark (`.dark`)");
  return missing;
}

function report(problems: string[], heading: string) {
  return `${heading}\n${problems.map((problem) => `  - ${problem}`).join("\n")}\n${UPDATE_HINT}`;
}

describe("design tokens", () => {
  it("parses index.css into token blocks", () => {
    // Guards the parser itself: a regression here would make every check below vacuous.
    expect(cssTokens.get("--background")?.get(":root")).toBeDefined();
    expect(cssTokens.get("--background")?.get(".dark")).toBeDefined();
    expect(cssTokens.get("--color-background")?.get("@theme inline")).toBe("var(--background)");
  });

  it("matches the manifest token for token, block for block", () => {
    const problems: string[] = [];
    for (const [name, blocks] of cssTokens) {
      const entry = manifest.tokens[name];
      if (!entry) {
        const where = [...blocks].map(([block, value]) => `${block}: ${value}`).join("; ");
        problems.push(`${name} is in index.css but not in the manifest (${where})`);
        continue;
      }
      for (const [block, value] of blocks) {
        const recorded = entry.values[block];
        if (recorded === undefined) problems.push(`${name} gained a value in ${block}: ${value}`);
        else if (squash(recorded) !== value)
          problems.push(`${name} in ${block} changed: manifest ${recorded}, index.css ${value}`);
      }
      for (const block of Object.keys(entry.values)) {
        if (!blocks.has(block)) problems.push(`${name} lost its value in ${block} (manifest ${entry.values[block]})`);
      }
    }
    for (const name of Object.keys(manifest.tokens)) {
      if (!cssTokens.has(name)) problems.push(`${name} is in the manifest but no longer in index.css`);
    }
    expect(problems, report(problems, "index.css and the design-token manifest disagree:")).toEqual([]);
  });

  it("gives every token added or changed since the lock a why and a decision", () => {
    const problems = justificationProblems(manifest.tokens, baseline);
    expect(problems, report(problems, "Manifest entries without a justification:")).toEqual([]);
  });

  it("rejects a new token without a why", () => {
    const tokens = { ...manifest.tokens, "--made-up": { values: { ":root": "oklch(0.5 0 0)" } } };
    expect(justificationProblems(tokens, baseline)).toEqual([
      "--made-up is new since the lock and needs a `why` and `decision`",
    ]);
  });

  it("rejects a changed baseline value without a why", () => {
    const [name, entry] = Object.entries(manifest.tokens).find(([n, e]) => e.why === undefined && n in baseline)!;
    const block = Object.keys(entry.values)[0];
    const tokens = { ...manifest.tokens, [name]: { values: { ...entry.values, [block]: "oklch(0.1 0 0)" } } };
    expect(justificationProblems(tokens, baseline)).toEqual([
      `${name} changed since the lock and needs a \`why\` and \`decision\``,
    ]);
  });

  it("gives every colour token a light and a dark value", () => {
    const problems: string[] = [];
    for (const name of cssTokens.keys()) {
      if (!isColorToken(name) || manifest.singleTheme[name]?.trim()) continue;
      const missing = themesMissing(name);
      if (missing.length > 0) {
        problems.push(
          `${name} has no ${missing.join(" or ")} value. Add one, or record why it is the same in ` +
            "both themes under `singleTheme` in the manifest",
        );
      }
    }
    expect(problems, report(problems, "Colour tokens missing a theme:")).toEqual([]);
  });

  it("binds every Tailwind --color-* name to a token with both themes", () => {
    const problems: string[] = [];
    for (const [name, blocks] of cssTokens) {
      if (!name.startsWith("--color-")) continue;
      for (const [block, value] of blocks) {
        if (!block.startsWith("@theme")) continue;
        const target = /^var\((--[\w-]+)\)$/.exec(value)?.[1];
        if (!target) {
          if (!manifest.singleTheme[name]?.trim())
            problems.push(`${name} in ${block} is a literal (${value}); bind it to a themed token with var()`);
          continue;
        }
        if (!cssTokens.has(target)) {
          problems.push(`${name} points at ${target}, which index.css does not declare`);
        } else if (!manifest.singleTheme[target]?.trim() && themesMissing(target).length > 0) {
          problems.push(`${name} points at ${target}, which lacks ${themesMissing(target).join(" and ")}`);
        }
      }
    }
    expect(problems, report(problems, "Theme bindings without both themes:")).toEqual([]);
  });

  it("keeps colour literals inside token blocks", () => {
    const allowed = new Set(
      manifest.literalAllowList.map((entry) => `${entry.selector}|${entry.property}|${squash(entry.value)}`),
    );
    const seen = new Set<string>();
    const problems: string[] = [];
    for (const { path, property, value } of all) {
      if (path.some(isTokenBlock) || !hasColorLiteral(value)) continue;
      const key = `${path[path.length - 1]}|${property}|${value}`;
      seen.add(key);
      if (!allowed.has(key)) {
        problems.push(`${blockName(path)} { ${property}: ${value} } uses a colour literal; use a token (var(--…))`);
      }
    }
    for (const key of allowed) {
      if (!seen.has(key)) problems.push(`literalAllowList entry ${key} no longer matches index.css; remove it`);
    }
    expect(
      problems,
      `${problems.map((problem) => `  - ${problem}`).join("\n")}\n` +
        "Colour values belong in :root/.dark token blocks. An exception needs a literalAllowList entry " +
        "in the manifest with a `why` and a `decision`, reviewed by the owner.",
    ).toEqual([]);
  });

  it("lists every themed colour token in docs/DESIGN.md with its current values", () => {
    const problems: string[] = [];
    for (const [name, blocks] of cssTokens) {
      const light = blocks.get(":root");
      const dark = blocks.get(".dark");
      if ((light === undefined && dark === undefined) || !isColorToken(name)) continue;
      const row = designDoc.split("\n").find((line) => line.startsWith(`| \`${name}\` |`));
      if (!row) {
        problems.push(`${name} has no row in the colour token table`);
        continue;
      }
      const [docLight, docDark] = row
        .split("|")
        .slice(2, 4)
        .map((cell) => cell.trim().replace(/^`|`$/g, ""));
      if (docLight !== (light ?? "—")) problems.push(`${name} light: DESIGN.md ${docLight}, index.css ${light ?? "—"}`);
      if (docDark !== (dark ?? "—")) problems.push(`${name} dark: DESIGN.md ${docDark}, index.css ${dark ?? "—"}`);
    }
    expect(
      problems,
      `docs/DESIGN.md is out of date:\n${problems.map((problem) => `  - ${problem}`).join("\n")}\n` +
        "Edit the token's row in the Color token reference table (light, dark, role, allowed and banned " +
        "uses; — for a theme the token doesn't set).",
    ).toEqual([]);
  });

  it("meets the manifest's contrast floor in both themes", () => {
    const problems: string[] = [];
    for (const pair of manifest.contrast) {
      for (const theme of [":root", ".dark"]) {
        const foreground = luminance(cssTokens.get(pair.foreground)?.get(theme));
        const background = luminance(cssTokens.get(pair.background)?.get(theme));
        if (foreground === null || background === null) {
          problems.push(`${pair.foreground} on ${pair.background} in ${theme}: both need an opaque oklch() value`);
          continue;
        }
        const ratio =
          (Math.max(foreground, background) + 0.05) / (Math.min(foreground, background) + 0.05);
        if (ratio < pair.min) {
          problems.push(
            `${pair.foreground} on ${pair.background} in ${theme} is ${ratio.toFixed(2)}:1, below ${pair.min}:1 (${pair.why})`,
          );
        }
      }
    }
    expect(
      problems,
      `Token pairs below their contrast floor:\n${problems.map((problem) => `  - ${problem}`).join("\n")}\n` +
        "Fix the token values. Lowering a floor in the manifest's `contrast` list is a design decision: " +
        "it needs a `why` and the owner's review.",
    ).toEqual([]);
  });
});

/** WCAG relative luminance of an opaque `oklch(L C H)` value, through OKLab and linear sRGB
 * (Björn Ottosson's matrices), clamped to the sRGB gamut. Null for anything else. */
function luminance(value: string | undefined): number | null {
  const match = /^oklch\(\s*([\d.]+)\s+([\d.]+)\s+([\d.]+)\s*\)$/.exec(value ?? "");
  if (!match) return null;
  const [lightness, chroma, hue] = match.slice(1).map(Number);
  const a = chroma * Math.cos((hue * Math.PI) / 180);
  const b = chroma * Math.sin((hue * Math.PI) / 180);
  const l = (lightness + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (lightness - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (lightness - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const clamp = (channel: number) => Math.min(Math.max(channel, 0), 1);
  const red = clamp(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s);
  const green = clamp(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s);
  const blue = clamp(-0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s);
  return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
}
