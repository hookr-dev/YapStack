#!/usr/bin/env node
// Writes one PNG per state and theme from the DEV-only state gallery
// (`?window=gallery`). Starts its own Vite dev server on a free port unless
// --url points at a running one.
//
//   pnpm gallery:screenshots [--url http://localhost:5173] [--out gallery-screenshots] [--only bubble-]
//
// Playwright isn't a repo dependency; the package script runs it through `npx -p`. The browser is the
// installed Google Chrome; set GALLERY_BROWSER_CHANNEL= (empty) to use
// Playwright's own Chromium instead (`npx playwright install chromium`).

import { spawn } from "node:child_process";
import { existsSync, mkdirSync } from "node:fs";
import { createServer } from "node:net";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const { values: args } = parseArgs({
  options: {
    url: { type: "string" },
    out: { type: "string", default: "gallery-screenshots" },
    only: { type: "string" },
  },
});

async function loadPlaywright() {
  try {
    return await import("playwright");
  } catch {
    // `npx -p playwright` puts its node_modules/.bin on PATH, not on the import path.
    for (const dir of (process.env.PATH ?? "").split(path.delimiter)) {
      const entry = path.join(dir, "..", "playwright", "index.mjs");
      if (dir.endsWith(path.join("node_modules", ".bin")) && existsSync(entry)) {
        return import(pathToFileURL(entry).href);
      }
    }
    throw new Error(
      "Playwright not found. Run it through the package script: pnpm gallery:screenshots",
    );
  }
}

function freePort() {
  return new Promise((resolve, reject) => {
    const srv = createServer();
    srv.once("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const { port } = srv.address();
      srv.close(() => resolve(port));
    });
  });
}

async function waitForHttp(url, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      if ((await fetch(url)).ok) return;
    } catch {
      // not listening yet
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error(`Dev server at ${url} did not respond within ${timeoutMs / 1000}s`);
}

async function startDevServer() {
  const port = await freePort();
  const child = spawn(
    "pnpm",
    ["--filter", "@yapstack/desktop", "exec", "vite", "--port", String(port), "--strictPort", "--host", "127.0.0.1"],
    { cwd: repoRoot, stdio: ["ignore", "ignore", "pipe"], detached: true },
  );
  let stderr = "";
  child.stderr.on("data", (d) => (stderr += d));
  const base = `http://127.0.0.1:${port}/`;
  const stop = () => {
    try {
      process.kill(-child.pid, "SIGTERM");
    } catch {
      // already exited
    }
  };
  try {
    await waitForHttp(base, 60_000);
  } catch (e) {
    stop();
    console.error(stderr);
    throw e;
  }
  return { base, stop };
}

const server = args.url ? { base: args.url.replace(/\/?$/, "/"), stop: () => {} } : await startDevServer();
const outDir = path.resolve(repoRoot, args.out);
mkdirSync(outDir, { recursive: true });

const { chromium } = await loadPlaywright();
const channel = process.env.GALLERY_BROWSER_CHANNEL ?? "chrome";
const browser = await chromium.launch(channel ? { channel } : {});
const errors = [];

try {
  const context = await browser.newContext({ deviceScaleFactor: 2 });
  const index = await context.newPage();
  await index.goto(`${server.base}?window=gallery`);
  await index.waitForSelector("[data-gallery-state]");
  const states = (
    await index.$$eval("[data-gallery-state]", (els) =>
      els.map((el) => ({
        id: el.dataset.galleryState,
        width: Number(el.dataset.width),
        height: Number(el.dataset.height),
      })),
    )
  ).filter((s) => !args.only || s.id.includes(args.only));
  await index.close();

  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(`${page.url()}: ${e.message}`));
  for (const state of states) {
    for (const theme of ["light", "dark"]) {
      await page.setViewportSize({ width: state.width, height: state.height });
      await page.goto(`${server.base}?window=gallery&state=${encodeURIComponent(state.id)}&theme=${theme}`);
      await page.waitForSelector("html[data-gallery-ready]", { state: "attached" });
      const file = path.join(outDir, `${state.id}.${theme}.png`);
      await page.screenshot({ path: file, animations: "disabled", omitBackground: true });
    }
  }
  console.log(`Wrote ${states.length * 2} screenshots to ${path.relative(repoRoot, outDir)}/`);
} finally {
  await browser.close();
  server.stop();
}

if (errors.length > 0) {
  console.error(`Page errors:\n${errors.join("\n")}`);
  process.exit(1);
}
