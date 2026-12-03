#!/usr/bin/env node
/**
 * SEO + asset audit of the built site in dist/. Fails on:
 * - <title> missing, duplicated, or over 60 characters;
 * - meta description missing, duplicated, or over 155 characters;
 * - meta keywords missing (indexable pages);
 * - not exactly one <h1>;
 * - canonical missing, not absolute, not self, or without a trailing slash;
 * - og:image not absolute or not in dist/;
 * - JSON-LD that is not valid JSON, or missing a required type:
 *   SoftwareApplication on / /download/ /mac/ /windows/, BreadcrumbList on
 *   every indexable non-home page, FAQPage exactly when an FAQ renders, with
 *   each question and answer matching the visible text;
 * - <img> without alt, width or height; theme-pair images (only-dark /
 *   only-light) that are not one of each;
 * - more JavaScript than the budget on content pages (gzip, static imports).
 *
 * Prints a per-page table. Usage: node scripts/check-seo.mjs [distDir] [--table]
 */
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { gzipSync } from "node:zlib";

const SITE = "https://yapstack.app";
const args = process.argv.slice(2);
const DIST = resolve(args.find((a) => !a.startsWith("--")) ?? new URL("../dist", import.meta.url).pathname);
const SHOW_TABLE = args.includes("--table");
/** gzip budget for JS on content pages; the homepage carries the scroll story. */
const JS_BUDGET = { content: 40 * 1024, home: 60 * 1024 };
const SOFTWARE_PATHS = new Set(["/", "/download/", "/mac/", "/windows/"]);

if (!existsSync(join(DIST, "index.html"))) {
  console.error(`check-seo: ${DIST} has no index.html. Run \`pnpm build\` first.`);
  process.exit(2);
}

const walk = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = join(dir, e.name);
    return e.isDirectory() ? walk(p) : [p];
  });
const pathOf = (file) => {
  const rel = "/" + relative(DIST, file).split(sep).join("/");
  return rel.endsWith("/index.html") ? rel.slice(0, -"index.html".length) : rel;
};

const ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " ", "#39": "'", "#x27": "'" };
const decode = (s) =>
  s.replace(/&(#x[0-9a-f]+|#\d+|\w+);/gi, (m, e) => {
    if (e[0] === "#") return String.fromCodePoint(e[1].toLowerCase() === "x" ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10));
    return ENTITIES[e] ?? m;
  });
const norm = (s) => decode(s).replace(/[‘’]/g, "'").replace(/[“”]/g, '"').replace(/\s+/g, " ").trim();
/** Visible-ish text of the <body>: no scripts, styles, templates or tags. */
const visibleText = (html) =>
  norm(
    (html.match(/<body[\s\S]*<\/body>/)?.[0] ?? html)
      .replace(/<!--[\s\S]*?-->/g, " ")
      .replace(/<(script|style|template|svg)\b[\s\S]*?<\/\1>/gi, " ")
      .replace(/<[^>]+>/g, " "),
  );
/** Inline markdown -> the text a reader sees. */
const mdText = (s) => s.replace(/\[([^\]]+)\]\([^)]+\)/g, "$1").replace(/`|\*\*/g, "");

/** Attribute value; "" for a bare boolean attribute (`<img alt>`); undefined when absent. */
const attr = (tag, name) => {
  const m = tag.match(new RegExp(`\\s${name}(?:=(?:"([^"]*)"|'([^']*)'|([^\\s>]+)))?(?=[\\s/>])`, "i"));
  return m ? decode(m[1] ?? m[2] ?? m[3] ?? "") : undefined;
};
const meta = (html, key) => {
  for (const m of html.matchAll(/<meta\b[^>]*>/gi)) {
    if (attr(m[0], "name") === key || attr(m[0], "property") === key) return attr(m[0], "content");
  }
  return undefined;
};

const gz = (buf) => gzipSync(buf, { level: 9 }).length;
const jsCache = new Map();
/** gzip bytes of a JS module and its static imports (each counted once per page). */
function jsClosure(file, seen) {
  if (seen.has(file) || !existsSync(file)) return 0;
  seen.add(file);
  if (!jsCache.has(file)) jsCache.set(file, readFileSync(file));
  const src = jsCache.get(file);
  let total = gz(src);
  const text = src.toString("utf8");
  for (const m of text.matchAll(/(?:^|[;\s}])import\s*(?:[\w*{}\s,$]+from\s*)?["']([^"']+)["']/g)) {
    const spec = m[1];
    if (!spec.startsWith(".") && !spec.startsWith("/")) continue;
    total += jsClosure(spec.startsWith("/") ? join(DIST, spec) : resolve(dirname(file), spec), seen);
  }
  return total;
}

