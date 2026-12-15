#!/usr/bin/env node
// Compares the bundled model catalogue with the public models.dev API and
// fails with a summary when the catalogue has fallen behind: a family has a
// newer version, a current id is gone or deprecated, or a family isn't there
// at all. Run by .github/workflows/model-catalogue.yml, or by hand:
//   node scripts/check-model-catalogue.mjs
// Confirm every finding in the provider's own docs before editing the data.
import { appendFileSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const API = "https://models.dev/api.json";
const CATALOGUE = new URL("../apps/desktop/src/lib/model-catalogue.json", import.meta.url);

/** The catalogue's provider kinds and their keys in the API. */
const PROVIDERS = { openai: "openai", anthropic: "anthropic", gemini: "google", openrouter: "openrouter" };

/** Newest first, part by part as numbers: 10 before 9, 6.2 before 6. */
function compareVersions(a, b) {
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const difference = (b[i] ?? -1) - (a[i] ?? -1);
    if (difference !== 0) return difference;
  }
  return 0;
}

/** One line per thing to look at, or none when the catalogue is current. */
export function findings(catalogue, api) {
  const snapshot = new RegExp(catalogue.snapshotPattern, "i");
  const lines = [];
  for (const [kind, key] of Object.entries(PROVIDERS)) {
    const models = api[key]?.models;
    if (!models || Object.keys(models).length === 0) {
      lines.push(`${kind}: models.dev lists no models under "${key}".`);
      continue;
    }
    for (const { pattern, name, current } of catalogue.kinds[kind].families) {
      const family = `${kind}: ${name.replace(/[- ]?\{version\}/, "")}`;
      const re = new RegExp(pattern, "i");
      const versionOf = (id) => re.exec(id.replace(snapshot, ""))?.[1].split(/[.-]/).map(Number);
      const listed = Object.keys(models)
        .map((id) => ({ id, version: versionOf(id) }))
        .filter((m) => m.version);
      if (listed.length === 0) {
        lines.push(`${family}: no model matches \`${pattern}\`.`);
        continue;
      }
      if (!models[current]) lines.push(`${family}: the current id \`${current}\` isn't listed. It may be retired.`);
      else if (models[current].status === "deprecated") {
        lines.push(`${family}: the current id \`${current}\` is deprecated.`);
      }
      const [newest] = listed
        .filter((m) => models[m.id].status !== "deprecated")
        .sort((a, b) => compareVersions(a.version, b.version));
      if (newest && compareVersions(newest.version, versionOf(current)) < 0) {
        const released = models[newest.id].release_date;
        lines.push(`${family}: \`${newest.id}\` is newer than \`${current}\`${released ? ` (released ${released})` : ""}.`);
      }
    }
  }
  return lines;
}

function report(title, lines) {
  const summary = [`## ${title}`, "", ...lines, ""].join("\n");
  console.log(summary);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
}

async function main() {
  let api;
  try {
    const res = await fetch(API, { signal: AbortSignal.timeout(60_000) });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    api = await res.json();
  } catch (e) {
    report("Couldn't check the model catalogue", [`models.dev didn't answer: ${e instanceof Error ? e.message : e}`]);
    process.exitCode = 1;
    return;
  }
  const lines = findings(JSON.parse(readFileSync(CATALOGUE, "utf8")), api);
  if (lines.length === 0) {
    report("The model catalogue is current", []);
    return;
  }
  report("The model catalogue needs a look", [
    ...lines.map((line) => `- ${line}`),
    "",
    "Confirm each in the provider's own docs, then edit `apps/desktop/src/lib/model-catalogue.json`.",
  ]);
  process.exitCode = 1;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main();
