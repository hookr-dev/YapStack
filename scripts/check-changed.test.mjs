// Run: node --test scripts/check-changed.test.mjs
// The path table decides which CI jobs a PR skips, so a wrong prefix goes green silently.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));

function run(...args) {
  const { status, stdout, stderr } = spawnSync(
    process.execPath,
    ["scripts/check-changed.mjs", ...args],
    { cwd: root, encoding: "utf8" },
  );
  assert.equal(status, 0, stderr);
  return stdout;
}

const scopes = (...files) => run("--print-scopes", "--files", ...files);

test("a docs-only change selects neither scope", () => {
  assert.equal(scopes("docs/ARCHITECTURE.md", "README.md"), "rust=false\nfrontend=false\n");
});

test("a src-tauri change selects Rust but not the frontend", () => {
  assert.equal(scopes("apps/desktop/src-tauri/src/lib.rs"), "rust=true\nfrontend=false\n");
});

test("a desktop frontend change selects the frontend but not Rust", () => {
  assert.equal(scopes("apps/desktop/src/App.tsx"), "rust=false\nfrontend=true\n");
});

test("files the Rust and interface tests both read select both", () => {
  for (const file of [
    "crates/yapstack-library/vectors/speaker_labels.json",
    "crates/yapstack-schema/vectors/device_types.json",
    "crates/yapstack-sync-client/src/relay.rs",
    "apps/desktop/src-tauri/src/sync.rs",
    "apps/desktop/src-tauri/src/sync_pairing.rs",
  ]) {
    assert.equal(scopes(file), "rust=true\nfrontend=true\n");
  }
});

test("the other files the interface tests read select the frontend", () => {
  for (const file of ["docs/DESIGN.md", "scripts/check-model-catalogue.mjs"]) {
    assert.equal(scopes(file), "rust=false\nfrontend=true\n");
  }
});

test("Cargo.lock selects Rust for the whole workspace", () => {
  assert.equal(scopes("Cargo.lock"), "rust=true\nfrontend=false\n");
  assert.match(run("--dry-run", "--files", "Cargo.lock"), /whole workspace/);
});