const errors = [];
const warnings = [];
const rows = [];
const titles = new Map();
const descriptions = new Map();

for (const file of walk(DIST).filter((f) => f.endsWith(".html"))) {
  const path = pathOf(file);
  const html = readFileSync(file, "utf8");
  const head = html.match(/<head[\s\S]*?<\/head>/)?.[0] ?? "";
  const err = (m) => errors.push(`${path}: ${m}`);
  const warn = (m) => warnings.push(`${path}: ${m}`);
  const robots = meta(html, "robots") ?? "";
  const indexable = !/noindex/.test(robots);

  // Title / description / keywords.
  const title = norm(head.match(/<title>([\s\S]*?)<\/title>/)?.[1] ?? "");
  if (!title) err("no <title>");
  else if (title.length > 60) err(`title is ${title.length} chars (max 60): "${title}"`);
  if (title) titles.set(title, [...(titles.get(title) ?? []), path]);
  const description = norm(meta(html, "description") ?? "");
  if (!description) err("no meta description");
  else if (description.length > 155) err(`meta description is ${description.length} chars (max 155)`);
  if (description) descriptions.set(description, [...(descriptions.get(description) ?? []), path]);
  const keywords = meta(html, "keywords");
  if (indexable && !keywords) err("no meta keywords");

  // Headings.
  const h1s = [...html.matchAll(/<h1\b/gi)].length;
  if (h1s !== 1) err(`${h1s} <h1> elements (want exactly 1)`);

  // Canonical.
  const canonical = head.match(/<link\b[^>]*rel="canonical"[^>]*>/)?.[0];
  const href = canonical && attr(canonical, "href");
  if (indexable) {
    if (!href) err("no canonical");
    else if (href !== SITE + path) err(`canonical ${href} is not ${SITE + path}`);
    else if (!href.endsWith("/")) err(`canonical ${href} has no trailing slash`);
  }

  // Open Graph image.
  const og = meta(html, "og:image");
  if (!og) err("no og:image");
  else if (!og.startsWith(`${SITE}/`)) err(`og:image is not absolute on ${SITE}: ${og}`);
  else if (!existsSync(join(DIST, new URL(og).pathname))) err(`og:image ${og} is not in dist/`);
  if (!meta(html, "og:image:alt")) err("no og:image:alt");

  // JSON-LD.
  const types = [];
  let faqLd;
  for (const m of html.matchAll(/<script type="application\/ld\+json"[^>]*>([\s\S]*?)<\/script>/g)) {
    let data;
    try {
      data = JSON.parse(m[1]);
    } catch (e) {
      err(`JSON-LD is not valid JSON (${e.message})`);
      continue;
    }
    for (const node of [data, ...(data["@graph"] ?? [])].flat()) {
      if (!node?.["@type"]) continue;
      if (node["@context"] && node["@context"] !== "https://schema.org") err(`JSON-LD @context is ${node["@context"]}`);
      const t = [node["@type"]].flat();
      types.push(...t);
      if (t.includes("FAQPage")) faqLd = node;
      if (t.includes("BreadcrumbList")) {
        const items = node.itemListElement ?? [];
        const last = items.at(-1)?.item;
        if (last !== SITE + path) err(`BreadcrumbList ends at ${last}, not this page`);
        for (const it of items) if (!String(it.item).startsWith(`${SITE}/`) || !String(it.item).endsWith("/")) err(`BreadcrumbList item ${it.item} is not an absolute slash URL`);
      }
      if (t.includes("SoftwareApplication") || t.includes("BusinessApplication")) {
        for (const k of ["name", "operatingSystem", "applicationCategory", "offers"]) if (!node[k]) err(`SoftwareApplication has no ${k}`);
        if (node.aggregateRating || node.review) err("SoftwareApplication carries ratings/reviews");
      }
    }
  }
  const hasSoftware = types.some((t) => t === "SoftwareApplication" || t === "BusinessApplication" || t === "WebApplication");
  if (indexable && SOFTWARE_PATHS.has(path) && !hasSoftware) err("no SoftwareApplication JSON-LD");
  if (indexable && path !== "/" && !types.includes("BreadcrumbList")) err("no BreadcrumbList JSON-LD");
  const text = visibleText(html);
  const faqRendered = /<details\b[^>]*class="[^"]*faq-item/.test(html) || /data-faq\b/.test(html);
  if (faqRendered && !faqLd) err("an FAQ renders but there is no FAQPage JSON-LD");
  if (faqLd && !faqRendered) err("FAQPage JSON-LD but no FAQ renders");
  if (faqLd) {
    for (const q of faqLd.mainEntity ?? []) {
      const name = norm(q.name ?? "");
      const answer = norm(mdText(q.acceptedAnswer?.text ?? ""));
      if (!text.includes(name)) err(`FAQPage question not in visible text: "${name}"`);
      if (!text.includes(answer)) err(`FAQPage answer not in visible text: "${answer.slice(0, 70)}…"`);
      if (/\]\(|`/.test(q.acceptedAnswer?.text ?? "")) err(`FAQPage answer carries markdown syntax: "${q.name}"`);
    }
  }

  // Images.
  const body = html.match(/<body[\s\S]*<\/body>/)?.[0] ?? "";
  let imgs = 0;
  for (const m of body.matchAll(/<img\b[^>]*>/gi)) {
    imgs++;
    const tag = m[0];
    const src = attr(tag, "src") ?? "";
    if (attr(tag, "alt") === undefined) err(`<img src="${src}"> has no alt`);
    if (!attr(tag, "width") || !attr(tag, "height")) err(`<img src="${src}"> has no width/height`);
    if (/\.(png|jpe?g)$/i.test(src) && !src.startsWith("data:")) warn(`<img src="${src}"> is not avif/webp`);
  }
  const lightPics = [...body.matchAll(/<picture\b[^>]*class="[^"]*\bonly-light\b/g)].length;
  const darkPics = [...body.matchAll(/<picture\b[^>]*class="[^"]*\bonly-dark\b/g)].length;
  if (darkPics !== lightPics) err(`theme screenshot pairs unbalanced: ${darkPics} dark vs ${lightPics} light <picture>`);

  // Assets.
  const seen = new Set();
  let js = 0;
  for (const m of html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)) {
    const src = attr(`<x${m[1]}>`, "src");
    if (src?.startsWith("/")) js += jsClosure(join(DIST, src.split("?")[0]), seen);
    else if (!/application\/ld\+json/.test(m[1])) js += gz(Buffer.from(m[2]));
  }
  for (const m of head.matchAll(/<link\b[^>]*rel="modulepreload"[^>]*>/g)) js += jsClosure(join(DIST, attr(m[0], "href")), seen);
  let css = 0;
  for (const m of head.matchAll(/<link\b[^>]*rel="stylesheet"[^>]*>/g)) {
    const f = join(DIST, attr(m[0], "href"));
    if (existsSync(f)) css += gz(readFileSync(f));
  }
  for (const m of html.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style>/g)) css += gz(Buffer.from(m[1]));
  const budget = path === "/" ? JS_BUDGET.home : JS_BUDGET.content;
  if (js > budget) err(`ships ${(js / 1024).toFixed(1)} KB gz of JS (budget ${budget / 1024} KB)`);
  const fontPreload = /<link\b[^>]*rel="preload"[^>]*as="font"/.test(head);
  if (!fontPreload) err("no font preload");

  rows.push({
    path,
    title: title.length,
    desc: description.length,
    kw: keywords ? keywords.split(",").length : 0,
    h1: h1s,
    ld: [...new Set(types)].join(","),
    imgs,
    js: (js / 1024).toFixed(1),
    css: (css / 1024).toFixed(1),
  });
}

for (const [t, ps] of titles) if (ps.length > 1) errors.push(`duplicate <title> "${t}" on ${ps.join(", ")}`);
for (const ps of descriptions.values()) if (ps.length > 1) errors.push(`duplicate meta description on ${ps.join(", ")}`);

// Fonts: every @font-face in the shipped CSS swaps.
for (const f of walk(join(DIST, "_astro")).filter((f) => f.endsWith(".css"))) {
  for (const m of readFileSync(f, "utf8").matchAll(/@font-face\s*{([^}]*)}/g)) {
    if (!/font-display:\s*swap/.test(m[1])) errors.push(`${relative(DIST, f)}: @font-face without font-display: swap`);
  }
}

if (SHOW_TABLE) {
  rows.sort((a, b) => a.path.localeCompare(b.path));
  console.log("| path | title | desc | kw | h1 | JSON-LD | img | JS KB gz | CSS KB gz |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- |");
  for (const r of rows) console.log(`| ${r.path} | ${r.title} | ${r.desc} | ${r.kw} | ${r.h1} | ${r.ld} | ${r.imgs} | ${r.js} | ${r.css} |`);
  console.log("");
}
for (const w of warnings) console.warn(`warning: ${w}`);
const summary = `check-seo: ${rows.length} pages audited`;
if (errors.length) {
  console.error(`${summary}\n\n${errors.length} problem(s):\n- ${errors.join("\n- ")}`);
  process.exit(1);
}
console.log(`${summary}. All good.`);
