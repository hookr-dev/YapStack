import data from "./model-catalogue.json";
import type { AIProviderKind, Provider } from "./ai";

/**
 * The bundled model catalogue and the rules that turn a provider's raw model
 * list into what a picker shows. The data lives in `model-catalogue.json`,
 * which the iPhone app reads too; both platforms check these rules against
 * `model-catalogue-vectors.json`.
 *
 * A provider's list is advisory (ADR 0012): nothing here decides whether a
 * stored choice runs. It only decides what is offered, and in which group.
 */

/**
 * Where a model sits in a picker.
 * - `recommended`: a current model the catalogue names for this kind, shown first.
 * - `added`: a model id the user added by hand, shown first.
 * - `listed`: a current model from a kind with no curated list (local and
 *   custom servers, which list only what the user installed), shown first.
 * - `more`: a current model the catalogue doesn't name, in a collapsed group.
 * - `older`: a dated snapshot or an older family, in a collapsed group.
 */
export type ModelGroup = "recommended" | "added" | "listed" | "more" | "older";

export interface CatalogueModel {
  id: string;
  /** The catalogue's display name, or the id when it has none. */
  name: string;
  group: ModelGroup;
  /** The catalogue's default for this kind. */
  isDefault: boolean;
}

export interface ProviderCatalogue {
  /** Text models offered in the picker, in display order. */
  models: CatalogueModel[];
  /** Text models the user hid from the picker. */
  hidden: CatalogueModel[];
  /** Listed ids left out because YapStack can't use them to write text. */
  notText: string[];
}

interface KindData {
  models: { id: string; name: string; isDefault?: boolean }[];
  olderPatterns: string[];
  notTextPatterns: string[];
}

const KINDS = data.kinds as Record<AIProviderKind, KindData>;
const compile = (patterns: string[]) => patterns.map((p) => new RegExp(p, "i"));
const SNAPSHOT = new RegExp(data.snapshotPattern, "i");
const NOT_TEXT = compile(data.notTextPatterns);
const RULES = Object.fromEntries(
  Object.entries(KINDS).map(([kind, k]) => [
    kind,
    { older: compile(k.olderPatterns), notText: compile(k.notTextPatterns) },
  ]),
) as Record<AIProviderKind, { older: RegExp[]; notText: RegExp[] }>;

/** What every model list calls each group. */
export const GROUP_LABEL: Record<ModelGroup, string> = {
  recommended: "Recommended",
  added: "Added by you",
  listed: "Listed",
  more: "More models",
  older: "Older models",
};

/** The groups a picker shows up front; the rest sit in collapsed groups. */
export const UP_FRONT_GROUPS: ReadonlySet<ModelGroup> = new Set(["recommended", "added", "listed"]);

/** False for embeddings, speech, image, moderation and realtime models, and for models that need an API YapStack doesn't call. */
export function isTextModel(kind: AIProviderKind, id: string): boolean {
  return ![...NOT_TEXT, ...RULES[kind].notText].some((re) => re.test(id));
}

function isOlder(kind: AIProviderKind, id: string): boolean {
  return SNAPSHOT.test(id) || RULES[kind].older.some((re) => re.test(id));
}

const FULL_DATE = /-(\d{4})-(\d{2})-(\d{2})$/;
const SHORT_DATE = /-(\d{4})$/;

/**
 * Where an older model sorts, newest first. The kind's `olderPatterns` are
 * listed newest family first, so the family's index comes first. A dated
 * snapshot of a model offered up front sorts before every family; anything
 * else no family names sorts after them all. Within a family: the plain id,
 * then full-dated snapshots newest first, then four-digit snapshots highest
 * first. Ties keep the provider's order.
 */
function olderSortKey(kind: AIProviderKind, id: string, upFront: ReadonlySet<string>): [number, number, number] {
  const rules = RULES[kind].older;
  const base = id.replace(SNAPSHOT, "");
  const index = rules.findIndex((re) => re.test(base));
  const family = index >= 0 ? index : upFront.has(base) ? -1 : rules.length;
  const full = FULL_DATE.exec(id);
  if (full) return [family, 1, -Number(full[1]! + full[2]! + full[3]!)];
  const short = SHORT_DATE.exec(id);
  if (short) return [family, 2, -Number(short[1]!)];
  return [family, 0, 0];
}

function sortOlder(kind: AIProviderKind, models: CatalogueModel[], upFront: ReadonlySet<string>): CatalogueModel[] {
  return models
    .map((m, index) => ({ m, index, key: olderSortKey(kind, m.id, upFront) }))
    .sort((a, b) => a.key[0] - b.key[0] || a.key[1] - b.key[1] || a.key[2] - b.key[2] || a.index - b.index)
    .map((r) => r.m);
}

/** The catalogue's name for a model, or its id. */
export function modelDisplayName(kind: AIProviderKind, id: string): string {
  // A kind this build doesn't know (synced from elsewhere) has no catalogue.
  return (KINDS as Partial<Record<string, KindData>>)[kind]?.models.find((m) => m.id === id)?.name ?? id;
}

