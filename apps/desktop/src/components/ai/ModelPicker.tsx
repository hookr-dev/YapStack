import { useMemo, useState, type ReactNode } from "react";
import { Command as CommandPrimitive } from "cmdk";
import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronRight,
  Cloud,
  Laptop,
  Search,
  Settings2,
  Star,
} from "lucide-react";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { useAppStore } from "@/stores/appStore";
import {
  findProvider,
  isLoopbackAddress,
  providerLocality,
  sameModelRef,
  type AIProviderKind,
  type ModelChoice,
  type ModelRef,
  type Provider,
  type SlotModelChoice,
} from "@/lib/ai";
import {
  UP_FRONT_GROUPS,
  catalogueFor,
  modelDisplayName,
  rankModels,
  type CatalogueModel,
  type ProviderCatalogue,
} from "@/lib/model-catalogue";
import { cn } from "@/lib/utils";
import { GlyphView, ProviderMark } from "./ProviderMark";
import { providerGlyphs } from "./providerMarks";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";
import { ProviderModelsDialog } from "./ProviderModels";
import { toggleFavorite } from "./modelPreferences";

/**
 * Which choices the host can store. The picker never offers a mode its host
 * can't keep: a dictation slot can be off or follow its default, a usage
 * default or Insight can follow its default, and the main default must name
 * a model.
 */
type HostChoice =
  | { modes: "off-or-inherit"; value: SlotModelChoice; onChange: (next: SlotModelChoice) => void }
  | { modes: "inherit"; value: ModelChoice; onChange: (next: ModelChoice) => void }
  | { modes: "none"; value: ModelRef | null; onChange: (next: ModelRef) => void };

export type ModelPickerProps = HostChoice & {
  ariaLabel: string;
  /** `pill` for card rows and the chat bar, `field` for full-width settings rows. */
  variant?: "pill" | "field";
  /** The model "inherit" resolves to now, named on the Use default row and the trigger. */
  inheritTarget?: ModelRef | null;
};

const refName = (ref: ModelRef) => modelDisplayName(ref.kind, ref.model) || "Unnamed model";

/**
 * One component chooses a model everywhere: chat bar, Models section, slots,
 * Insights and the "Use it" step. The popover keeps one size whatever it
 * shows: a rail of Favorites and providers on the left, search and one list
 * on the right.
 */
export function ModelPicker(props: ModelPickerProps) {
  const { ariaLabel, variant = "pill", inheritTarget = null, modes, value } = props;
  const providers = useAppStore((s) => s.settings.aiConfig.providers);
  const [open, setOpen] = useState(false);
  const [managing, setManaging] = useState<string | null>(null);

  const shown: ModelRef | null =
    value === "inherit" ? inheritTarget : value === "off" ? null : value;
  const shownProvider = shown ? findProvider(providers, shown) : undefined;
  const unavailable = shown !== null && !shownProvider?.enabled;

  let label: string;
  if (value === "off") label = "Off";
  else if (value === "inherit") label = `Default · ${inheritTarget ? refName(inheritTarget) : "not set"}`;
  else if (value === null) label = "Choose a model";
  else label = refName(value);

  function select(next: SlotModelChoice) {
    setOpen(false);
    if (props.modes === "off-or-inherit") props.onChange(next);
    else if (props.modes === "inherit") {
      if (next !== "off") props.onChange(next);
    } else if (typeof next === "object") props.onChange(next);
  }

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={`${ariaLabel}: ${label}${unavailable ? ", unavailable" : ""}${
            shownProvider ? `, ${providerLocality(shownProvider)}` : ""
          }`}
          title={
            shown
              ? `${shown.model} · ${shownProvider ? providerLocality(shownProvider) : "Unavailable"}`
              : undefined
          }
          className={cn(
            "inline-flex min-w-0 items-center gap-1.5 rounded-md border transition-colors",
            "hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
            variant === "pill"
              ? "h-6 max-w-[180px] border-border px-2 text-xs"
              : "h-9 w-full justify-between border-input bg-transparent px-3 text-sm",
            (value === "off" || value === null) && "text-muted-foreground",
            unavailable && "border-destructive/50 text-destructive",
          )}
        >
          <span className="flex min-w-0 items-center gap-1.5">
            {unavailable ? (
              <AlertTriangle className="size-3 shrink-0" />
            ) : (
              shown && <ProviderMark kind={shown.kind} label={shown.label} className="text-muted-foreground" />
            )}
            <span className="truncate">{label}</span>
            {unavailable && <span className="shrink-0">· Unavailable</span>}
            {shownProvider && isLoopbackAddress(shownProvider.baseUrl) && (
              <Laptop className="size-3 shrink-0 text-muted-foreground" aria-hidden />
            )}
          </span>
          <ChevronDown className="size-3 shrink-0 opacity-50" />
        </button>
      </PopoverTrigger>
      <PopoverContent
        align="start"
        collisionPadding={8}
        className="h-[min(23rem,var(--radix-popover-content-available-height))] w-[27rem] max-w-[calc(100vw-16px)] overflow-hidden p-0"
      >
        <ModelPickerPanel
          providers={providers}
          value={value}
          modes={modes}
          inheritTarget={inheritTarget}
          onSelect={select}
          onClose={() => setOpen(false)}
          onManageModels={(id) => {
            setOpen(false);
            setManaging(id);
          }}
        />
      </PopoverContent>
      {/* Popover's root renders nothing, so the dialog can live here and outlast the popover. */}
      {managing && <ProviderModelsDialog providerId={managing} onClose={() => setManaging(null)} />}
    </Popover>
  );
}

