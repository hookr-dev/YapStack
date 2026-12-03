import { getCollection, type CollectionEntry } from "astro:content";

export const COLLECTIONS = ["features", "platforms", "alternatives", "useCases", "guides", "pages"] as const;
export type CollectionName = (typeof COLLECTIONS)[number];
export type AnyEntry = CollectionEntry<CollectionName>;

/** Paths rendered by dedicated routes, never by [...path].astro. */
export const RESERVED_PATHS = new Set(["/", "/404/", "/changelog/"]);

/** Built-in routes that exist without a content entry. */
export const STATIC_ROUTES: Record<string, { label: string; summary: string }> = {
  "/": { label: "Home", summary: "Private meeting memory you own." },
  "/changelog/": { label: "Changelog", summary: "What changed in each release." },
};

const byOrder = <T extends { data: { order: number; navLabel: string } }>(a: T, b: T) =>
  a.data.order - b.data.order || a.data.navLabel.localeCompare(b.data.navLabel);

let cache: Promise<Record<CollectionName, AnyEntry[]>> | undefined;

/** All entries of every collection, each list sorted by `order`. */
export function loadAll(): Promise<Record<CollectionName, AnyEntry[]>> {
  cache ??= (async () => {
    const out = {} as Record<CollectionName, AnyEntry[]>;
    for (const name of COLLECTIONS) {
      const list = (await getCollection(name)) as AnyEntry[];
      out[name] = [...list].sort(byOrder);
    }
    return out;
  })();
  return cache;
}

export async function allEntries(): Promise<AnyEntry[]> {
  const all = await loadAll();
  return COLLECTIONS.flatMap((c) => all[c]);
}

export async function entryByPath(path: string): Promise<AnyEntry | undefined> {
  return (await allEntries()).find((e) => e.data.path === path);
}

/** Paths that will exist in the build (entries + static routes). */
export async function knownPaths(): Promise<Set<string>> {
  const set = new Set(Object.keys(STATIC_ROUTES));
  for (const e of await allEntries()) set.add(e.data.path);
  set.delete("/404/");
  return set;
}

export interface LinkItem {
  path: string;
  label: string;
  summary: string;
  icon: string;
  badge?: string;
  collection?: CollectionName;
  screenshot?: string;
  demo?: string;
  h1?: string;
}

export const toLink = (e: AnyEntry): LinkItem => ({
  path: e.data.path,
  label: e.data.navLabel,
  summary: e.data.summary,
  icon: e.data.icon,
  badge: e.data.badge,
  collection: e.collection as CollectionName,
  screenshot: e.data.screenshot,
  demo: e.data.demo,
  h1: e.data.h1,
});

/** Resolve internal paths to link items, warning on (and skipping) unknown ones. */
export async function resolveLinks(paths: readonly string[] | undefined, from?: string): Promise<LinkItem[]> {
  if (!paths?.length) return [];
  const entries = await allEntries();
  const out: LinkItem[] = [];
  for (const p of paths) {
    const e = entries.find((x) => x.data.path === p);
    if (e) out.push(toLink(e));
    else if (STATIC_ROUTES[p]) out.push({ path: p, label: STATIC_ROUTES[p].label, summary: STATIC_ROUTES[p].summary, icon: p === "/" ? "house" : "scroll-text" });
    else console.warn(`[content] ${from ?? "?"} links to ${p}, which has no page yet; skipped.`);
  }
  return out;
}

/** Hub page entry for a collection, if one exists. */
export async function hubFor(collection: CollectionName): Promise<AnyEntry | undefined> {
  const all = await loadAll();
  return all.pages.find((p) => "listing" in p.data && p.data.listing === collection);
}

export const COLLECTION_LABEL: Record<CollectionName, string> = {
  features: "Features",
  platforms: "Download",
  alternatives: "Compare",
  useCases: "Use cases",
  guides: "Guides",
  pages: "",
};
