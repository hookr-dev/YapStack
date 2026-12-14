import data from "./model-catalogue.json";
import { isKnownKind, type AIProviderKind, type Provider } from "./ai";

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
 * - `recommended`: the newest version this provider lists of a family the
 *   catalogue names for its kind, shown first.
 * - `newest`: stands in for `recommended` when none can be shown.
 * - `added`: a model id the user added by hand, shown first.
 * - `listed`: a current model from a kind with no families (local and custom
 *   servers, which list only what the user installed), shown first.
 * - `more`: a current model the catalogue doesn't name, in a collapsed group.
 * - `older`: a dated snapshot, a superseded version or an older family, in a
 *   collapsed group.
 */
export type ModelGroup = "recommended" | "newest" | "added" | "listed" | "more" | "older";

export interface CatalogueModel {
  id: string;
  /** The catalogue's display name, or the id when it has none. */
  name: string;
  group: ModelGroup;
  /** The newest version of the kind's default family. */
  isDefault: boolean;
  /** What a recommended model is for, such as "Fast". */
  role?: string;
}

export interface ProviderCatalogue {
  /** Text models offered in the picker, in display order. */
  models: CatalogueModel[];
  /** Text models the user hid from the picker. */
  hidden: CatalogueModel[];
  /** Listed ids left out because YapStack can't use them to write text. */
  notText: string[];
}

interface FamilyData {
  role: string;
  pattern: string;
  name: string;
  current: string;
  isDefault?: boolean;
}

interface KindData {
  families: FamilyData[];
  olderPatterns: string[];
  specialistPatterns: string[];
  retired: string[];
  notTextPatterns: string[];
}

const KINDS = data.kinds as Record<AIProviderKind, KindData>;
const compile = (patterns: string[]) => patterns.map((p) => new RegExp(p, "i"));
const SNAPSHOT = new RegExp(data.snapshotPattern, "i");
const NOT_TEXT = compile(data.notTextPatterns);
const SPECIALIST = compile(data.specialistPatterns);
const RULES = Object.fromEntries(
  Object.entries(KINDS).map(([kind, k]) => [
    kind,
    {
      families: k.families.map((family) => ({ data: family, pattern: new RegExp(family.pattern, "i") })),
      older: compile(k.olderPatterns),
      specialist: [...SPECIALIST, ...compile(k.specialistPatterns)],
      retired: new Set(k.retired),
      notText: compile(k.notTextPatterns),
    },
  ]),
) as Record<
  AIProviderKind,
  {
    families: { data: FamilyData; pattern: RegExp }[];
    older: RegExp[];
    specialist: RegExp[];
    retired: Set<string>;
    notText: RegExp[];
  }
>;

/** What every model list calls each group. */
export const GROUP_LABEL: Record<ModelGroup, string> = {
  recommended: "Recommended",
  newest: "Newest available",
  added: "Added by you",
  listed: "Listed",
  more: "More models",
  older: "Older models",
};

/** The groups a picker shows up front; the rest sit in collapsed groups. */
export const UP_FRONT_GROUPS: ReadonlySet<ModelGroup> = new Set(["recommended", "newest", "added", "listed"]);

/** False for embeddings, speech, image, moderation, realtime and live voice models, and for models that need an API YapStack doesn't call. */
export function isTextModel(kind: AIProviderKind, id: string): boolean {
  return ![...NOT_TEXT, ...RULES[kind].notText].some((re) => re.test(id));
}

const withoutDate = (id: string) => id.replace(SNAPSHOT, "");

/** True when the provider has shut this id down. A retired id without a date covers its snapshots. */
function isRetired(kind: AIProviderKind, id: string): boolean {
  const { retired } = RULES[kind];
  return retired.has(id) || retired.has(withoutDate(id));
}

interface FamilyVersion {
  family: FamilyData;
  version: number[];
  /** The family's name for this version, such as "GPT-6.3 Astra". */
  name: string;
}

