import { useMemo, useState } from "react";
import { Command as CommandPrimitive } from "cmdk";
import { AlertTriangle, Check, ChevronDown, Cloud, Laptop, Search } from "lucide-react";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { useAppStore } from "@/stores/appStore";
import {
  findProvider,
  isLoopbackAddress,
  providerLocality,
  sameModelRef,
  type ModelChoice,
  type ModelRef,
  type Provider,
  type SlotModelChoice,
} from "@/lib/ai";
import { cn } from "@/lib/utils";
import { PROVIDER_KIND_ICONS } from "./providerKindIcons";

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

/** One component chooses a model everywhere: chat bar, Models section, slots, Insights. */
export function ModelPicker(props: ModelPickerProps) {
  const { ariaLabel, variant = "pill", inheritTarget = null, modes, value } = props;
  const providers = useAppStore((s) => s.settings.aiConfig.providers);
  const [open, setOpen] = useState(false);

  const shown: ModelRef | null =
    value === "inherit" ? inheritTarget : value === "off" ? null : value;
  const shownProvider = shown ? findProvider(providers, shown) : undefined;
  const unavailable = shown !== null && !shownProvider?.enabled;
  const Icon = shown ? PROVIDER_KIND_ICONS[shown.kind] : null;

  let label: string;
  if (value === "off") label = "Off";
  else if (value === "inherit") label = `Default · ${inheritTarget?.model || "not set"}`;
  else if (value === null) label = "Choose a model";
  else label = value.model || "Unnamed model";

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
              : "h-6 max-w-65 justify-between rounded-sm border-input bg-card pr-1.5 pl-2.25 text-body hover:border-foreground/25",
            (value === "off" || value === null || (value === "inherit" && !inheritTarget)) &&
              "text-muted-foreground",
            unavailable && "border-destructive/50 text-destructive",
          )}
        >
          <span className="flex min-w-0 items-center gap-1.5">
            {unavailable ? (
              <AlertTriangle className="size-3 shrink-0" />
            ) : (
              Icon && <Icon className="size-3 shrink-0 text-muted-foreground" />
            )}
            {value === "inherit" ? (
              <>
                <span className={cn("shrink-0", !unavailable && inheritTarget && "text-muted-foreground")}>
                  {"Default · "}
                </span>
                <span className="truncate">{inheritTarget?.model || "not set"}</span>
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
        className={cn(
          "p-0",
          variant === "pill" ? "w-80" : "w-[max(var(--radix-popover-trigger-width),20rem)]",
        )}
      >
        <ModelPickerList
          providers={providers}
          value={value}
          modes={modes}
          inheritTarget={inheritTarget}
          onSelect={select}
          onManageProviders={() => setOpen(false)}
        />
      </PopoverContent>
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
        "inline-flex shrink-0 items-center gap-1 text-[11px] font-normal text-muted-foreground",
        className,
      )}
    >
      <Icon className="size-3" />
      {providerLocality(provider)}
    </span>
  );
}

const ITEM =
  "flex cursor-default select-none items-center gap-2 rounded-md px-2 py-1.5 text-xs outline-none data-[selected=true]:bg-accent data-[selected=true]:text-accent-foreground";

/**
 * The popover body. Radix mounts it only while open, so a closed picker does no
 * list work, and typing in the search re-renders only this list.
 */