const byId = (a: CatalogueModel, b: CatalogueModel) =>
  a.id.localeCompare(b.id, undefined, { numeric: true, sensitivity: "base" });

/**
 * Sort a provider's models into picker groups. With no list yet (never
 * checked), the curated models stand in for it. Curated models appear only
 * when the provider lists them, so a model the catalogue names but this
 * account can't use is never offered. Hand-added ids are always offered.
 */
export function catalogueFor(
  provider: Pick<Provider, "kind" | "availableModels" | "customModels" | "hiddenModels">,
): ProviderCatalogue {
  const { kind } = provider;
  const kindData = KINDS[kind];
  const live = provider.availableModels;
  const hiddenIds = new Set(provider.hiddenModels ?? []);
  const seen = new Set<string>();
  const notText: string[] = [];
  const upFront: CatalogueModel[] = [];
  const rest: Record<"listed" | "more" | "older", CatalogueModel[]> = { listed: [], more: [], older: [] };

  for (const m of kindData.models) {
    if (live && !live.includes(m.id)) continue;
    seen.add(m.id);
    upFront.push({ id: m.id, name: m.name, group: "recommended", isDefault: m.isDefault === true });
  }
  for (const id of provider.customModels ?? []) {
    if (seen.has(id)) continue;
    seen.add(id);
    upFront.push({ id, name: modelDisplayName(kind, id), group: "added", isDefault: false });
  }
  for (const id of live ?? []) {
    if (seen.has(id)) continue;
    seen.add(id);
    if (!isTextModel(kind, id)) {
      notText.push(id);
      continue;
    }
    const group = isOlder(kind, id) ? "older" : kindData.models.length > 0 ? "more" : "listed";
    rest[group].push({ id, name: modelDisplayName(kind, id), group, isDefault: false });
  }

  const ordered = [
    ...upFront,
    ...rest.listed.sort(byId),
    ...rest.more.sort(byId),
    ...sortOlder(kind, rest.older, new Set([...upFront.map((m) => m.id), ...rest.listed.map((m) => m.id)])),
  ];
  return {
    models: ordered.filter((m) => !hiddenIds.has(m.id)),
    hidden: ordered.filter((m) => hiddenIds.has(m.id)),
    notText,
  };
}

/** The model a new provider starts on: the catalogue's default when listed, else the first model offered up front. */
export function defaultModelFor(catalogue: ProviderCatalogue): string | null {
  const { models } = catalogue;
  return (
    models.find((m) => m.isDefault)?.id ??
    models.find((m) => UP_FRONT_GROUPS.has(m.group))?.id ??
    models[0]?.id ??
    null
  );
}

// ----- Search -----

/** What search reads from one row. */
export interface SearchEntry {
  id: string;
  name: string;
  /** The provider's account label, so "openrouter" or "work" finds its models. */
  providerLabel: string;
  group: ModelGroup;
  favorite: boolean;
}

const BOUNDARY = /[\s\-_/.:]/;

function tokenScore(token: string, entry: SearchEntry): number | null {
  let best: number | null = null;
  for (const field of [entry.name.toLowerCase(), entry.id.toLowerCase()]) {
    const at = field.indexOf(token);
    if (at < 0) continue;
    const score = at === 0 ? 0 : BOUNDARY.test(field[at - 1]!) ? 1 : 2;
    best = best === null ? score : Math.min(best, score);
  }
  if (best === null && entry.providerLabel.toLowerCase().includes(token)) best = 3;
  return best;
}

const GROUP_PENALTY: Record<ModelGroup, number> = { recommended: 0, added: 0, listed: 0, more: 4, older: 8 };

/**
 * How well an entry matches a search, lower is better, or null for no match.
 * Every word must appear in the name, the id or the provider's label. An exact
 * name or id wins outright; then matches at the start of a word, current
 * models before collapsed ones, and favorites get a lift.
 */
function searchScore(query: string, entry: SearchEntry): number | null {
  const q = query.trim().toLowerCase();
  if (q === "") return null;
  if (entry.name.toLowerCase() === q || entry.id.toLowerCase() === q) return 0;
  let total = 10;
  for (const token of q.split(/\s+/)) {
    const score = tokenScore(token, entry);
    if (score === null) return null;
    total += score;
  }
  return total + GROUP_PENALTY[entry.group] - (entry.favorite ? 3 : 0);
}

/** The entries that match, best first; ties keep their given order. */
export function rankModels<T extends SearchEntry>(query: string, entries: T[]): T[] {
  return entries
    .map((entry, index) => ({ entry, index, score: searchScore(query, entry) }))
    .filter((r): r is { entry: T; index: number; score: number } => r.score !== null)
    .sort((a, b) => a.score - b.score || a.index - b.index)
    .map((r) => r.entry);
}