/** The catalogue family a model belongs to and its version, or null. A snapshot has its model's version. */
function familyVersion(kind: AIProviderKind, id: string): FamilyVersion | null {
  const base = withoutDate(id);
  for (const { data: family, pattern } of RULES[kind].families) {
    const captured = pattern.exec(base)?.[1];
    if (captured === undefined) continue;
    const parts = captured.split(/[.-]/);
    return { family, version: parts.map(Number), name: family.name.replace("{version}", parts.join(".")) };
  }
  return null;
}

/** Newest first, part by part as numbers: 10 before 9, 6.2 before 6. */
function compareVersions(a: number[], b: number[]): number {
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const difference = (b[i] ?? -1) - (a[i] ?? -1);
    if (difference !== 0) return difference;
  }
  return 0;
}

const FULL_DATE = /-(\d{4})-?(\d{2})-?(\d{2})$/;
const SHORT_DATE = /-(\d{4})$/;

/** The plain id, then full-dated snapshots newest first, then four-digit snapshots highest first. */
function snapshotKey(id: string): [number, number] {
  const full = FULL_DATE.exec(id);
  if (full) return [1, -Number(full[1]! + full[2]! + full[3]!)];
  const short = SHORT_DATE.exec(id);
  return short ? [2, -Number(short[1]!)] : [0, 0];
}

const compareSnapshots = (a: [number, number], b: [number, number]) => a[0] - b[0] || a[1] - b[1];

/** The newest version of each family in the provider's list, in the catalogue's order. */
function newestOfFamilies(kind: AIProviderKind, live: string[]): CatalogueModel[] {
  const versions = live
    .filter((id) => isTextModel(kind, id) && !isRetired(kind, id))
    .flatMap((id) => {
      const match = familyVersion(kind, id);
      return match ? [{ id, ...match }] : [];
    });
  return KINDS[kind].families.flatMap((family) => {
    const [newest] = versions
      .filter((v) => v.family === family)
      .sort(
        (a, b) => compareVersions(a.version, b.version) || compareSnapshots(snapshotKey(a.id), snapshotKey(b.id)),
      );
    return newest ? [recommended(family, newest.id, newest.name)] : [];
  });
}

const recommended = (family: FamilyData, id: string, name: string): CatalogueModel => ({
  id,
  name,
  group: "recommended",
  isDefault: family.isDefault === true,
  role: family.role,
});

/**
 * Where an older model sorts, newest first. The kind's `olderPatterns` are
 * listed newest first, so the matching pattern's index comes first. What no
 * pattern names sorts before them all when it is a superseded version of a
 * family (highest version first) or a snapshot of a model offered up front,
 * and after them all otherwise. Then by snapshot date, the plain id first.
 * Ties keep the provider's order.
 */
function sortOlder(kind: AIProviderKind, models: CatalogueModel[], upFront: ReadonlySet<string>): CatalogueModel[] {
  const rules = RULES[kind].older;
  return models
    .map((m, index) => {
      const base = withoutDate(m.id);
      const pattern = rules.findIndex((re) => re.test(base));
      const version = familyVersion(kind, m.id)?.version;
      const superseded = pattern < 0 && (version !== undefined || upFront.has(base));
      return {
        m,
        index,
        pattern: superseded ? -1 : pattern < 0 ? rules.length : pattern,
        snapshot: snapshotKey(m.id),
        version: superseded ? (version ?? []) : [],
      };
    })
    .sort(
      (a, b) =>
        a.pattern - b.pattern ||
        a.snapshot[0] - b.snapshot[0] ||
        compareVersions(a.version, b.version) ||
        a.snapshot[1] - b.snapshot[1] ||
        a.index - b.index,
    )
    .map((r) => r.m);
}

/** The marks that separate the parts of an id, in the order they sort: before digits and letters. */
const ID_MARKS = "_-:./";