/** "On this computer" for a loopback address, otherwise "Sent to <label>". */
export function LocalityBadge({
  provider,
  className,
}: {
  provider: Pick<Provider, "baseUrl" | "label">;
  className?: string;
}) {
  const local = isLoopbackAddress(provider.baseUrl);
  const Icon = local ? Laptop : Cloud;
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center gap-1 text-xs font-normal text-muted-foreground",
        className,
      )}
    >
      <Icon className="size-3" />
      {providerLocality(provider)}
    </span>
  );
}

const ITEM =
  "group flex min-h-8 shrink-0 cursor-default select-none items-center gap-2 rounded-md px-2 py-1 text-xs outline-none data-[selected=true]:bg-accent data-[selected=true]:text-accent-foreground data-[disabled=true]:cursor-not-allowed data-[disabled=true]:opacity-60";

const FAVORITES = "favorites";

/** The rail tab on show: Favorites, or a provider's device-local id. */
type Tab = string;

/** A favorite as the picker sees it: usable only when its provider is here and on. */
interface FavoriteEntry {
  ref: ModelRef;
  provider: Provider | undefined;
}

/**
 * Where a picker opens: Favorites when one of them can be picked, else the
 * provider of the current choice, else the first provider that's on.
 */
function openingTab(providers: Provider[], favorites: FavoriteEntry[], current: ModelRef | null): Tab {
  if (favorites.some((f) => f.provider?.enabled)) return FAVORITES;
  const currentProvider = current ? findProvider(providers, current) : undefined;
  return currentProvider?.id ?? providers.find((p) => p.enabled)?.id ?? providers[0]?.id ?? FAVORITES;
}

type RowRenderer = (provider: Provider, model: CatalogueModel, extra?: Partial<RowProps>) => ReactNode;

/**
 * The popover body. Radix mounts it only while open, so a closed picker does
 * no catalogue work, and every open starts on the opening tab.
 */
