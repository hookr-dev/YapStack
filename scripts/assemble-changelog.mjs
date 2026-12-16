#!/usr/bin/env node
// Merges changelog.d/*.md fragments into CHANGELOG.md's `## [Unreleased]`
// section. Fragments keep parallel PRs from conflicting on CHANGELOG.md.
//
// iPhone fragments live in changelog.d/ios/. They are validated with the rest
// but never assembled into the desktop CHANGELOG.md.
//
//   node scripts/assemble-changelog.mjs           assemble, then list fragments to `git rm`
//   node scripts/assemble-changelog.mjs --check   validate fragments only (changelog.d/ios too)
//   --dir <path> / --changelog <path>             override changelog.d / CHANGELOG.md
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { pathToFileURL } from "node:url";

export const HEADINGS = ["Added", "Changed", "Deprecated", "Removed", "Fixed", "Security"];

const UNRELEASED = "## [Unreleased]";

// Subfolder of changelog.d for iPhone fragments, which ship in iPhone releases.
export const IOS_DIR = "ios";
// `feat-ios-…`, `fix-ios-…`: a branch name that marks an iPhone change.
const IOS_NAME = /^[a-z]+-ios-/;

// Top-level fragments named like an iPhone change. A misplaced one would land in
// the desktop release notes, so assembling refuses while any are left.
export function misplacedIosFragments(fragments) {
  return fragments.filter((f) => IOS_NAME.test(f.name)).map((f) => f.path);
}

// Lines under each `### <Heading>`, keyed by heading. Continuation lines of a
// multi-line bullet stay attached to it.
function parseSections(lines, source) {
  const sections = new Map();
  const preamble = [];
  let current = null;
  for (const [i, line] of lines.entries()) {
    if (/^#{1,6} /.test(line)) {
      const name = line.match(/^### (\S+)\s*$/)?.[1];
      if (!HEADINGS.includes(name)) {
        throw new Error(
          `${source}:${i + 1}: unexpected heading "${line}" (use ### ${HEADINGS.join(", ### ")})`,
        );
      }
      current = sections.get(name) ?? [];
      sections.set(name, current);
    } else if (current) {
      current.push(line);
    } else {
      preamble.push(line);
    }
  }
  for (const body of sections.values()) trimBlank(body);
  return { preamble: trimBlank(preamble), sections };
}

function trimBlank(lines) {
  while (lines.length && lines[0].trim() === "") lines.shift();
  while (lines.length && lines.at(-1).trim() === "") lines.pop();
  return lines;
}

export function parseFragment(text, source) {
  const { preamble, sections } = parseSections(text.split(/\r?\n/), source);
  if (preamble.length) throw new Error(`${source}: text before the first ### heading`);
  if (sections.size === 0) throw new Error(`${source}: no ### heading`);
  for (const [name, body] of sections) {
    if (body.length === 0) throw new Error(`${source}: ### ${name} has no entries`);
  }
  return sections;
}

// `fragments` is [{ name, sections }] in the order their entries should land.
export function assemble(changelog, fragments) {
  const lines = changelog.split("\n");
  const start = lines.indexOf(UNRELEASED);
  if (start === -1) throw new Error(`CHANGELOG has no "${UNRELEASED}" line`);
  let end = lines.findIndex((line, i) => i > start && line.startsWith("## "));
  if (end === -1) end = lines.length;

  const { preamble, sections } = parseSections(lines.slice(start + 1, end), UNRELEASED);
  for (const fragment of fragments) {
    for (const [name, body] of fragment.sections) {
      sections.set(name, [...(sections.get(name) ?? []), ...body]);
    }
  }

  const blocks = [UNRELEASED];
  if (preamble.length) blocks.push(preamble.join("\n"));
  for (const name of HEADINGS) {
    if (sections.has(name)) blocks.push(`### ${name}\n${sections.get(name).join("\n")}`);
  }
  return [...lines.slice(0, start), blocks.join("\n\n"), "", ...lines.slice(end)].join("\n");
}

export function readFragments(dir) {
  return readdirSync(dir)
    .filter((name) => name.endsWith(".md") && name !== "README.md")
    .sort()
    .map((name) => {
      const path = join(dir, name);
      return { name, path, sections: parseFragment(readFileSync(path, "utf8"), path) };
    });
}

function main(argv) {
  const option = (flag, fallback) => {
    const i = argv.indexOf(flag);
    return i === -1 ? fallback : argv[i + 1];
  };
  const dir = option("--dir", "changelog.d");
  const changelogPath = option("--changelog", "CHANGELOG.md");

  // Only top-level .md files are fragments here, so changelog.d/ios/ is skipped.
  const fragments = readFragments(dir);
  const iosDir = join(dir, IOS_DIR);
  const iosFragments = existsSync(iosDir) ? readFragments(iosDir) : [];
  const misplaced = basename(dir) === IOS_DIR ? [] : misplacedIosFragments(fragments);
  const moveHint = `  git mv ${misplaced.join(" ")} ${iosDir}/`;
  if (argv.includes("--check")) {
    console.log(
      `${fragments.length} changelog fragment(s) in ${dir} and ${iosFragments.length} in ${iosDir} parse cleanly`,
    );
    // A warning, not a failure: a PR branched before changelog.d/ios/ existed
    // shouldn't turn main red. Assembling refuses instead.
    if (misplaced.length) {
      console.warn(`iPhone fragment(s) outside ${iosDir}; move them before the release:\n${moveHint}`);
    }
    return;
  }
  if (misplaced.length) {
    throw new Error(`iPhone fragment(s) would land in ${changelogPath}. Move them first:\n${moveHint}`);
  }
  if (fragments.length === 0) {
    console.log(`No fragments in ${dir}; ${changelogPath} unchanged`);
    return;
  }
  writeFileSync(changelogPath, assemble(readFileSync(changelogPath, "utf8"), fragments));
  console.log(`Assembled ${fragments.length} fragment(s) into ${changelogPath}. Remove them with:`);
  console.log(`  git rm ${fragments.map((f) => f.path).join(" ")}`);
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
