import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { assemble, misplacedIosFragments, parseFragment, readFragments } from "./assemble-changelog.mjs";

const script = fileURLToPath(new URL("./assemble-changelog.mjs", import.meta.url));
const fixtures = fileURLToPath(new URL("./fixtures/assemble-changelog/", import.meta.url));

const CHANGELOG = `# Changelog

## [Unreleased]

**Before you update:** read this first.

### Fixed
- Existing fix.

## [1.0.0] - 2026-01-01

### Added
- Released feature.
`;

test("merges fragments in filename order under Keep a Changelog headings, keeping existing entries", () => {
  const fragments = readFragments(`${fixtures}valid`);
  assert.deepEqual(
    fragments.map((f) => f.name),
    ["feat-a-first.md", "fix-b-second.md"],
  );

  assert.equal(
    assemble(CHANGELOG, fragments),
    `# Changelog

## [Unreleased]

**Before you update:** read this first.

### Added
- First fragment feature.
- Second fragment feature,
  wrapped onto two lines.

### Fixed
- Existing fix.
- Second fragment fix.

## [1.0.0] - 2026-01-01

### Added
- Released feature.
`,
  );
});

test("rejects a heading outside Keep a Changelog", () => {
  assert.throws(() => parseFragment("### New\n- x\n", "x.md"), /x\.md:1: unexpected heading "### New"/);
});

test("rejects text before the first heading and empty sections", () => {
  assert.throws(() => parseFragment("- stray\n### Added\n- x\n", "x.md"), /before the first ### heading/);
  assert.throws(() => parseFragment("### Added\n\n### Fixed\n- x\n", "x.md"), /### Added has no entries/);
});

test("--check exits non-zero on an invalid fragment and zero on valid ones", () => {
  const run = (dir) => spawnSync(process.execPath, [script, "--check", "--dir", `${fixtures}${dir}`], { encoding: "utf8" });

  const valid = run("valid");
  assert.equal(valid.status, 0, valid.stderr);
  assert.match(valid.stdout, /2 changelog fragment\(s\)/);

  const invalid = run("invalid");
  assert.equal(invalid.status, 1);
  assert.match(invalid.stderr, /feat-bad-heading\.md:1: unexpected heading "### New"/);
});

test("iPhone fragments in ios/ are checked but never assembled into the desktop changelog", () => {
  assert.deepEqual(
    readFragments(`${fixtures}split`).map((f) => f.name),
    ["fix-desktop.md"],
  );

  const run = (dir) => spawnSync(process.execPath, [script, "--check", "--dir", `${fixtures}${dir}`], { encoding: "utf8" });

  const split = run("split");
  assert.equal(split.status, 0, split.stderr);
  assert.match(split.stdout, /1 changelog fragment\(s\) in .*split and 1 in .*split\/ios parse cleanly/);

  const invalid = run("invalid-ios");
  assert.equal(invalid.status, 1);
  assert.match(invalid.stderr, /feat-ios-bad\.md:1: unexpected heading "### New"/);
});

test("an iPhone fragment outside ios/ warns on --check and stops assembly", () => {
  const dir = `${fixtures}misplaced`;
  assert.deepEqual(misplacedIosFragments(readFragments(dir)), [`${dir}/fix-ios-stray.md`]);

  const check = spawnSync(process.execPath, [script, "--check", "--dir", dir], { encoding: "utf8" });
  assert.equal(check.status, 0, check.stderr);
  assert.match(check.stderr, /git mv .*fix-ios-stray\.md .*misplaced\/ios\//);

  // Refuses before reading the changelog, so the path needn't exist.
  const assembleRun = spawnSync(process.execPath, [script, "--dir", dir, "--changelog", `${dir}/no-such-changelog.md`], {
    encoding: "utf8",
  });
  assert.equal(assembleRun.status, 1);
  assert.match(assembleRun.stderr, /iPhone fragment\(s\) would land in .*no-such-changelog\.md/);
});