function idCharRank(char: string): number {
  const mark = ID_MARKS.indexOf(char);
  return mark < 0 ? ID_MARKS.length + char.codePointAt(0)! : mark;
}

function compareDigits(a: string, b: string): number {
  const x = a.replace(/^0+/, "");
  const y = b.replace(/^0+/, "");
  return x.length - y.length || (x < y ? -1 : x > y ? 1 : 0);
}

/**
 * Order ids the same way on every platform: ignoring case, numbers by value,
 * `ID_MARKS` before digits and letters, and a shorter id before one it starts.
 * Ids that differ only in case or leading zeros sort by code unit.
 */
function compareIds(a: string, b: string): number {
  const x = a.toLowerCase().match(/[0-9]+|[^0-9]/gu) ?? [];
  const y = b.toLowerCase().match(/[0-9]+|[^0-9]/gu) ?? [];
  for (let i = 0; i < Math.min(x.length, y.length); i++) {
    const bothNumbers = /^[0-9]/.test(x[i]!) && /^[0-9]/.test(y[i]!);
    const difference = bothNumbers ? compareDigits(x[i]!, y[i]!) : idCharRank(x[i]!) - idCharRank(y[i]!);
    if (difference !== 0) return difference;
  }
  return x.length - y.length || (a < b ? -1 : a > b ? 1 : 0);
}

const byId = (a: CatalogueModel, b: CatalogueModel) => compareIds(a.id, b.id);

const NEWEST_COUNT = 3;

/**
 * What to show first when no family can be: one plain id from each of the
 * newest `olderPatterns` with one, the shortest id and then the highest. When
 * no pattern matches, the first plain ids, else the first models the provider
 * hasn't retired, else the first there are.
 */
function newestAvailable(kind: AIProviderKind, models: CatalogueModel[]): CatalogueModel[] {
  const { older, specialist } = RULES[kind];
  const plain = models.filter(
    ({ id }) => !SNAPSHOT.test(id) && !isRetired(kind, id) && !specialist.some((re) => re.test(id)),
  );
  const picked: CatalogueModel[] = [];
  for (const pattern of older) {
    if (picked.length === NEWEST_COUNT) break;
    const [best] = plain
      .filter((m) => pattern.test(m.id) && !picked.includes(m))
      .sort((a, b) => a.id.length - b.id.length || byId(b, a));
    if (best) picked.push(best);
  }
  if (picked.length > 0) return picked;
  const running = models.filter(({ id }) => !isRetired(kind, id));
  return [plain, running, models].find((list) => list.length > 0)?.slice(0, NEWEST_COUNT) ?? [];
}

/** The catalogue's name for a model, or its id. */
export function modelDisplayName(kind: AIProviderKind, id: string): string {
  if (!isKnownKind(kind)) return id;
  return familyVersion(kind, id)?.name ?? id;
}

/**
 * Sort a provider's models into picker groups. With no list yet (never
 * checked), each family's current id stands in for it. Otherwise only ids the
 * provider lists are offered, plus the ones the user added by hand.
 */