function ModelPickerPanel({
  providers,
  value,
  modes,
  inheritTarget,
  onSelect,
  onClose,
  onManageModels,
}: {
  providers: Provider[];
  value: SlotModelChoice | null;
  modes: HostChoice["modes"];
  inheritTarget: ModelRef | null;
  onSelect: (next: SlotModelChoice) => void;
  onClose: () => void;
  onManageModels: (providerId: string) => void;
}) {
  const storedFavorites = useAppStore((s) => s.settings.aiConfig.favorites);
  const favorites = useMemo<FavoriteEntry[]>(
    () => (storedFavorites ?? []).map((ref) => ({ ref, provider: findProvider(providers, ref) })),
    [storedFavorites, providers],
  );
  const catalogues = useMemo(
    () => new Map(providers.map((p) => [p.id, catalogueFor(p)])),
    [providers],
  );
  const glyphs = useMemo(() => providerGlyphs(providers), [providers]);

  const stored = typeof value === "object" && value !== null ? value : null;
  const current = value === "inherit" ? inheritTarget : stored;
  const [tab, setTab] = useState<Tab>(() => openingTab(providers, favorites, current));
  const [search, setSearch] = useState("");
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const query = search.trim();

  const storedProvider = stored ? findProvider(providers, stored) : undefined;
  const storedMissing = stored !== null && !storedProvider?.enabled;
  const isFavorite = (ref: ModelRef) => favorites.some((f) => sameModelRef(f.ref, ref));
  const isSelected = (ref: ModelRef) => stored !== null && sameModelRef(stored, ref);

  const openSettings = () => {
    onClose();
    const { setSettingsRequest, navigateTo } = useAppStore.getState();
    setSettingsRequest("ai");
    navigateTo("settings");
  };
  const toggleGroup = (key: string) =>
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  const showTab = (next: Tab) => {
    setSearch("");
    setTab(next);
  };

  const row: RowRenderer = (provider, model, extra) => {
    const ref: ModelRef = { kind: provider.kind, label: provider.label, model: model.id };
    return (
      <ModelRow
        key={`${provider.id}::${model.id}`}
        value={`${provider.id}::${model.id}`}
        kind={provider.kind}
        providerLabel={provider.label}
        name={model.name}
        id={model.id}
        selected={isSelected(ref)}
        favorite={isFavorite(ref)}
        onSelect={() => onSelect(ref)}
        onToggleFavorite={() => toggleFavorite(ref)}
        {...extra}
      />
    );
  };

  let body: ReactNode = null;
  if (query !== "") {
    body = (
      <SearchResults
        query={query}
        providers={providers}
        catalogues={catalogues}
        isFavorite={isFavorite}
        row={row}
        onSelect={onSelect}
      />
    );
  } else if (tab === FAVORITES) {
    body = <FavoritesPane favorites={favorites} row={row} />;
  } else {
    const provider = providers.find((p) => p.id === tab);
    if (provider) {
      body = (
        <ProviderPane
          provider={provider}
          catalogue={catalogues.get(provider.id)!}
          stored={stored && storedProvider?.id === provider.id ? stored : null}
          expanded={expanded}
          onToggleGroup={toggleGroup}
          onManageModels={() => onManageModels(provider.id)}
          onSetUp={openSettings}
          row={row}
        />
      );
    }
  }

  return (
    <div className="flex h-full text-popover-foreground">
      <TooltipProvider delayDuration={300}>
        <nav
          aria-label="Favorites and providers"
          className="flex w-10 shrink-0 flex-col items-center gap-0.5 overflow-y-auto border-r border-border py-1.5"
        >
          <RailButton label="Favorites" active={query === "" && tab === FAVORITES} onClick={() => showTab(FAVORITES)}>
            <Star className="size-4" />
          </RailButton>
          {providers.map((p) => (
            <RailButton
              key={p.id}
              label={`${p.label} · ${railStatus(p)}`}
              active={query === "" && tab === p.id}
              dimmed={!p.enabled}
              alert={p.enabled && !!p.fetchError}
              onClick={() => showTab(p.id)}
            >
              <GlyphView glyph={glyphs.get(p.id)!} className="size-4" />
            </RailButton>
          ))}
          <div className="flex-1" />
          <RailButton label="Manage providers" onClick={openSettings}>
            <Settings2 className="size-4" />
          </RailButton>
        </nav>
      </TooltipProvider>

      <CommandPrimitive shouldFilter={false} loop className="flex min-w-0 flex-1 flex-col">
        <div className="flex shrink-0 items-center gap-2 border-b border-border px-2.5">
          <Search className="size-3.5 shrink-0 text-muted-foreground" />
          <CommandPrimitive.Input
            autoFocus
            value={search}
            onValueChange={setSearch}
            placeholder="Search all models or type a model id"
            className="h-9 w-full bg-transparent text-xs outline-none placeholder:text-muted-foreground"
          />
        </div>
        <CommandPrimitive.List className="min-h-0 flex-1 overflow-y-auto p-1">
          {storedMissing && stored && (
            <div role="note" className="flex items-center gap-2 px-2 py-1.5 text-xs text-destructive">
              <AlertTriangle className="size-3.5 shrink-0" />
              <span className="min-w-0 flex-1">
                <span className="block truncate">{refName(stored)} · Unavailable</span>
                <span className="block truncate text-[11px] text-muted-foreground">
                  {storedProvider
                    ? `${storedProvider.label} is off. Turn it on, or pick a model below.`
                    : "Needs a model on this device. Pick one below."}
                </span>
              </span>
            </div>
          )}
          {modes !== "none" && query === "" && (
            <CommandPrimitive.Group className="mb-1 border-b border-border pb-1">
              <CommandPrimitive.Item value="__inherit__" onSelect={() => onSelect("inherit")} className={ITEM}>
                <span className="min-w-0 flex-1 truncate">
                  Use default ({inheritTarget ? refName(inheritTarget) : "not set"})
                </span>
                <Check className={cn("size-3.5 shrink-0", value !== "inherit" && "invisible")} />
              </CommandPrimitive.Item>
              {modes === "off-or-inherit" && (
                <CommandPrimitive.Item value="__off__" onSelect={() => onSelect("off")} className={ITEM}>
                  <span className="min-w-0 flex-1 truncate">Off — no AI rewrite</span>
                  <Check className={cn("size-3.5 shrink-0", value !== "off" && "invisible")} />
                </CommandPrimitive.Item>
              )}
            </CommandPrimitive.Group>
          )}
          {providers.length === 0 && query === "" ? (
            <div className="px-2 py-4 text-center text-xs text-muted-foreground">
              <p>No providers yet.</p>
              <button
                type="button"
                onClick={openSettings}
                className="mt-1 underline underline-offset-2 hover:text-foreground"
              >
                Connect one to choose a model
              </button>
            </div>
          ) : (
            body
          )}
        </CommandPrimitive.List>
      </CommandPrimitive>
    </div>
  );
}