function ModelPickerList({
  providers,
  value,
  modes,
  inheritTarget,
  onSelect,
  onManageProviders,
}: {
  providers: Provider[];
  value: SlotModelChoice | null;
  modes: HostChoice["modes"];
  inheritTarget: ModelRef | null;
  onSelect: (next: SlotModelChoice) => void;
  onManageProviders: () => void;
}) {
  const [search, setSearch] = useState("");
  const query = search.trim();
  const needle = query.toLowerCase();

  const groups = useMemo(
    () =>
      providers.map((provider) => {
        const catalogue = provider.enabled ? (provider.availableModels ?? []) : [];
        return {
          provider,
          models: needle ? catalogue.filter((m) => m.toLowerCase().includes(needle)) : catalogue,
          offerCustom: provider.enabled && query !== "" && !catalogue.includes(query),
        };
      }),
    [providers, needle, query],
  );

  const stored = typeof value === "object" && value !== null ? value : null;
  const storedProvider = stored ? findProvider(providers, stored) : undefined;
  const storedMissing = stored !== null && !storedProvider?.enabled;
  const isSelected = (ref: ModelRef) => stored !== null && sameModelRef(stored, ref);

  const manageProviders = () => {
    onManageProviders();
    const { setSettingsRequest, navigateTo } = useAppStore.getState();
    setSettingsRequest("ai");
    navigateTo("settings");
  };

  return (
    <CommandPrimitive shouldFilter={false} loop className="flex flex-col text-popover-foreground">
      <div className="flex items-center gap-2 border-b border-border px-2.5">
        <Search className="size-3.5 shrink-0 text-muted-foreground" />
        <CommandPrimitive.Input
          autoFocus
          value={search}
          onValueChange={setSearch}
          placeholder="Search models or type a model id"
          className="h-9 w-full bg-transparent text-xs outline-none placeholder:text-muted-foreground"
        />
      </div>
      <CommandPrimitive.List className="max-h-72 overflow-y-auto p-1">
        {(modes !== "none" || storedMissing) && (
          <CommandPrimitive.Group>
            {storedMissing && stored && (
              <div role="note" className="flex items-center gap-2 px-2 py-1.5 text-xs text-destructive">
                <AlertTriangle className="size-3.5 shrink-0" />
                <span className="min-w-0 flex-1">
                  <span className="block truncate">{stored.model || "Unnamed model"} · Unavailable</span>
                  <span className="block truncate text-[11px] text-muted-foreground">
                    {storedProvider
                      ? `${storedProvider.label} is off. Turn it on, or pick a model below.`
                      : "Needs a model on this device. Pick one below."}
                  </span>
                </span>
              </div>
            )}
            {modes !== "none" && (
              <CommandPrimitive.Item value="__inherit__" onSelect={() => onSelect("inherit")} className={ITEM}>
                <span className="min-w-0 flex-1 truncate">
                  Use default ({inheritTarget?.model || "not set"})
                </span>
                {value === "inherit" && <Check className="size-3.5 shrink-0" />}
              </CommandPrimitive.Item>
            )}
            {modes === "off-or-inherit" && (
              <CommandPrimitive.Item value="__off__" onSelect={() => onSelect("off")} className={ITEM}>
                <span className="min-w-0 flex-1 truncate">Off — no AI rewrite</span>
                {value === "off" && <Check className="size-3.5 shrink-0" />}
              </CommandPrimitive.Item>
            )}
          </CommandPrimitive.Group>
        )}

        {groups.length === 0 && (
          <p className="px-2 py-4 text-center text-xs text-muted-foreground">
            No providers yet. Add one to choose a model.
          </p>
        )}

        {groups.map(({ provider, models, offerCustom }) => {
          const Icon = PROVIDER_KIND_ICONS[provider.kind];
          const ref = (model: string): ModelRef => ({
            kind: provider.kind,
            label: provider.label,
            model,
          });
          return (
            <CommandPrimitive.Group
              key={provider.id}
              heading={
                <span className="flex items-center gap-1.5">
                  <Icon className="size-3 shrink-0" />
                  <span className="truncate font-medium text-foreground">{provider.label}</span>
                  <LocalityBadge provider={provider} className="ml-auto" />
                </span>
              }
              className="mt-1 border-t border-border pt-1 first:mt-0 first:border-t-0 first:pt-0 [&_[cmdk-group-heading]]:px-2 [&_[cmdk-group-heading]]:py-1.5 [&_[cmdk-group-heading]]:text-[11px] [&_[cmdk-group-heading]]:text-muted-foreground"
            >
              {!provider.enabled && (
                <CommandPrimitive.Item
                  value={`${provider.id}::__off__`}
                  onSelect={manageProviders}
                  className={cn(ITEM, "text-muted-foreground")}
                >
                  <span className="min-w-0 flex-1 truncate">Off</span>
                  <span className="shrink-0 text-[11px] underline underline-offset-2">Set up</span>
                </CommandPrimitive.Item>
              )}
              {provider.enabled && provider.fetchError && (
                <CommandPrimitive.Item
                  value={`${provider.id}::__setup__`}
                  onSelect={manageProviders}
                  className={cn(ITEM, "text-destructive")}
                >
                  <AlertTriangle className="size-3.5 shrink-0" />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate">Last check failed</span>
                    <span className="block truncate text-[11px] text-muted-foreground">
                      {provider.fetchError}
                    </span>
                  </span>
                  <span className="shrink-0 text-[11px] underline underline-offset-2">Set up</span>
                </CommandPrimitive.Item>
              )}
              {models.map((model) => (
                <CommandPrimitive.Item
                  key={model}
                  value={`${provider.id}::${model}`}
                  onSelect={() => onSelect(ref(model))}
                  className={ITEM}
                >
                  <span className="min-w-0 flex-1 truncate">{model}</span>
                  {isSelected(ref(model)) && <Check className="size-3.5 shrink-0" />}
                </CommandPrimitive.Item>
              ))}
              {offerCustom && (
                <CommandPrimitive.Item
                  value={`${provider.id}::__custom__`}
                  onSelect={() => onSelect(ref(query))}
                  className={ITEM}
                >
                  <span className="min-w-0 flex-1 truncate text-muted-foreground">
                    Use <span className="text-foreground">&ldquo;{query}&rdquo;</span> as the model id
                  </span>
                </CommandPrimitive.Item>
              )}
              {provider.enabled && models.length === 0 && !offerCustom && !provider.fetchError && (
                <p className="px-2 py-1.5 text-[11px] text-muted-foreground">
                  {needle ? "No matching models." : "No models listed. Type a model id above."}
                </p>
              )}
            </CommandPrimitive.Group>
          );
        })}
      </CommandPrimitive.List>
      <button
        type="button"
        onClick={manageProviders}
        className="border-t border-border px-3 py-2 text-left text-[11px] text-muted-foreground transition-colors hover:text-foreground"
      >
        Manage providers…
      </button>
    </CommandPrimitive>
  );
}