export function catalogueFor(
  provider: Pick<Provider, "kind" | "availableModels" | "customModels" | "hiddenModels">,
): ProviderCatalogue {
  const { kind, availableModels: live } = provider;
  const { families } = KINDS[kind];
  const hiddenIds = new Set(provider.hiddenModels ?? []);
  const notText: string[] = [];
  const upFront = live
    ? newestOfFamilies(kind, live)
    : families.map((f) => recommended(f, f.current, modelDisplayName(kind, f.current)));
  const seen = new Set(upFront.map((m) => m.id));
  const rest: Record<"listed" | "more" | "older", CatalogueModel[]> = { listed: [], more: [], older: [] };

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
    const older =
      SNAPSHOT.test(id) || familyVersion(kind, id) !== null || RULES[kind].older.some((re) => re.test(id));
    const group = older ? "older" : families.length > 0 ? "more" : "listed";
    rest[group].push({ id, name: modelDisplayName(kind, id), group, isDefault: false });
  }

  const ordered = [
    ...upFront,
    ...rest.listed.sort(byId),
    ...rest.more.sort(byId),
    ...sortOlder(kind, rest.older, new Set([...upFront, ...rest.listed].map((m) => m.id))),
  ];
  let models = ordered.filter((m) => !hiddenIds.has(m.id));
  if (!models.some((m) => m.group === "recommended" || m.group === "listed")) {
    const newest = newestAvailable(kind, models.filter((m) => !UP_FRONT_GROUPS.has(m.group)));
    models = [
      ...newest.map((m) => ({ ...m, group: "newest" as const })),
      ...models.filter((m) => !newest.includes(m)),
    ];
  }
  return { models, hidden: ordered.filter((m) => hiddenIds.has(m.id)), notText };
}

/** The model a new provider starts on: the newest of the default family when listed, else the first model offered up front. */
export function defaultModelFor(catalogue: ProviderCatalogue): string | null {
  const { models } = catalogue;
  return (
    models.find((m) => m.isDefault)?.id ??
    models.find((m) => UP_FRONT_GROUPS.has(m.group))?.id ??
    models[0]?.id ??
    null
  );
}

// ----- Picker layout -----

/**
 * One block of a provider's pane, in display order.
 * - `current`: the stored choice, when it would otherwise be collapsed or missing.
 * - `recent`: recently used models that would otherwise be collapsed.
 * - `all`: every model, for a provider with only a few.
 * - otherwise one `ModelGroup`.
 */
export interface PickerSection {
  key: "current" | "recent" | "all" | ModelGroup;
  collapsed: boolean;
  models: CatalogueModel[];
}

const RECENT_COUNT = 3;
const SHOW_ALL_COUNT = 5;
const GROUP_ORDER: ModelGroup[] = ["recommended", "newest", "added", "listed", "more", "older"];

/**
 * Lay out a provider's pane. `current` is the stored model id when the choice
 * names this provider; it is always in an open section, listed or not.
 * `recents` are this provider's recently used ids, newest first. A model
 * appears once.
 */
export function pickerSections(
  kind: AIProviderKind,
  catalogue: ProviderCatalogue,
  { current, recents }: { current: string | null; recents: string[] },
): PickerSection[] {
  const { models } = catalogue;
  const showAll = models.length <= SHOW_ALL_COUNT;
  const collapsed = (m: CatalogueModel) => !showAll && !UP_FRONT_GROUPS.has(m.group);
  const byModelId = new Map(models.map((m) => [m.id, m]));

  const first: CatalogueModel[] = [];
  if (current !== null) {
    const offered = byModelId.get(current);
    if (!offered) first.push({ id: current, name: modelDisplayName(kind, current), group: "added", isDefault: false });
    else if (collapsed(offered)) first.push(offered);
  }
  const recent = recents
    .filter((id) => id !== current)
    .flatMap((id) => byModelId.get(id) ?? [])
    .filter(collapsed)
    .slice(0, RECENT_COUNT);

  const lifted = new Set([...first, ...recent]);
  const rest = models.filter((m) => !lifted.has(m));
  const sections: PickerSection[] = [
    { key: "current", collapsed: false, models: first },
    { key: "recent", collapsed: false, models: recent },
    ...(showAll
      ? [{ key: "all" as const, collapsed: false, models: rest }]
      : GROUP_ORDER.map((group) => ({
          key: group,
          collapsed: !UP_FRONT_GROUPS.has(group),
          models: rest.filter((m) => m.group === group),
        }))),
  ];
  return sections.filter((s) => s.models.length > 0);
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

const GROUP_PENALTY: Record<ModelGroup, number> = { recommended: 0, newest: 0, added: 0, listed: 0, more: 4, older: 8 };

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