/** A provider's state in the words its rail tooltip shows: "Connected", "Off", or the last check's failure. */
function railStatus(p: Provider): string {
  if (!p.enabled) return "Off";
  if (p.fetchError) return p.fetchError;
  return p.availableModels === undefined ? "Not checked yet" : "Connected";
}

function RailButton({
  label,
  active = false,
  dimmed = false,
  alert = false,
  onClick,
  children,
}: {
  label: string;
  active?: boolean;
  dimmed?: boolean;
  alert?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          aria-label={alert ? `${label}, needs attention` : label}
          aria-pressed={active}
          onClick={onClick}
          className={cn(
            "relative flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors",
            "hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
            active && "bg-accent text-foreground",
            dimmed && "opacity-50",
          )}
        >
          {children}
          {alert && (
            <span
              role="img"
              aria-label="needs attention"
              className="absolute top-0.5 right-0.5 size-2 rounded-full bg-destructive ring-2 ring-popover"
            />
          )}
        </button>
      </TooltipTrigger>
      <TooltipContent side="right">{alert ? `${label} · Needs attention` : label}</TooltipContent>
    </Tooltip>
  );
}

function PaneHeading({ children, aside }: { children: ReactNode; aside?: ReactNode }) {
  return (
    <div className="flex h-7 shrink-0 items-center gap-2 px-2 text-[11px] text-muted-foreground">
      <span className="min-w-0 truncate font-medium text-foreground">{children}</span>
      {aside}
    </div>
  );
}

function FavoritesPane({ favorites, row }: { favorites: FavoriteEntry[]; row: RowRenderer }) {
  return (
    <>
      <PaneHeading>Favorites</PaneHeading>
      {favorites.length === 0 && (
        <p className="px-2 py-3 text-xs text-muted-foreground">
          No favorites yet. Star a model to keep it here.
        </p>
      )}
      {favorites.map(({ ref, provider }) => {
        const model: CatalogueModel = {
          id: ref.model,
          name: modelDisplayName(ref.kind, ref.model),
          group: "added",
          isDefault: false,
        };
        if (provider?.enabled) return row(provider, model);
        // A favorite whose provider is off or gone stays listed, but can't be picked.
        return (
          <ModelRow
            key={`${ref.kind}:${ref.label}::${ref.model}`}
            value={`${ref.kind}:${ref.label}::${ref.model}`}
            kind={ref.kind}
            providerLabel={ref.label}
            name={model.name}
            id={ref.model}
            selected={false}
            favorite
            disabled
            badge={{ text: "Unavailable", tone: "destructive" }}
            title={provider ? `${provider.label} is off.` : `No ${ref.label} provider on this computer.`}
            onSelect={() => {}}
            onToggleFavorite={() => toggleFavorite(ref)}
          />
        );
      })}
    </>
  );
}

