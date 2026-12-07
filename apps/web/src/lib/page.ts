/**
 * Helpers shared by the page templates: breadcrumb trails, JSON-LD per
 * collection, and detecting which visuals/blocks an MDX body already embeds
 * (so the template never shows the same screenshot, demo or CTA twice).
 */
import type { MarkdownHeading } from "astro";
import { SITE } from "../config/site";
import { COLLECTION_LABEL, hubFor, knownPaths, type AnyEntry, type CollectionName } from "./content";
import { abs, breadcrumbs, faqPage, softwareApplication, softwareSourceCode, techArticle, type JsonLd } from "./seo";

export interface Crumb {
  name: string;
  path: string;
}

/** Home › <hub> › <entry>. The hub is the collection's listing page if one exists. */
export async function trailFor(entry: AnyEntry): Promise<Crumb[]> {
  const home: Crumb = { name: "Home", path: "/" };
  const self: Crumb = { name: entry.data.navLabel, path: entry.data.path };
  const collection = entry.collection as CollectionName;
  if (collection === "pages") return [home, self];
  if (collection === "platforms") {
    const known = await knownPaths();
    return known.has("/download/") ? [home, { name: "Download", path: "/download/" }, self] : [home, self];
  }
  const hub = await hubFor(collection);
  if (hub && hub.data.path !== entry.data.path) return [home, { name: hub.data.navLabel || COLLECTION_LABEL[collection], path: hub.data.path }, self];
  return [home, self];
}

/** True when the MDX body embeds `<Tag ...name="value"...>` (or just `<Tag` when no name is given). */
export function bodyUses(entry: AnyEntry, tag: string, name?: string): boolean {
  const body = entry.body ?? "";
  if (!name) return new RegExp(`<${tag}[\\s/>]`).test(body);
  return new RegExp(`<${tag}\\b[^>]*\\bname=["']${name}["']`).test(body);
}

/** Internal paths the MDX body already links as <FeatureLinks paths={[...]} /> cards. */
export function bodyFeatureLinkPaths(entry: AnyEntry): Set<string> {
  const out = new Set<string>();
  for (const m of (entry.body ?? "").matchAll(/<FeatureLinks\b[^>]*>/g)) for (const p of m[0].matchAll(/["'](\/[^"']*)["']/g)) out.add(p[1]!);
  return out;
}

/** The caption the MDX body gives `<Tag name="value" caption="...">`, if any. */
export function bodyCaption(entry: AnyEntry, tag: string, name: string): string | undefined {
  const m = (entry.body ?? "").match(new RegExp(`<${tag}\\b[^>]*\\bname=["']${name}["'][^>]*>`));
  return m?.[0].match(/\bcaption=(?:"([^"]*)"|'([^']*)')/)?.slice(1).find(Boolean);
}

/**
 * The visuals a page hero shows: the frontmatter screenshot (wide, below the
 * copy) and demo (beside the copy). If the body embeds the same one, the hero
 * takes it over, with the body's caption, and the body copy is skipped.
 */
export function heroVisuals(entry: AnyEntry) {
  const d = entry.data;
  const shot = d.screenshot ? { name: d.screenshot, caption: bodyCaption(entry, "Screenshot", d.screenshot) } : undefined;
  const demo = d.demo ? { name: d.demo, caption: bodyCaption(entry, "Demo", d.demo) } : undefined;
  return { shot, demo };
}

/** Screenshot URLs (dark set) for SoftwareApplication.screenshot. */
export function screenshotUrls(images: { src: string }[]): string[] {
  return images.map((i) => abs(i.src));
}

const SOFTWARE_PATHS = new Set(["/download/", "/mac/", "/windows/"]);

export function jsonLdFor(entry: AnyEntry, trail: Crumb[], shots: string[]): JsonLd[] {
  const d = entry.data;
  const out: JsonLd[] = [];
  if (trail.length > 1) out.push(breadcrumbs(trail));
  if (entry.collection === "guides") {
    out.push(techArticle({ headline: d.h1, description: d.description, path: d.path, updated: d.updated, keywords: d.keywords }));
  }
  if (SOFTWARE_PATHS.has(d.path)) out.push(softwareApplication({ screenshots: shots }));
  if (d.path === "/open-source/") out.push(softwareSourceCode());
  if (d.faq?.length) out.push(faqPage(d.faq));
  return out;
}

/** Headings for the on-page TOC: H2s, with H3s nested only on guides. */
export function tocItems(headings: MarkdownHeading[], withH3 = false) {
  return headings.filter((h) => h.depth === 2 || (withH3 && h.depth === 3));
}

export const releasesUrl = SITE.releases;
