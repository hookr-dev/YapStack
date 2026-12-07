#!/usr/bin/env node
/**
 * Crawl the built site in dist/ and fail on broken internal links.
 *
 * Checks, all against the files on disk (no server needed):
 * - every internal href/src/srcset/og:image resolves to a file in dist/
 *   (or to a rule in dist/_redirects), and #fragments exist on the target page;
 * - internal page links use the trailing slash (trailingSlash: "always");
 * - no orphan pages: every indexable page is linked from another page;
 * - sitemap-index.xml -> sitemap-*.xml lists exactly the indexable pages;
 * - robots.txt points at the sitemap index;
 * - llms.txt lists every indexable page and llms-full.txt carries each one.
 *
 * Usage: node scripts/check-links.mjs [distDir]   (run after `astro build`)
 */
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve, sep } from "node:path";

const SITE = "https://yapstack.app";
const DIST = resolve(process.argv[2] ?? new URL("../dist", import.meta.url).pathname);

if (!existsSync(join(DIST, "index.html"))) {
  console.error(`check-links: ${DIST} has no index.html. Run \`pnpm build\` first.`);
  process.exit(2);
}

/** @param {string} dir @returns {string[]} */
const walk = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = join(dir, e.name);
    return e.isDirectory() ? walk(p) : [p];
  });

const errors = [];
const fail = (msg) => errors.push(msg);

/** dist file -> site path ("/features/rewind/", "/404.html"). */
const pathOf = (file) => {
  const rel = "/" + relative(DIST, file).split(sep).join("/");
  return rel.endsWith("/index.html") ? rel.slice(0, -"index.html".length) : rel;
};

const htmlFiles = walk(DIST).filter((f) => f.endsWith(".html"));
/** @type {Map<string, {file: string, html: string, ids: Set<string>, noindex: boolean, canonical?: string}>} */
const pages = new Map();
for (const file of htmlFiles) {
  const html = readFileSync(file, "utf8");
  const ids = new Set([...html.matchAll(/\sid=(?:"([^"]+)"|'([^']+)')/g)].map((m) => m[1] ?? m[2]));
  const robots = html.match(/<meta name="robots" content="([^"]*)"/)?.[1] ?? "";
  const canonical = html.match(/<link rel="canonical" href="([^"]*)"/)?.[1];
  pages.set(pathOf(file), { file, html, ids, noindex: /noindex/.test(robots), canonical });
}

/** Sources of dist/_redirects rules (exact paths). */
const redirects = new Set();
if (existsSync(join(DIST, "_redirects"))) {
  for (const line of readFileSync(join(DIST, "_redirects"), "utf8").split("\n")) {
    const src = line.trim().split(/\s+/)[0];
    if (src && !src.startsWith("#")) redirects.add(src);
  }
}

/** Does a site path exist in dist? Returns the page key for HTML targets. */
function resolveTarget(pathname) {
  let p;
  try {
    p = decodeURIComponent(pathname);
  } catch {
    return { ok: false };
  }
  if (redirects.has(p) || redirects.has(p.replace(/\/$/, ""))) return { ok: true, redirect: true };
  if (pages.has(p)) return { ok: true, page: p };
  const onDisk = join(DIST, p);
  if (!onDisk.startsWith(DIST)) return { ok: false };
  if (existsSync(onDisk) && statSync(onDisk).isFile()) return { ok: true };
  if (!p.endsWith("/") && pages.has(p + "/")) return { ok: true, page: p + "/", missingSlash: true };
  return { ok: false };
}

/** Internal URL -> URL object, or null for external/special links. */
function internal(raw, fromPath) {
  const v = raw.trim().replace(/&amp;/g, "&");
  if (!v || /^(mailto:|tel:|javascript:|data:|blob:)/i.test(v)) return null;
  let u;
  try {
    u = new URL(v, SITE + fromPath);
  } catch {
    return { bad: true };
  }
  if (u.origin !== SITE) return null;
  return u;
}

/** Strip <script>/<style>/<template> bodies and comments so their text is never read as markup. */
const markupOnly = (html) =>
  html
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, "")
    .replace(/<style\b[^>]*>[\s\S]*?<\/style>/gi, "");

/** @type {Map<string, Set<string>>} page -> pages that link to it */
const inbound = new Map([...pages.keys()].map((k) => [k, new Set()]));
let checked = 0;

