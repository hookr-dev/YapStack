import { Fragment, useMemo, useState, type KeyboardEvent, type ReactNode } from "react";
import { Command as CommandPrimitive } from "cmdk";
import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronRight,
  Cloud,
  Laptop,
  Loader2,
  RefreshCw,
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
  GROUP_LABEL,
  catalogueFor,
  modelDisplayName,
  pickerSections,
  rankModels,
  type CatalogueModel,
  type PickerSection,
  type ProviderCatalogue,
} from "@/lib/model-catalogue";
import { cn } from "@/lib/utils";
import { checkProvider, refreshDueProviders, useCheckingProviders } from "@/hooks/useProviderCheck";
import { GlyphView, ProviderMark } from "./ProviderMark";
import { providerGlyphs } from "./providerMarks";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";
import { ProviderModelsDialog } from "./ProviderModels";
import { recordRecentModel, toggleFavorite } from "./modelPreferences";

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
  /** `pill` for card rows and the chat bar, `field` for a settings row's control, sized to its content. */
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
    // Recorded last: a host may save its choice over the config it last rendered.
    if (typeof next === "object") recordRecentModel(next, typeof value === "object" ? value : null);
  }

  function changeOpen(next: boolean) {
    setOpen(next);
    if (next) refreshDueProviders();
  }

  return (
    <Popover open={open} onOpenChange={changeOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={`${ariaLabel}: ${label}${unavailable ? ", unavailable" : ""}${
            shownProvider ? `, ${providerLocality(shownProvider)}` : ""
          }`}
          data-slot="model-picker-trigger"
          title={
            shown
              ? `${shown.model} · ${shownProvider ? providerLocality(shownProvider) : "Unavailable"}`
              : label
          }
          className={cn(
            "inline-flex min-w-0 items-center gap-1.5 border transition-[color,border-color,box-shadow] outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50",
            variant === "pill"
              ? "h-6 max-w-[180px] rounded-md border-border px-2 text-xs hover:bg-accent hover:text-accent-foreground"
              : "h-6 max-w-65 justify-between rounded-sm border-input bg-card pr-1.5 pl-2.25 text-sm hover:border-foreground/25",
            (value === "off" || value === null || (value === "inherit" && !inheritTarget)) &&
              "text-muted-foreground",
            unavailable && "border-destructive/50 text-destructive",
          )}
        >
          <span className="flex min-w-0 items-center gap-1.5">
            {unavailable ? (
              <AlertTriangle className="size-3 shrink-0" />
            ) : (
              shown && <ProviderMark kind={shown.kind} label={shown.label} className="text-muted-foreground" />
            )}
            {value === "inherit" ? (
              <>
                <span className={cn("shrink-0", !unavailable && inheritTarget && "text-muted-foreground")}>
                  {"Default · "}
                </span>
                <span className="truncate">{inheritTarget ? refName(inheritTarget) : "not set"}</span>
              </>
            ) : (
              <span className="truncate">{label}</span>
            )}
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
  "group flex min-h-8 shrink-0 cursor-default select-none items-center gap-2 rounded-md px-2 py-1 text-sm outline-none data-[selected=true]:bg-accent data-[selected=true]:text-accent-foreground data-[disabled=true]:cursor-not-allowed data-[disabled=true]:opacity-60";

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

/** What a check can change about a provider while the picker is open. */
type ListSnapshot = Pick<Provider, "availableModels" | "fetchError">;

const snapshotOf = ({ availableModels, fetchError }: Provider): ListSnapshot => ({ availableModels, fetchError });

/** True when the pane would change if `latest` replaced the list on show. */
function listChanged(shown: Provider, latest: Provider): boolean {
  if (shown === latest) return false;
  const rows = (p: Provider) => catalogueFor(p).models.map((m) => `${m.group} ${m.id}`).join("\n");
  return shown.fetchError !== latest.fetchError || rows(shown) !== rows(latest);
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
  const checking = useCheckingProviders();
  // A check that finishes while the picker is open doesn't move the rows on
  // show: each pane keeps the list it opened with until the user asks for the
  // new one, changes tab or types a search. A pane with no rows takes it at once.
  const [held, setHeld] = useState(() => new Map(providers.map((p) => [p.id, snapshotOf(p)])));
  const shownProviders = useMemo(
    () =>
      providers.map((p) => {
        const snapshot = held.get(p.id);
        if (!snapshot || (snapshot.availableModels === p.availableModels && snapshot.fetchError === p.fetchError)) {
          return p;
        }
        const shown = { ...p, ...snapshot };
        return catalogueFor(shown).models.length === 0 ? p : shown;
      }),
    [providers, held],
  );
  const catalogues = useMemo(
    () => new Map(shownProviders.map((p) => [p.id, catalogueFor(p)])),
    [shownProviders],
  );
  const glyphs = useMemo(() => providerGlyphs(providers), [providers]);

  const stored = typeof value === "object" && value !== null ? value : null;
  const current = value === "inherit" ? inheritTarget : stored;
  const [tab, setTab] = useState<Tab>(() => openingTab(providers, favorites, current));
  const [search, setSearch] = useState("");
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const query = search.trim();

  const showLatest = () =>
    setHeld(new Map(useAppStore.getState().settings.aiConfig.providers.map((p) => [p.id, snapshotOf(p)])));
  const refresh = async (providerId: string) => {
    await checkProvider(providerId);
    showLatest();
  };

  const storedRecents = useAppStore((s) => s.settings.aiConfig.recents);
  const recents = storedRecents ?? [];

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
    showLatest();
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
        role={model.role}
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
    body = (
      <FavoritesPane
        favorites={favorites}
        current={stored}
        recents={recents}
        providers={shownProviders}
        catalogues={catalogues}
        row={row}
      />
    );
  } else {
    const provider = shownProviders.find((p) => p.id === tab);
    const latest = providers.find((p) => p.id === tab);
    if (provider && latest) {
      body = (
        <ProviderPane
          provider={provider}
          catalogue={catalogues.get(provider.id)!}
          current={stored && storedProvider?.id === provider.id ? stored.model : null}
          recents={recents.filter((ref) => findProvider(providers, ref)?.id === provider.id).map((ref) => ref.model)}
          check={checking.has(provider.id) ? "running" : listChanged(provider, latest) ? "finished" : "idle"}
          checkFailed={!!latest.fetchError}
          onRefresh={() => void refresh(provider.id)}
          onShowLatest={showLatest}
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
      <CheckStatus providers={providers} checking={checking} />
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
            onValueChange={(next) => {
              showLatest();
              setSearch(next);
            }}
            placeholder="Search all models or type a model id"
            className="h-9 w-full bg-transparent text-sm outline-none placeholder:text-muted-foreground"
          />
        </div>
        <CommandPrimitive.List onKeyDown={keepEnterOnButtons} className="min-h-0 flex-1 overflow-y-auto p-1">
          {storedMissing && stored && (
            <div role="note" className="flex items-center gap-2 px-2 py-1.5 text-sm text-destructive">
              <AlertTriangle className="size-3.5 shrink-0" />
              <span className="min-w-0 flex-1">
                <span className="block truncate">{refName(stored)} · Unavailable</span>
                <span className="block truncate text-xs text-muted-foreground">
                  {storedProvider
                    ? `${storedProvider.label} is off. Turn it on, or pick a model below.`
                    : "Pick a model below."}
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
            <div className="px-2 py-4 text-center text-sm text-muted-foreground">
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

/**
 * cmdk picks the highlighted row on any Enter that reaches its root. An Enter
 * on a button inside the list belongs to that button.
 */
function keepEnterOnButtons(e: KeyboardEvent<HTMLElement>) {
  if (e.key === "Enter" && (e.target as HTMLElement).closest("button")) e.stopPropagation();
}

/** Tells a screen reader when a check finishes. */
function CheckStatus({ providers, checking }: { providers: Provider[]; checking: ReadonlySet<string> }) {
  const [seen, setSeen] = useState({ checking, message: "" });
  if (seen.checking !== checking) {
    const finished = providers.filter((p) => seen.checking.has(p.id) && !checking.has(p.id));
    const message = finished.map((p) => (p.fetchError ? `${p.label} check failed.` : `${p.label} models checked.`));
    setSeen({ checking, message: message.join(" ") });
  }
  return (
    <span role="status" className="sr-only">
      {seen.message}
    </span>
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
    <div className="flex h-7 shrink-0 items-center gap-2 px-2 text-xs text-muted-foreground">
      <span className="min-w-0 truncate font-medium text-foreground">{children}</span>
      {aside}
    </div>
  );
}

function FavoritesPane({
  favorites,
  current,
  recents,
  providers,
  catalogues,
  row,
}: {
  favorites: FavoriteEntry[];
  current: ModelRef | null;
  recents: ModelRef[];
  providers: Provider[];
  catalogues: Map<string, ProviderCatalogue>;
  row: RowRenderer;
}) {
  const isFavorite = (ref: ModelRef) => favorites.some((f) => sameModelRef(f.ref, ref));
  const offered = (ref: ModelRef) => {
    const provider = findProvider(providers, ref);
    const model = provider?.enabled && catalogues.get(provider.id)?.models.find((m) => m.id === ref.model);
    return provider && model ? { provider, model } : null;
  };
  const modelFor = (ref: ModelRef): CatalogueModel =>
    offered(ref)?.model ?? {
      id: ref.model,
      name: modelDisplayName(ref.kind, ref.model),
      group: "added",
      isDefault: false,
    };
  const currentProvider = current && !isFavorite(current) ? findProvider(providers, current) : undefined;
  const recent = recents
    .filter((ref) => !isFavorite(ref) && !(current && sameModelRef(ref, current)))
    .flatMap((ref) => offered(ref) ?? [])
    .slice(0, 3);
  return (
    <>
      <PaneHeading>Favorites</PaneHeading>
      {current &&
        currentProvider?.enabled &&
        row(currentProvider, modelFor(current))}
      {favorites.length === 0 && (
        <p className="px-2 py-3 text-sm text-muted-foreground">
          No favorites yet. Star a model to keep it here.
        </p>
      )}
      {favorites.map(({ ref, provider }) => {
        const model = modelFor(ref);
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
      {recent.length > 0 && (
        <CommandPrimitive.Group heading="Recent" className={SECTION}>
          {recent.map(({ provider, model }) => row(provider, model))}
        </CommandPrimitive.Group>
      )}
    </>
  );
}

/** A headed block of rows. */
const SECTION =
  "[&_[cmdk-group-heading]]:px-2 [&_[cmdk-group-heading]]:pt-1.5 [&_[cmdk-group-heading]]:pb-0.5 [&_[cmdk-group-heading]]:text-xs [&_[cmdk-group-heading]]:text-muted-foreground";

/** What an open section is called. The rest need no heading: the check marks the current choice, and the pane names the provider. */
const SECTION_HEADING: Partial<Record<PickerSection["key"], string>> = {
  recent: "Recent",
  recommended: GROUP_LABEL.recommended,
  newest: GROUP_LABEL.newest,
  added: GROUP_LABEL.added,
};

/** The pane heading's refresh control: one fixed slot, so a check never moves the rows. */
function RefreshControl({
  label,
  check,
  checkFailed,
  onRefresh,
  onShowLatest,
}: {
  label: string;
  check: "idle" | "running" | "finished";
  checkFailed: boolean;
  onRefresh: () => void;
  onShowLatest: () => void;
}) {
  if (check === "finished") {
    return (
      <button
        type="button"
        onClick={onShowLatest}
        className={cn("shrink-0 underline underline-offset-2", checkFailed ? "text-destructive" : "text-foreground")}
      >
        {checkFailed ? "Check failed" : "Show updates"}
      </button>
    );
  }
  const running = check === "running";
  const Icon = running ? Loader2 : RefreshCw;
  const name = running ? `Checking ${label}` : `Refresh ${label} models`;
  return (
    <button
      type="button"
      aria-label={name}
      title={name}
      // Not `disabled`, which would drop keyboard focus when Refresh is pressed.
      aria-disabled={running}
      onClick={running ? undefined : onRefresh}
      className="flex size-5 shrink-0 items-center justify-center rounded transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
    >
      <Icon className={cn("size-3", running && "animate-spin")} />
    </button>
  );
}

/** Why a pane has no models. */
function emptyReason(provider: Provider, catalogue: ProviderCatalogue, checking: boolean): string {
  if (catalogue.hidden.length > 0) return `Every ${provider.label} model is hidden.`;
  if (checking) return "Checking…";
  if (provider.availableModels === undefined) return `${provider.label} hasn't listed its models yet.`;
  return `${provider.label} lists no text models.`;
}

function ProviderPane({
  provider,
  catalogue,
  current,
  recents,
  check,
  checkFailed,
  expanded,
  onRefresh,
  onShowLatest,
  onToggleGroup,
  onManageModels,
  onSetUp,
  row,
}: {
  provider: Provider;
  catalogue: ProviderCatalogue;
  /** The host's stored model id when its choice names this provider. */
  current: string | null;
  /** This provider's recently used model ids, newest first. */
  recents: string[];
  /** `finished` when a check brought something this pane doesn't show yet. */
  check: "idle" | "running" | "finished";
  checkFailed: boolean;
  expanded: ReadonlySet<string>;
  onRefresh: () => void;
  onShowLatest: () => void;
  onToggleGroup: (key: string) => void;
  onManageModels: () => void;
  onSetUp: () => void;
  row: RowRenderer;
}) {
  const sections = pickerSections(provider.kind, catalogue, { current, recents });

  // A stored model the list doesn't offer still runs (the provider decides);
  // the badge says why it isn't in the list.
  const sectionRow = (model: CatalogueModel) => {
    if (catalogue.models.some((m) => m.id === model.id)) return row(provider, model);
    return row(
      provider,
      model,
      catalogue.hidden.some((m) => m.id === model.id)
        ? { badge: { text: "Hidden" }, title: "Hidden from the picker. Show it again in Models." }
        : {
            badge: { text: "Not listed" },
            title: `${provider.label} didn't list this model at its last check. YapStack still sends to it.`,
          },
    );
  };

  const renderSection = ({ key, collapsed, models }: PickerSection) => {
    const heading = SECTION_HEADING[key];
    if (heading) {
      return (
        <CommandPrimitive.Group key={key} heading={heading} className={SECTION}>
          {models.map(sectionRow)}
        </CommandPrimitive.Group>
      );
    }
    if (!collapsed) return <Fragment key={key}>{models.map(sectionRow)}</Fragment>;
    const id = `${provider.id}:${key}`;
    const isOpen = expanded.has(id);
    return (
      <Fragment key={key}>
        <CommandPrimitive.Item
          value={`${id}::__group__`}
          onSelect={() => onToggleGroup(id)}
          aria-expanded={isOpen}
          className={cn(ITEM, "text-muted-foreground")}
        >
          <ChevronRight className={cn("size-3.5 shrink-0 transition-transform", isOpen && "rotate-90")} />
          <span className="min-w-0 flex-1 truncate">{GROUP_LABEL[key as "more" | "older"]}</span>
          <span className="shrink-0 text-xs tabular-nums">{models.length}</span>
        </CommandPrimitive.Item>
        {isOpen && models.map(sectionRow)}
      </Fragment>
    );
  };

  return (
    <>
      <PaneHeading
        aside={
          <>
            <LocalityBadge provider={provider} />
            <span className="ml-auto flex shrink-0 items-center gap-2">
              {provider.enabled && (
                <RefreshControl
                  label={provider.label}
                  check={check}
                  checkFailed={checkFailed}
                  onRefresh={onRefresh}
                  onShowLatest={onShowLatest}
                />
              )}
              <button
                type="button"
                onClick={onManageModels}
                className="underline-offset-2 hover:text-foreground hover:underline"
              >
                Models…
              </button>
            </span>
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
          <span className="shrink-0 text-xs underline underline-offset-2">Set up {provider.label}</span>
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
                <span className="block truncate text-xs text-muted-foreground">{provider.fetchError}</span>
              </span>
              <span className="shrink-0 text-xs underline underline-offset-2">Set up {provider.label}</span>
            </CommandPrimitive.Item>
          )}
          {sections.map(renderSection)}
          {catalogue.models.length === 0 && (
            <div className="space-y-1 px-2 py-3 text-sm text-muted-foreground">
              <p>{emptyReason(provider, catalogue, check === "running")}</p>
              <p className="flex gap-3">
                <button
                  type="button"
                  aria-disabled={check === "running"}
                  onClick={check === "running" ? undefined : onRefresh}
                  className="underline underline-offset-2 hover:text-foreground aria-disabled:opacity-50"
                >
                  Refresh
                </button>
                <button
                  type="button"
                  onClick={onManageModels}
                  className="underline underline-offset-2 hover:text-foreground"
                >
                  {catalogue.hidden.length > 0 ? "Show a model" : "Add a model id"}
                </button>
              </p>
            </div>
          )}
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
        <p className="px-2 py-3 text-sm text-muted-foreground">No models match.</p>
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
  /** What a recommended model is for. Shown in place of its id. */
  role?: string;
  selected: boolean;
  favorite: boolean;
  disabled?: boolean;
  badge?: { text: string; tone?: "destructive" };
  title?: string;
  onSelect: () => void;
  onToggleFavorite: () => void;
}

/**
 * Every model row has one shape: the provider's icon, the name (with what a
 * recommended model is for, or the id when the name differs), an optional state badge, the favorite star and the
 * check. The icon names the provider, so a row needs no second line.
 */
function ModelRow({
  value,
  kind,
  providerLabel,
  name,
  id,
  role,
  selected,
  favorite,
  disabled,
  badge,
  title,
  onSelect,
  onToggleFavorite,
}: RowProps) {
  // Named for what it picks; the star inside it is a mouse shortcut with its own label.
  const accessibleName = `${name}${name !== id ? ` (${id})` : ""}${role ? `, ${role}` : ""}${badge ? `, ${badge.text}` : ""}`;
  return (
    <CommandPrimitive.Item
      value={value}
      onSelect={onSelect}
      disabled={disabled}
      title={title ?? (role ? id : undefined)}
      aria-label={accessibleName}
      className={ITEM}
    >
      <ProviderMark kind={kind} label={providerLabel} className="text-muted-foreground" />
      <span className="flex min-w-0 flex-1 items-baseline gap-1.5">
        <span className="truncate">{name}</span>
        {(role || name !== id) && (
          <span className="truncate text-xs text-muted-foreground">{role ?? id}</span>
        )}
      </span>
      {badge && (
        <span
          className={cn(
            "shrink-0 text-xs",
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