function ProviderPane({
  provider,
  catalogue,
  stored,
  expanded,
  onToggleGroup,
  onManageModels,
  onSetUp,
  row,
}: {
  provider: Provider;
  catalogue: ProviderCatalogue;
  /** The host's stored choice when it names this provider. */
  stored: ModelRef | null;
  expanded: ReadonlySet<string>;
  onToggleGroup: (key: string) => void;
  onManageModels: () => void;
  onSetUp: () => void;
  row: RowRenderer;
}) {
  const upFront = catalogue.models.filter((m) => UP_FRONT_GROUPS.has(m.group));
  const more = catalogue.models.filter((m) => m.group === "more");
  const older = catalogue.models.filter((m) => m.group === "older");

  // A stored model this list doesn't offer stays visible at the top: it still
  // runs (the provider decides), it just isn't listed or was hidden.
  const offered = stored !== null && catalogue.models.some((m) => m.id === stored.model);
  const pinned =
    stored && !offered
      ? row(
          provider,
          { id: stored.model, name: modelDisplayName(stored.kind, stored.model), group: "added", isDefault: false },
          catalogue.hidden.some((m) => m.id === stored.model)
            ? { badge: { text: "Hidden" }, title: "Hidden from the picker. Show it again in Models." }
            : {
                badge: { text: "Not listed" },
                title: `${provider.label} didn't list this model at its last check. YapStack still sends to it.`,
              },
        )
      : null;

  const group = (key: "more" | "older", label: string, models: CatalogueModel[]) => {
    if (models.length === 0) return null;
    const id = `${provider.id}:${key}`;
    const isOpen = expanded.has(id);
    return (
      <>
        <CommandPrimitive.Item
          value={`${id}::__group__`}
          onSelect={() => onToggleGroup(id)}
          aria-expanded={isOpen}
          className={cn(ITEM, "text-muted-foreground")}
        >
          <ChevronRight className={cn("size-3.5 shrink-0 transition-transform", isOpen && "rotate-90")} />
          <span className="min-w-0 flex-1 truncate">{label}</span>
          <span className="shrink-0 text-[11px] tabular-nums">{models.length}</span>
        </CommandPrimitive.Item>
        {isOpen && models.map((m) => row(provider, m))}
      </>
    );
  };

  return (
    <>
      <PaneHeading
        aside={
          <>
            <LocalityBadge provider={provider} />
            <button
              type="button"
              onClick={onManageModels}
              className="ml-auto shrink-0 underline-offset-2 hover:text-foreground hover:underline"
            >
              Models…
            </button>
          </>
        }
      >
        {provider.label}
      </PaneHeading>
      {!provider.enabled ? (
        <CommandPrimitive.Item
          value={`${provider.id}::__off__`}
          onSelect={onSetUp}
          className={cn(ITEM, "text-muted-foreground")}
        >
          <span className="min-w-0 flex-1 truncate">{provider.label} is off</span>
          <span className="shrink-0 text-[11px] underline underline-offset-2">Set up {provider.label}</span>
        </CommandPrimitive.Item>
      ) : (
        <>
          {provider.fetchError && (
            <CommandPrimitive.Item
              value={`${provider.id}::__setup__`}
              onSelect={onSetUp}
              className={cn(ITEM, "text-destructive")}
            >
              <AlertTriangle className="size-3.5 shrink-0" />
              <span className="min-w-0 flex-1">
                <span className="block truncate">Last check failed</span>
                <span className="block truncate text-[11px] text-muted-foreground">{provider.fetchError}</span>
              </span>
              <span className="shrink-0 text-[11px] underline underline-offset-2">Set up {provider.label}</span>
            </CommandPrimitive.Item>
          )}
          {pinned}
          {upFront.map((m) => row(provider, m))}
          {upFront.length === 0 && !pinned && (
            <p className="px-2 py-1.5 text-[11px] text-muted-foreground">
              {more.length + older.length > 0
                ? "Nothing to show first. Open a group below, or type a model id above."
                : "No models listed. Type a model id above."}
            </p>
          )}
          {group("more", "More models", more)}
          {group("older", "Older models", older)}
        </>
      )}
    </>
  );
}

/** Cap on rendered search hits, so a provider with hundreds of models stays quick. */
const MAX_RESULTS = 60;

