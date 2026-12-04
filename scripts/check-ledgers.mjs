#!/usr/bin/env node
// Fails when two parallel branches claimed the same number in a numbered
// ledger and both merged: ADRs, desktop SQLite migrations, server Postgres
// migrations, and the persisted-settings version in appStore.ts. Git merges
// these without a conflict when the two entries land on different lines.
import { existsSync, readdirSync, readFileSync } from "node:fs";

const problems = [];

function duplicates(ledger, numbers) {
  const seen = new Map();
  for (const [number, where] of numbers) {
    if (seen.has(number)) problems.push(`${ledger}: ${number} is used by ${seen.get(number)} and ${where}`);
    else seen.set(number, where);
  }
  return seen.size;
}

const numbered = (dir, pattern) =>
  readdirSync(dir).flatMap((f) => {
    const m = f.match(pattern);
    return m ? [[Number(m[1]), f]] : [];
  });

const adrs = duplicates("docs/adr", numbered("docs/adr", /^(\d+)-.*\.md$/));
const server = duplicates(
  "server migrations",
  numbered("crates/yapstack-server/migrations", /^(\d+)_.*\.sql$/),
);

const lineOf = (text, index) => `line ${text.slice(0, index).split("\n").length}`;

// The list moves to the schema crate (ADR 0014); read whichever file holds it.
const migrationsPath = existsSync("crates/yapstack-schema/src/migrations.rs")
  ? "crates/yapstack-schema/src/migrations.rs"
  : "apps/desktop/src-tauri/src/db.rs";
const dbRs = readFileSync(migrationsPath, "utf8");
const listStart = dbRs.indexOf("pub fn migrations()");
const listEnd = dbRs.indexOf("#[cfg(test)]", listStart);
const migrationList = dbRs.slice(listStart, listEnd === -1 ? undefined : listEnd);
const desktop = duplicates(
  `desktop migrations (${migrationsPath})`,
  [...migrationList.matchAll(/^\s*version: (\d+),/gm)].map((m) => [
    Number(m[1]),
    lineOf(dbRs, listStart + m.index),
  ]),
);

// The persist `version` must be the highest migrate step: a step above it
// reruns on every launch, and a repeated step means two branches bumped to
// the same number.
const store = readFileSync("apps/desktop/src/stores/appStore.ts", "utf8");
const persisted = Number(store.match(/name: "yapstack-settings",\s*version: (\d+),/)?.[1]);
const steps = [...store.matchAll(/if \(version < (\d+)\b/g)].map((m) => [
  Number(m[1]),
  lineOf(store, m.index),
]);
duplicates("persisted settings (appStore.ts) migrate steps", steps);
const highestStep = Math.max(...steps.map(([n]) => n));
if (highestStep > persisted) {
  problems.push(
    `persisted settings: migrate() has a \`version < ${highestStep}\` step but the persist version is ${persisted}`,
  );
}

if ([adrs, server, desktop, steps.length].includes(0) || Number.isNaN(persisted)) {
  problems.push("a ledger came back empty; did a file move or its format change?");
}
if (problems.length > 0) {
  for (const p of problems) console.error(`LEDGER ${p}`);
  console.error("Renumber the newer entry to the next free number.");
  process.exit(1);
}
console.log(
  `Ledgers are unique: ${adrs} ADRs, ${desktop} desktop migrations, ${server} server migrations, persisted settings v${persisted}.`,
);