for (const [from, page] of pages) {
  const html = markupOnly(page.html);
  /** @type {{ kind: string, value: string }[]} */
  const refs = [];
  for (const m of html.matchAll(/<(a|link|img|source|script|use|image|video|audio|iframe)\b([^>]*)>/gi)) {
    const tag = m[1].toLowerCase();
    const attrs = m[2];
    for (const a of attrs.matchAll(/\s(href|src|xlink:href|poster)=(?:"([^"]*)"|'([^']*)')/gi)) {
      refs.push({ kind: `${tag}[${a[1]}]`, value: a[2] ?? a[3] });
    }
    for (const a of attrs.matchAll(/\s(srcset|imagesrcset)=(?:"([^"]*)"|'([^']*)')/gi)) {
      for (const part of (a[2] ?? a[3]).split(",")) {
        const url = part.trim().split(/\s+/)[0];
        if (url) refs.push({ kind: `${tag}[${a[1]}]`, value: url });
      }
    }
  }
  for (const m of html.matchAll(/<meta\s+(?:property|name)="(og:image|twitter:image|og:url)"\s+content="([^"]*)"/g)) {
    refs.push({ kind: `meta[${m[1]}]`, value: m[2] });
  }
  for (const m of html.matchAll(/url\((['"]?)(\/[^'")]+)\1\)/g)) refs.push({ kind: "css url()", value: m[2] });

  for (const { kind, value } of refs) {
    const u = internal(value, from);
    if (!u) continue;
    checked++;
    if (u.bad) {
      fail(`${from}: ${kind} unparseable URL "${value}"`);
      continue;
    }
    const t = resolveTarget(u.pathname);
    if (!t.ok) {
      fail(`${from}: ${kind} -> ${u.pathname} does not exist`);
      continue;
    }
    if (t.missingSlash) fail(`${from}: ${kind} -> ${u.pathname} is missing its trailing slash`);
    if (t.page && kind.startsWith("a[")) {
      if (t.page !== from) inbound.get(t.page)?.add(from);
      const frag = u.hash.slice(1);
      if (frag && frag !== "top" && !pages.get(t.page).ids.has(decodeURIComponent(frag))) {
        fail(`${from}: ${kind} -> ${u.pathname}#${frag}: no element with that id`);
      }
    }
  }
}

const isIndexable = (p, page) => !page.noindex && p !== "/404.html" && !p.startsWith("/404");
const indexable = [...pages].filter(([p, page]) => isIndexable(p, page)).map(([p]) => p);

// Canonicals point at the page itself.
for (const p of indexable) {
  const c = pages.get(p).canonical;
  if (c !== SITE + p) fail(`${p}: canonical is ${c ?? "missing"}, expected ${SITE + p}`);
}

// Orphans.
for (const p of indexable) {
  if (p === "/") continue;
  if (!inbound.get(p)?.size) fail(`${p}: orphan page (no other page links to it)`);
}

// Sitemap.
const sitemapIndex = join(DIST, "sitemap-index.xml");
const sitemapUrls = new Set();
if (!existsSync(sitemapIndex)) fail("sitemap-index.xml is missing");
else {
  for (const m of readFileSync(sitemapIndex, "utf8").matchAll(/<loc>([^<]+)<\/loc>/g)) {
    const child = join(DIST, new URL(m[1]).pathname);
    if (!existsSync(child)) {
      fail(`sitemap-index.xml lists ${m[1]}, which is not in dist/`);
      continue;
    }
    for (const u of readFileSync(child, "utf8").matchAll(/<loc>([^<]+)<\/loc>/g)) sitemapUrls.add(u[1]);
  }
  for (const u of sitemapUrls) {
    const { origin, pathname } = new URL(u);
    const page = pages.get(pathname);
    if (origin !== SITE) fail(`sitemap: ${u} is not on ${SITE}`);
    else if (!page) fail(`sitemap: ${u} does not exist (404)`);
    else if (!isIndexable(pathname, page)) fail(`sitemap: ${u} is noindex but listed`);
  }
  for (const p of indexable) if (!sitemapUrls.has(SITE + p)) fail(`sitemap: ${p} is indexable but not listed`);
}

// robots.txt.
const robotsFile = join(DIST, "robots.txt");
if (!existsSync(robotsFile)) fail("robots.txt is missing");
else {
  const robots = readFileSync(robotsFile, "utf8");
  if (!robots.includes(`Sitemap: ${SITE}/sitemap-index.xml`)) fail("robots.txt: no Sitemap line for the sitemap index");
  if (/^Disallow:\s*\/\s*$/m.test(robots)) fail("robots.txt: disallows the whole site");
}

// llms.txt / llms-full.txt.
for (const [name, needle] of [
  ["llms.txt", (p) => `](${SITE + p})`],
  ["llms-full.txt", (p) => `URL: ${SITE + p}`],
]) {
  const f = join(DIST, name);
  if (!existsSync(f)) {
    fail(`${name} is missing`);
    continue;
  }
  const text = readFileSync(f, "utf8");
  for (const p of indexable) if (!text.includes(needle(p))) fail(`${name}: does not include ${p}`);
  for (const m of text.matchAll(/https:\/\/yapstack\.app(\/[^\s)"'>\]*]*)/g)) {
    const t = resolveTarget(m[1].replace(/[#?].*$/, ""));
    if (!t.ok) fail(`${name}: links ${m[1]}, which does not exist`);
  }
}

// Links into the repo (github.com/.../blob/main/<file>) point at files that exist in this checkout.
const REPO_ROOT = resolve(new URL("../../..", import.meta.url).pathname);
const repoLinks = new Set();
for (const f of [...htmlFiles, join(DIST, "llms.txt"), join(DIST, "llms-full.txt")].filter(existsSync)) {
  for (const m of readFileSync(f, "utf8").matchAll(/https:\/\/github\.com\/hookr-dev\/YapStack\/(?:blob|tree)\/main\/([^"'#?)<>\s]+)/g)) repoLinks.add(m[1]);
}
for (const p of repoLinks) if (!existsSync(join(REPO_ROOT, decodeURIComponent(p)))) fail(`links ${p} on GitHub, which is not in the repo`);

const summary = `check-links: ${pages.size} pages, ${checked} internal references, ${indexable.length} indexable, ${sitemapUrls.size} in sitemap`;
if (errors.length) {
  console.error(`${summary}\n\n${errors.length} problem(s):\n- ${errors.join("\n- ")}`);
  process.exit(1);
}
console.log(`${summary}. All good.`);
