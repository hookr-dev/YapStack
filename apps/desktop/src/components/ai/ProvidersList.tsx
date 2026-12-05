import { useState } from "react";
import { toast } from "sonner";
import { AlertTriangle, Loader2, MoreHorizontal } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  PROVIDER_KINDS,
  uniqueProviderLabel,
  type AIProviderKind,
  type Provider,
} from "@/lib/ai";
import { choiceUsesProvider, moveChoice } from "@/lib/ai-config";
import { moveChatContextModelRefs } from "@/lib/db";
import { formatRelativeTime } from "@/lib/utils";
import { useProviderCheck } from "@/hooks/useProviderCheck";
import type { ConnectRequest } from "./ConnectFlow";
import { LocalityBadge } from "./ModelPicker";
import { ProviderModelsDialog } from "./ProviderModels";
import { catalogueFor } from "@/lib/model-catalogue";
import { PROVIDER_KIND_ICONS } from "./providerKindIcons";

/** Rows for kinds with nothing configured: local servers, then cloud, then custom. */
const KIND_ORDER: AIProviderKind[] = ["ollama", "lmstudio", "llamacpp", "openai", "openrouter", "custom"];

const USAGE_LABELS = {
  actions: "AI actions & summaries",
  dictation: "Dictation AI rewrite",
  insights: "Live insights",
} as const;

type Row = { type: "provider"; provider: Provider } | { type: "kind"; kind: AIProviderKind };

/**
 * Every supported kind, configured or not: providers that are on first, then
 * each kind in `KIND_ORDER` as its providers that are off, or one Connect row
 * when it has none.
 */
function listRows(providers: Provider[]): Row[] {
  const rows: Row[] = providers
    .filter((p) => p.enabled)
    .map((provider) => ({ type: "provider", provider }));
  for (const kind of KIND_ORDER) {
    const ofKind = providers.filter((p) => p.kind === kind);
    if (ofKind.length === 0) rows.push({ type: "kind", kind });
    for (const provider of ofKind) {
      if (!provider.enabled) rows.push({ type: "provider", provider });
    }
  }
  return rows;
}

/** Choices on this device that name `provider`, for the Remove confirmation. */
function choicesUsing(provider: Provider): string[] {
  const { aiConfig, dictation, insights } = useAppStore.getState().settings;
  const names: string[] = [];
  if (choiceUsesProvider(aiConfig.defaultModel, provider)) names.push("Default model");
  for (const usage of ["actions", "dictation", "insights"] as const) {
    if (choiceUsesProvider(aiConfig.usageDefaults[usage], provider)) names.push(USAGE_LABELS[usage]);
  }
  for (const s of dictation.slots) {
    if (choiceUsesProvider(s.model, provider)) names.push(`Dictation slot “${s.name}”`);
  }
  for (const s of insights.slots) {
    if (choiceUsesProvider(s.model, provider)) names.push(`Insight “${s.name}”`);
  }
  return names;
}

function updateProvider(id: string, patch: Partial<Provider>) {
  const { settings, updateSettings } = useAppStore.getState();
  const config = settings.aiConfig;
  updateSettings({
    aiConfig: {
      ...config,
      providers: config.providers.map((p) => (p.id === id ? { ...p, ...patch } : p)),
    },
  });
}

/**
 * Rename a provider and move this device's choices with it, in one step. This
 * is the only action that rewrites stored choices.
 */
function renameProvider(provider: Provider, label: string) {
  const { settings, updateSettings } = useAppStore.getState();
  const config = settings.aiConfig;
  const next = { ...provider, label };
  const move = <T extends Parameters<typeof moveChoice>[0]>(c: T) => moveChoice(c, provider, next);
  updateSettings({
    aiConfig: {
      ...config,
      providers: config.providers.map((p) => (p.id === provider.id ? next : p)),
      defaultModel: move(config.defaultModel),
      usageDefaults: {
        actions: move(config.usageDefaults.actions),
        dictation: move(config.usageDefaults.dictation),
        insights: move(config.usageDefaults.insights),
      },
      favorites: config.favorites?.map(move),
    },
    dictation: {
      ...settings.dictation,
      slots: settings.dictation.slots.map((s) => ({ ...s, model: move(s.model) })),
    },
    insights: {
      ...settings.insights,
      slots: settings.insights.slots.map((s) => ({ ...s, model: move(s.model) })),
    },
  });
  moveChatContextModelRefs(provider, next).catch((e: unknown) => {
    toast.error(
      `Couldn't move chat model choices to “${label}”: ${e instanceof Error ? e.message : String(e)}`,
    );
  });
}

