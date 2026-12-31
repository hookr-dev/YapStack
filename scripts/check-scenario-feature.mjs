#!/usr/bin/env node
// Fails when an app could be built with the desktop feature `sync-e2e`. It is for the two-device
// scenarios: with it the app makes pairing codes for a relay on this computer. A release build with
// it doesn't compile; a debug build would. So no other feature may turn it on, and nothing that
// builds an app may name it or pass `--all-features`.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const SCENARIOS = "cargo test -p yapstack-desktop --features sync-e2e --test sync_e2e";
// The only lines that may name the feature.
const ALLOWED = {
  "apps/desktop/src-tauri/Cargo.toml": [
    'sync-e2e = ["sync"]',
    'required-features = ["sync-e2e"]',
  ],
  ".github/workflows/ci-checks.yml": [
    `run: ${SCENARIOS}`,
    `if grep -E 'test-support|sync-e2e' <<<"$tree"; then exit 1; fi`,
  ],
};
const WHERE = ["*Cargo.toml", ".cargo", ".github", "scripts", "*package.json", "*tauri*.json", "*.sh"];

const files = execFileSync("git", ["ls-files", "--", ...WHERE, ":!scripts/check-scenario-feature.mjs"], {
  encoding: "utf8",
})
  .split("\n")
  .filter(Boolean);

let failed = false;
for (const file of files) {
  const text = readFileSync(file, "utf8");
  for (const [at, line] of text.split("\n").entries()) {
    const said = line.trim();
    if (!/sync-e2e|--all-features/.test(said) || /^(#|\/\/)/.test(said)) continue;
    if (ALLOWED[file]?.includes(said)) continue;
    console.error(`${file}:${at + 1}: ${said}`);
    failed = true;
  }
}
if (failed) {
  console.error("\nOnly the end-to-end sync test may be built with `sync-e2e` (docs/DEVELOPMENT.md).");
  process.exit(1);
}
console.log("sync-e2e: no app is built with it.");
