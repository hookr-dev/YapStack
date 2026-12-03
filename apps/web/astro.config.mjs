// @ts-check
import { defineConfig, sharpImageService } from "astro/config";
import mdx from "@astrojs/mdx";
import sitemap from "@astrojs/sitemap";
import tailwindcss from "@tailwindcss/vite";
import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { readdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const SITE = "https://yapstack.app";

/**
 * Paths that are never listed in the sitemap.
 * @param {string} page
 */
function excludedFromSitemap(page) {
  const { pathname } = new URL(page);
  return pathname === "/404/" || pathname === "/404" || pathname.startsWith("/s/");
}

/**
 * Sitemap <lastmod> per page: the frontmatter `updated` day of the content
 * entry whose `path` is that page. Pages without an entry (the homepage) take
 * the newest day of any entry.
 * @returns {Map<string, string>}
 */
function lastModByPath() {
  const dir = fileURLToPath(new URL("./src/content", import.meta.url));
  /** @type {Map<string, string>} */
  const out = new Map();
  for (const e of readdirSync(dir, { recursive: true, withFileTypes: true })) {
    if (!e.isFile() || !/\.mdx?$/.test(e.name)) continue;
    const fm = readFileSync(join(e.parentPath, e.name), "utf8").match(/^---\n([\s\S]*?)\n---/)?.[1] ?? "";
    const path = fm.match(/^path:\s*"?([^"\n]+)"?/m)?.[1];
    const day = fm.match(/^updated:\s*"?(\d{4}-\d{2}-\d{2})/m)?.[1];
    if (path && day) out.set(path, day);
  }
  return out;
}
/**
 * The newest release `date` in src/data/changelog.ts. /changelog/ has no
 * content entry, so without this its <lastmod> would never move on a release.
 * @returns {string | undefined}
 */
function newestChangelogDay() {
  const file = fileURLToPath(new URL("./src/data/changelog.ts", import.meta.url));
  const days = [...readFileSync(file, "utf8").matchAll(/^\s*date:\s*"(\d{4}-\d{2}-\d{2})"/gm)].map((m) => m[1]);
  return days.sort().at(-1);
}

const LASTMOD = lastModByPath();
const CHANGELOG_DAY = newestChangelogDay();
if (CHANGELOG_DAY) LASTMOD.set("/changelog/", CHANGELOG_DAY);
const NEWEST = [...LASTMOD.values()].sort().at(-1);

/**
 * After the build, hash every inline <script> in dist/*.html and write the
 * hashes into dist/_headers (placeholder __CSP_SCRIPT_HASHES__), so the CSP
 * allows exactly the scripts Astro inlined and nothing else.
 * @returns {import("astro").AstroIntegration}
 */
function cspHashes() {
  return {
    name: "yapstack:csp-hashes",
    hooks: {
      "astro:build:done": async ({ dir, logger }) => {
        const root = fileURLToPath(dir);
        /** @param {string} d @returns {Promise<string[]>} */
        const walk = async (d) => {
          const out = [];
          for (const e of await readdir(d, { withFileTypes: true })) {
            const p = join(d, e.name);
            if (e.isDirectory()) out.push(...(await walk(p)));
            else if (e.name.endsWith(".html")) out.push(p);
          }
          return out;
        };
        const hashes = new Set();
        for (const file of await walk(root)) {
          const html = await readFile(file, "utf8");
          for (const m of html.matchAll(/<script(?![^>]*\bsrc=)([^>]*)>([\s\S]*?)<\/script>/g)) {
            if (/type="application\/ld\+json"/.test(m[1])) continue;
            hashes.add(`'sha256-${createHash("sha256").update(m[2]).digest("base64")}'`);
          }
        }
        const headersPath = join(root, "_headers");
        const headers = await readFile(headersPath, "utf8");
        await writeFile(headersPath, headers.replaceAll("__CSP_SCRIPT_HASHES__", [...hashes].sort().join(" ")));
        logger.info(`CSP: ${hashes.size} inline script hash(es) written to _headers`);
      },
    },
  };
}

export default defineConfig({
  site: SITE,
  output: "static",
  trailingSlash: "always",
  build: { format: "directory" },
  image: { service: sharpImageService() },
  integrations: [
    mdx(),
    sitemap({
      filter: (page) => !excludedFromSitemap(page),
      serialize(item) {
        const day = LASTMOD.get(new URL(item.url).pathname) ?? NEWEST;
        return day ? { ...item, lastmod: day } : item;
      },
    }),
    cspHashes(),
  ],
  markdown: {
    shikiConfig: {
      themes: { light: "github-light", dark: "github-dark-dimmed" },
      defaultColor: false,
      wrap: false,
    },
  },
  vite: {
    plugins: [tailwindcss()],
  },
});