/**
 * The Providers list: one row per configured provider and one Connect row per
 * kind with none. Connecting is the host's job (`onConnect`), so Settings can
 * open a dialog and onboarding can show the flow inline.
 */
export function ProvidersList({ onConnect }: { onConnect: (request: ConnectRequest) => void }) {
  const providers = useAppStore((s) => s.settings.aiConfig.providers);
  const { check, checkingId } = useProviderCheck();
  const [renaming, setRenaming] = useState<Provider | null>(null);
  const [managing, setManaging] = useState<string | null>(null);
  const [removing, setRemoving] = useState<{ provider: Provider; affected: string[] } | null>(null);

  return (
    <>
      <ul className="divide-y divide-border rounded-md border border-border bg-card">
        {listRows(providers).map((row) =>
          row.type === "kind" ? (
            <KindRow key={row.kind} kind={row.kind} onConnect={() => onConnect({ kind: row.kind })} />
          ) : (
            <ProviderRow
              key={row.provider.id}
              provider={row.provider}
              checking={checkingId === row.provider.id}
              onToggle={(enabled) => updateProvider(row.provider.id, { enabled })}
              onTest={() => void check(row.provider.id)}
              onModels={() => setManaging(row.provider.id)}
              onRename={() => setRenaming(row.provider)}
              onUpdate={() => onConnect({ kind: row.provider.kind, provider: row.provider })}
              onAddAnother={() => onConnect({ kind: row.provider.kind })}
              onRemove={() =>
                setRemoving({ provider: row.provider, affected: choicesUsing(row.provider) })
              }
            />
          ),
        )}
      </ul>

      {managing && <ProviderModelsDialog providerId={managing} onClose={() => setManaging(null)} />}

      {renaming && (
        <RenameDialog
          provider={renaming}
          providers={providers}
          onClose={() => setRenaming(null)}
          onRename={(label) => {
            renameProvider(renaming, label);
            setRenaming(null);
          }}
        />
      )}

      {removing && (
        <AlertDialog open onOpenChange={(open) => !open && setRemoving(null)}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Remove “{removing.provider.label}”?</AlertDialogTitle>
              <AlertDialogDescription asChild>
                <div className="space-y-2 text-xs">
                  <p>Its API key and model list are deleted from this computer.</p>
                  {removing.affected.length > 0 && (
                    <>
                      <p>
                        These keep their model choice and show as Unavailable until you pick
                        another model:
                      </p>
                      <ul className="list-disc pl-5 text-muted-foreground">
                        {removing.affected.map((name) => (
                          <li key={name}>{name}</li>
                        ))}
                      </ul>
                    </>
                  )}
                  <p className="text-muted-foreground">
                    Chats that picked one of its models show it as Unavailable too. To keep
                    everything but stop using it, turn it off instead.
                  </p>
                </div>
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="bg-destructive text-white hover:bg-destructive/90"
                onClick={() => {
                  const { settings, updateSettings } = useAppStore.getState();
                  const config = settings.aiConfig;
                  updateSettings({
                    aiConfig: {
                      ...config,
                      providers: config.providers.filter((p) => p.id !== removing.provider.id),
                    },
                  });
                  setRemoving(null);
                }}
              >
                Remove
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      )}
    </>
  );
}

function KindRow({ kind, onConnect }: { kind: AIProviderKind; onConnect: () => void }) {
  const info = PROVIDER_KINDS[kind];
  const Icon = PROVIDER_KIND_ICONS[kind];
  return (
    <li className="flex items-center gap-3 px-3 py-2.5">
      <Icon className="size-4 shrink-0 text-muted-foreground" aria-hidden />
      <div className="min-w-0 flex-1">
        <div className="text-xs font-medium">{info.name}</div>
        <div className="text-[11px] text-muted-foreground">
          {kind === "custom" ? (
            "Any server that speaks the OpenAI API"
          ) : (
            <LocalityBadge provider={{ baseUrl: info.defaultBaseUrl, label: info.name }} />
          )}
        </div>
      </div>
      <Button
        size="sm"
        variant="outline"
        className="h-7 shrink-0 text-xs"
        onClick={onConnect}
        aria-label={`Connect ${info.name}`}
      >
        Connect
      </Button>
    </li>
  );
}