function SearchResults({
  query,
  providers,
  catalogues,
  isFavorite,
  row,
  onSelect,
}: {
  query: string;
  providers: Provider[];
  catalogues: Map<string, ProviderCatalogue>;
  isFavorite: (ref: ModelRef) => boolean;
  row: RowRenderer;
  onSelect: (next: SlotModelChoice) => void;
}) {
  const enabled = providers.filter((p) => p.enabled);
  const entries = enabled.flatMap((provider) =>
    catalogues.get(provider.id)!.models.map((model) => ({
      id: model.id,
      name: model.name,
      group: model.group,
      providerLabel: provider.label,
      favorite: isFavorite({ kind: provider.kind, label: provider.label, model: model.id }),
      provider,
      model,
    })),
  );
  const hits = rankModels(query, entries).slice(0, MAX_RESULTS);
  const exact = new Set(hits.filter((h) => h.id === query).map((h) => h.provider.id));
  // A model id never has spaces; a query with one is only a search.
  const custom = /\s/.test(query) ? [] : enabled.filter((p) => !exact.has(p.id));

  return (
    <>
      {hits.map((h) => row(h.provider, h.model))}
      {hits.length === 0 && custom.length === 0 && (
        <p className="px-2 py-3 text-xs text-muted-foreground">No models match.</p>
      )}
      {custom.map((provider) => {
        return (
          <CommandPrimitive.Item
            key={`${provider.id}::__custom__`}
            value={`${provider.id}::__custom__`}
            onSelect={() => onSelect({ kind: provider.kind, label: provider.label, model: query })}
            className={ITEM}
          >
            <ProviderMark kind={provider.kind} label={provider.label} className="text-muted-foreground" />
            <span className="min-w-0 flex-1 truncate text-muted-foreground">
              Use <span className="text-foreground">&ldquo;{query}&rdquo;</span> on {provider.label}
            </span>
          </CommandPrimitive.Item>
        );
      })}
    </>
  );
}

interface RowProps {
  value: string;
  kind: AIProviderKind;
  /** The provider's account label, so two accounts of one kind draw differently. */
  providerLabel: string;
  name: string;
  id: string;
  selected: boolean;
  favorite: boolean;
  disabled?: boolean;
  badge?: { text: string; tone?: "destructive" };
  title?: string;
  onSelect: () => void;
  onToggleFavorite: () => void;
}

/**
 * Every model row has one shape: the provider's icon, the name (and the id
 * when the name differs), an optional state badge, the favorite star and the
 * check. The icon names the provider, so a row needs no second line.
 */
function ModelRow({
  value,
  kind,
  providerLabel,
  name,
  id,
  selected,
  favorite,
  disabled,
  badge,
  title,
  onSelect,
  onToggleFavorite,
}: RowProps) {
  // Named for what it picks; the star inside it is a mouse shortcut with its own label.
  const accessibleName = `${name}${name !== id ? ` (${id})` : ""}${badge ? `, ${badge.text}` : ""}`;
  return (
    <CommandPrimitive.Item
      value={value}
      onSelect={onSelect}
      disabled={disabled}
      title={title}
      aria-label={accessibleName}
      className={ITEM}
    >
      <ProviderMark kind={kind} label={providerLabel} className="text-muted-foreground" />
      <span className="flex min-w-0 flex-1 items-baseline gap-1.5">
        <span className="truncate">{name}</span>
        {name !== id && <span className="truncate text-[11px] text-muted-foreground">{id}</span>}
      </span>
      {badge && (
        <span
          className={cn(
            "shrink-0 text-[11px]",
            badge.tone === "destructive" ? "text-destructive" : "text-muted-foreground",
          )}
        >
          {badge.text}
        </span>
      )}
      <button
        type="button"
        tabIndex={-1}
        aria-label={favorite ? `Remove ${name} from favorites` : `Add ${name} to favorites`}
        aria-pressed={favorite}
        onPointerDown={(e) => e.stopPropagation()}
        onClick={(e) => {
          // The star sits inside the option: stop here so a star click never picks the model.
          e.stopPropagation();
          e.preventDefault();
          onToggleFavorite();
        }}
        className={cn(
          "flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground transition-opacity hover:text-foreground",
          favorite ? "opacity-100" : "opacity-0 group-hover:opacity-100 group-data-[selected=true]:opacity-100",
        )}
      >
        <Star className={cn("size-3", favorite && "fill-current")} />
      </button>
      <Check className={cn("size-3.5 shrink-0", !selected && "invisible")} />
    </CommandPrimitive.Item>
  );
}
