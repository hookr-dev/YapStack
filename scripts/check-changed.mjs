#!/usr/bin/env node
// Runs only the checks the current change can affect. Changed files are the
// diff from the merge-base with origin/main, plus staged, unstaged and
// untracked files. `pnpm check` stays the full gate; CI runs the full matrix
// on every push to main.
//
//   node scripts/check-changed.mjs                 run the scoped checks
//   node scripts/check-changed.mjs --dry-run       print the plan only
//   node scripts/check-changed.mjs --mechanical    run only the repo-hygiene checks (pnpm check, CI)
//   node scripts/check-changed.mjs --print-scopes  print rust=/frontend= lines (CI)
//   node scripts/check-changed.mjs --base <ref>    diff against <ref> instead of origin/main
//   node scripts/check-changed.mjs --files a b     use these paths instead of git
import { execFileSync, spawnSync } from "node:child_process";
import { relative } from "node:path";

// The same table decides CI's job filtering, so a path that can break a job
// must list that job's scope. Workflows and this script change what runs, so
// they select everything.
const SCOPES = {
  rust: [
    "crates/",
    "apps/desktop/src-tauri/",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo/",
    "vendor/",
    ".github/workflows/",
    "scripts/check-changed.mjs",
  ],
  frontend: [
    "apps/desktop/",
    // Files outside the app that the interface tests read.
    "crates/yapstack-library/vectors/",
    "crates/yapstack-schema/vectors/",
    "crates/yapstack-sync-client/",
    "docs/DESIGN.md",
    "scripts/check-model-catalogue.mjs",
    "package.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    ".github/workflows/",
    "scripts/check-changed.mjs",
  ],
};
const FRONTEND_EXCLUDED = "apps/desktop/src-tauri/";
// The exception: an interface test reads the sentences these files write for people.
const FRONTEND_READS = /^apps\/desktop\/src-tauri\/src\/sync(_\w+)?\.rs$/;

// The one registry of repo-hygiene checks. `pnpm check` (via `check:repo`),
// `check:changed` and CI's Rust Format job all run this list.
const MECHANICAL = [
  ["node", "--test", "scripts/check-changed.test.mjs"],
  ["node", "scripts/check-tauri-versions.mjs"],
  ["node", "scripts/check-lockfile-singletons.mjs"],
  ["node", "scripts/check-ledgers.mjs"],
  ["node", "scripts/check-scenario-feature.mjs"],
];

const matches = (path, prefix) => (prefix.endsWith("/") ? path.startsWith(prefix) : path === prefix);

function scopesOf(path) {
  return {
    rust: SCOPES.rust.some((p) => matches(path, p)),
    frontend:
      FRONTEND_READS.test(path) ||
      (!path.startsWith(FRONTEND_EXCLUDED) && SCOPES.frontend.some((p) => matches(path, p))),
  };
}

const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).split("\n").filter(Boolean);

function changedFiles(base) {
  const [mergeBase] = git("merge-base", base, "HEAD");
  return [
    ...new Set([
      ...git("diff", "--name-only", "--no-renames", mergeBase),
      ...git("ls-files", "--others", "--exclude-standard"),
    ]),
  ];
}

// Workspace crates touched by `files`, plus every crate that depends on them.
// Null means the whole workspace: a changed Rust path outside any crate
// (Cargo.lock, the toolchain pin, vendor/) can affect every crate.
function affectedCrates(files) {
  const meta = JSON.parse(
    execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], {
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    }),
  );
  const crates = meta.packages.map((p) => ({
    name: p.name,
    dir: relative(meta.workspace_root, p.manifest_path).replace(/Cargo\.toml$/, ""),
    deps: p.dependencies.filter((d) => d.path).map((d) => d.name),
  }));
  const affected = new Set();
  for (const file of files) {
    const owner = crates
      .filter((c) => file.startsWith(c.dir))
      .sort((a, b) => b.dir.length - a.dir.length)[0];
    if (!owner) return null;
    affected.add(owner.name);
  }
  for (let grew = true; grew; ) {
    grew = false;
    for (const c of crates) {
      if (!affected.has(c.name) && c.deps.some((d) => affected.has(d))) {
        affected.add(c.name);
        grew = true;
      }
    }
  }
  return affected.size === crates.length ? null : [...affected].sort();
}

const args = process.argv.slice(2);
const flag = (name) => args.includes(name);
const mechanicalOnly = flag("--mechanical");
const baseIndex = args.indexOf("--base");
const base = baseIndex === -1 ? "origin/main" : args[baseIndex + 1];
const filesIndex = args.indexOf("--files");
const files = mechanicalOnly ? [] : filesIndex === -1 ? changedFiles(base) : args.slice(filesIndex + 1);

const rustFiles = files.filter((f) => scopesOf(f).rust);
const frontendFiles = files.filter((f) => scopesOf(f).frontend);

if (flag("--print-scopes")) {
  console.log(`rust=${rustFiles.length > 0}`);
  console.log(`frontend=${frontendFiles.length > 0}`);
  process.exit(0);
}

const sample = (list) => list.slice(0, 3).join(", ") + (list.length > 3 ? `, +${list.length - 3} more` : "");

const plan = [{ why: "mechanical checks run on every change", commands: MECHANICAL }];
if (frontendFiles.length > 0) {
  plan.push({
    why: `frontend changed (${sample(frontendFiles)})`,
    commands: [["pnpm", "--filter", "@yapstack/desktop", "check"]],
  });
}
if (rustFiles.length > 0) {
  const crates = affectedCrates(rustFiles);
  const scope = crates ? crates.flatMap((c) => ["-p", c]) : ["--all"];
  plan.push({
    why: `Rust changed (${sample(rustFiles)}); ${crates ? `crates and dependents: ${crates.join(", ")}` : "whole workspace"}`,
    commands: [
      ["cargo", "build", ...scope],
      ["cargo", "test", ...scope],
      ["cargo", "fmt", "--all", "--", "--check"],
      ["cargo", "clippy", ...scope, "--", "-D", "warnings"],
    ],
  });
  if (!crates || crates.includes("yapstack-desktop")) {
    plan.at(-1).note =
      "The desktop crate is in scope; CI also runs `cargo test -p yapstack-desktop -p yapstack-schema -p yapstack-sync-client --features yapstack-desktop/sync`. Run it locally if you touched sync integration or migrations.";
  }
}

if (!mechanicalOnly) {
  console.log(`${files.length} changed file(s) against ${filesIndex === -1 ? base : "--files"}.`);
}
for (const step of plan) {
  console.log(`\n> ${step.why}`);
  for (const command of step.commands) {
    console.log(`  $ ${command.join(" ")}`);
    if (flag("--dry-run")) continue;
    const { status } = spawnSync(command[0], command.slice(1), { stdio: "inherit" });
    if (status !== 0) {
      console.error(`\nFAILED: ${command.join(" ")}`);
      process.exit(status ?? 1);
    }
  }
  if (step.note) console.log(`  note: ${step.note}`);
}
if (plan.length === 1 && !mechanicalOnly) console.log("\nNo Rust or frontend files changed; nothing else to run.");
console.log(flag("--dry-run") ? "\nDry run: nothing was executed." : "\nAll scoped checks passed.");