function ProviderStatus({ provider, checking }: { provider: Provider; checking: boolean }) {
  if (checking) {
    return (
      <span className="inline-flex items-center gap-1">
        <Loader2 className="size-3 animate-spin" />
        Checking…
      </span>
    );
  }
  if (!provider.enabled) return <span>Off</span>;
  if (provider.fetchError) {
    return (
      <span className="inline-flex min-w-0 items-center gap-1 text-destructive">
        <AlertTriangle className="size-3 shrink-0" />
        <span className="truncate" title={provider.fetchError}>
          {provider.fetchError}
        </span>
      </span>
    );
  }
  if (provider.availableModels === undefined) return <span>Not checked yet</span>;
  // Models the pickers offer: text models, less any the user hid.
  const count = catalogueFor(provider).models.length;
  const checked = provider.fetchedAt
    ? ` · checked ${formatRelativeTime(provider.fetchedAt).toLowerCase()}`
    : "";
  return (
    <span className="truncate">
      Connected · {count} model{count === 1 ? "" : "s"}
      {checked}
    </span>
  );
}

function ProviderRow({
  provider,
  checking,
  onToggle,
  onTest,
  onModels,
  onRename,
  onUpdate,
  onAddAnother,
  onRemove,
}: {
  provider: Provider;
  checking: boolean;
  onToggle: (enabled: boolean) => void;
  onTest: () => void;
  onModels: () => void;
  onRename: () => void;
  onUpdate: () => void;
  onAddAnother: () => void;
  onRemove: () => void;
}) {
  const info = PROVIDER_KINDS[provider.kind];
  const Icon = PROVIDER_KIND_ICONS[provider.kind];
  const noun = info.needsKey ? "account" : "server";
  return (
    <li className="flex items-center gap-3 px-3 py-2.5">
      <Icon
        className={`size-4 shrink-0 ${provider.enabled ? "text-foreground" : "text-muted-foreground/60"}`}
        aria-hidden
      />
      <div className="min-w-0 flex-1">
        <div className="flex min-w-0 items-baseline gap-1.5">
          <span className="truncate text-xs font-medium">{provider.label}</span>
          {provider.label !== info.name && (
            <span className="shrink-0 text-[11px] text-muted-foreground">{info.name}</span>
          )}
        </div>
        <div
          role="status"
          aria-label={`${provider.label} status`}
          className="flex min-w-0 items-center gap-1.5 text-[11px] text-muted-foreground"
        >
          <LocalityBadge provider={provider} />
          <span aria-hidden className="text-muted-foreground/50">
            ·
          </span>
          <ProviderStatus provider={provider} checking={checking} />
        </div>
      </div>
      <Switch
        checked={provider.enabled}
        onCheckedChange={onToggle}
        aria-label={`Use ${provider.label}`}
      />
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            variant="ghost"
            size="icon-sm"
            className="text-muted-foreground hover:text-foreground"
            aria-label={`${provider.label} options`}
          >
            <MoreHorizontal className="size-3.5" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" className="w-52">
          <DropdownMenuItem onSelect={onModels}>Models…</DropdownMenuItem>
          <DropdownMenuItem onSelect={onTest} disabled={checking}>
            Test
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={onRename}>Rename…</DropdownMenuItem>
          <DropdownMenuItem onSelect={onUpdate}>
            {info.needsKey ? "Change key…" : "Change address…"}
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={onAddAnother}>Add another {noun}…</DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem className="text-destructive focus:text-destructive" onSelect={onRemove}>
            Remove…
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </li>
  );
}

function RenameDialog({
  provider,
  providers,
  onClose,
  onRename,
}: {
  provider: Provider;
  providers: Provider[];
  onClose: () => void;
  onRename: (label: string) => void;
}) {
  const [label, setLabel] = useState(provider.label);
  const kindName = PROVIDER_KINDS[provider.kind].name;
  const trimmed = label.trim();
  const taken =
    trimmed !== "" && uniqueProviderLabel(providers, provider.kind, trimmed, provider.id) !== trimmed;
  const changed = trimmed !== "" && trimmed !== provider.label;

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-sm">
        <form
          className="contents"
          onSubmit={(e) => {
            e.preventDefault();
            if (changed && !taken) onRename(trimmed);
          }}
        >
          <DialogHeader>
            <DialogTitle>Rename {provider.label}</DialogTitle>
            <DialogDescription>
              Model choices find this provider by name, so each {kindName} provider needs its own.
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-1.5 py-2">
            <Label htmlFor="rename-label" className="text-xs text-muted-foreground">
              Name
            </Label>
            <Input
              id="rename-label"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              className="h-8 text-xs"
              aria-invalid={taken}
              autoFocus
            />
            {taken ? (
              <p className="text-[11px] text-destructive">
                Another {kindName} provider already uses this name.
              </p>
            ) : (
              changed && (
                <p className="text-[11px] text-muted-foreground">
                  Model choices on this computer that use “{provider.label}” move to “{trimmed}”.
                </p>
              )
            )}
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" size="sm" onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" size="sm" disabled={!changed || taken}>
              Rename
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
