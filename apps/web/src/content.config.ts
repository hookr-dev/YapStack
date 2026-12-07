/**
 * Content contract for the marketing site. See CONTENT_GUIDE.md.
 *
 * Every collection is MDX under src/content/<collection>/. The URL of an entry
 * is its frontmatter `path`, not its file name. An empty or missing collection
 * directory is fine: the glob loader yields no entries and the routes that
 * depend on it render nothing.
 */
import { defineCollection } from "astro:content";
import { glob } from "astro/loaders";
import { z } from "astro/zod";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { DEMOS, FEATURE_GROUPS, SCREENSHOTS } from "./config/site";

/**
 * PascalCase names exported by @lucide/astro, including aliases. The
 * package's exports map is import-only (no ./package.json), so read the
 * source index from node_modules next to this app.
 */
const LUCIDE_NAMES: Set<string> = (() => {
  const pkg = join(process.cwd(), "node_modules/@lucide/astro");
  const names = new Set<string>();
  for (const file of ["src/icons/index.ts", "src/aliases/aliases.ts"]) {
    try {
      const text = readFileSync(join(pkg, file), "utf8");
      for (const m of text.matchAll(/as (\w+)/g)) names.add(m[1]!);
    } catch {
      /* fall through: validated by LucideIcon at render time instead */
    }
  }
  if (!names.size) console.warn("[content] could not read @lucide/astro icon names; icon names are not validated.");
  return names;
})();

export const toPascal = (kebab: string) =>
  kebab.replace(/(^|-)([a-z0-9])/g, (_, __, c: string) => c.toUpperCase());

const internalPath = z
  .string()
  .regex(/^\/([a-z0-9-]+\/)*$/, "must be an internal path with a leading and trailing slash, e.g. /features/rewind/");

const isoDay = z
  .union([z.date(), z.string().regex(/^\d{4}-\d{2}-\d{2}$/)])
  .transform((v) => (v instanceof Date ? v.toISOString().slice(0, 10) : v));

const base = z.object({
  title: z.string().min(1).max(60),
  description: z.string().min(1).max(155),
  h1: z.string().min(1),
  lede: z.string().min(1),
  primaryKeyword: z.string().min(1),
  keywords: z.array(z.string().min(1)).min(5).max(10),
  path: internalPath,
  order: z.number(),
  navLabel: z.string().min(1).max(28),
  summary: z.string().min(1).max(90),
  icon: z
    .string()
    .regex(/^[a-z0-9]+(-[a-z0-9]+)*$/, "lucide icon names are kebab-case, e.g. shield-check")
    .refine((name) => LUCIDE_NAMES.size === 0 || LUCIDE_NAMES.has(toPascal(name)), {
      message: "not a lucide icon name (see https://lucide.dev/icons)",
    }),
  screenshot: z.enum(SCREENSHOTS).optional(),
  demo: z.enum(DEMOS).optional(),
  badge: z.string().max(24).optional(),
  faq: z
    .array(z.object({ q: z.string().min(1), a: z.string().min(1) }))
    .min(3)
    .max(6)
    .optional(),
  related: z.array(internalPath).min(3).max(6).optional(),
  cta: z.object({ heading: z.string().min(1), body: z.string().min(1) }).optional(),
  updated: isoDay,
  ogType: z.enum(["website", "article"]).optional(),
  noindex: z.boolean().optional(),
});

const featureGroup = z.enum(FEATURE_GROUPS.map((g) => g.id) as [string, ...string[]]);

const loader = (dir: string) =>
  glob({ pattern: "**/*.{md,mdx}", base: `./src/content/${dir}` });

const features = defineCollection({
  loader: loader("features"),
  schema: base.extend({ group: featureGroup.optional() }),
});

const platforms = defineCollection({ loader: loader("platforms"), schema: base });
const useCases = defineCollection({ loader: loader("useCases"), schema: base });
const guides = defineCollection({ loader: loader("guides"), schema: base });

const pages = defineCollection({
  loader: loader("pages"),
  schema: base.extend({
    listing: z.enum(["features", "useCases", "alternatives", "guides"]).optional(),
  }),
});

const alternatives = defineCollection({
  loader: loader("alternatives"),
  schema: base.extend({
    competitor: z.string().min(1),
    comparison: z
      .array(z.object({ row: z.string().min(1), yapstack: z.string().min(1), competitor: z.string().min(1) }))
      .min(6)
      .max(12),
    competitorCheckedOn: isoDay,
    sources: z.array(z.object({ label: z.string().min(1), url: z.url() })).min(1),
  }),
});

export const collections = { features, platforms, alternatives, useCases, guides, pages };
