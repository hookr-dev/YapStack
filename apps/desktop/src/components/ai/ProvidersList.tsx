import { useState } from "react";
import { toast } from "sonner";
import { CircleX, Loader2, MoreHorizontal } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import {
  Dialog,
  DialogContent,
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
  isFixedCloudAddress,
  uniqueProviderLabel,
  type AIProviderKind,
  type Provider,
} from "@/lib/ai";
import { choiceUsesProvider, moveChoice, reservedLabels } from "@/lib/ai-config";
import { moveChatContextModelRefs } from "@/lib/db";
import { formatRelativeTime } from "@/lib/utils";
import { checkProvider, useCheckingProviders } from "@/hooks/useProviderCheck";
import { SettingRow } from "@/components/settings/SettingRow";
import type { ConnectRequest } from "./ConnectFlow";
import { LocalityBadge } from "./ModelPicker";
import { ProviderModelsDialog } from "./ProviderModels";
import { catalogueFor } from "@/lib/model-catalogue";
import { ProviderMark } from "./ProviderMark";
import { ConnectGallery } from "./ConnectGallery";
import { USAGE_ROWS } from "./useModelTest";
import { REMOVED_NAME_IN_USE, useStoredChoices } from "./useStoredChoices";

/** Providers that are on first, then the ones turned off in Connect's kind order. */
function sortedProviders(providers: Provider[]): Provider[] {
  const order = Object.keys(PROVIDER_KINDS) as AIProviderKind[];
  const off = providers
    .filter((p) => !p.enabled)
    .sort((a, b) => order.indexOf(a.kind) - order.indexOf(b.kind));
  return [...providers.filter((p) => p.enabled), ...off];
}

/** Choices on this device that name `provider`, for the Remove confirmation. */
function choicesUsing(provider: Provider): string[] {
  const { aiConfig, dictation, insights } = useAppStore.getState().settings;
  const names: string[] = [];
  if (choiceUsesProvider(aiConfig.defaultModel, provider)) names.push("Default model");
  for (const { usage, label } of USAGE_ROWS) {
    if (choiceUsesProvider(aiConfig.usageDefaults[usage], provider)) names.push(label);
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
  const next = { kind: provider.kind, label };
  const move = <T extends Parameters<typeof moveChoice>[0]>(c: T) => moveChoice(c, provider, next);
  updateSettings({
    aiConfig: {
      ...config,
      providers: config.providers.map((p) => (p.id === provider.id ? { ...p, label } : p)),
      defaultModel: move(config.defaultModel),
      usageDefaults: {
        actions: move(config.usageDefaults.actions),
        dictation: move(config.usageDefaults.dictation),
        insights: move(config.usageDefaults.insights),
      },
      favorites: config.favorites?.map(move),
      recents: config.recents?.map(move),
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
 * The Providers list: one row per configured provider, then the Connect
 * gallery for every kind with none. Connecting is the host's job
 * (`onConnect`), so Settings can open a dialog and onboarding can show the
 * flow inline.
 */
export function ProvidersList({ onConnect }: { onConnect: (request: ConnectRequest) => void }) {
  const providers = useAppStore((s) => s.settings.aiConfig.providers);
  const checking = useCheckingProviders();
  const [renaming, setRenaming] = useState<Provider | null>(null);
  const [managing, setManaging] = useState<string | null>(null);
  const [removing, setRemoving] = useState<{ provider: Provider; affected: string[] } | null>(null);

  const configured = sortedProviders(providers);

  return (
    <>
      {configured.length > 0 && (
        <ul>
          {configured.map((provider) => (
            <ProviderRow
              key={provider.id}
              provider={provider}
              checking={checking.has(provider.id)}
              onToggle={(enabled) => updateProvider(provider.id, { enabled })}
              onTest={() => void checkProvider(provider.id)}
              onModels={() => setManaging(provider.id)}
              onRename={() => setRenaming(provider)}
              onUpdate={() => onConnect({ kind: provider.kind, provider })}
              onAddAnother={() => onConnect({ kind: provider.kind })}
              onRemove={() => setRemoving({ provider, affected: choicesUsing(provider) })}
            />
          ))}
        </ul>
      )}
      <ConnectGallery
        connectedKinds={new Set(providers.map((p) => p.kind))}
        onConnect={(kind) => onConnect({ kind })}
      />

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
                <div className="space-y-2 text-sm">
                  <p>Its API key and model list are deleted.</p>
                  {removing.affected.length > 0 && (
                    <>
                      <p>
                        These show as Unavailable until you pick another model:
                      </p>
                      <ul className="list-disc pl-5 text-muted-foreground">
                        {removing.affected.map((name) => (
                          <li key={name}>{name}</li>
                        ))}
                      </ul>
                    </>
                  )}
                  <p className="text-muted-foreground">
                    Chats that use it do too. To stop using it but keep everything, turn it
                    off instead.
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
                  const { id, kind, label, baseUrl } = removing.provider;
                  updateSettings({
                    aiConfig: {
                      ...config,
                      providers: config.providers.filter((p) => p.id !== id),
                      removedAtOtherAddress: [
                        ...(config.removedAtOtherAddress ?? []).filter(
                          (r) => r.kind !== kind || r.label !== label,
                        ),
                        ...(isFixedCloudAddress(kind, baseUrl) ? [] : [{ kind, label }]),
                      ],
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
  if (provider.availableModels === undefined) return <span>Not checked yet</span>;
  // Models the pickers offer: text models, less any the user hid.
  const count = catalogueFor(provider).models.length;
  const checked = provider.fetchedAt
    ? ` · checked ${formatRelativeTime(provider.fetchedAt).toLowerCase()}`
    : "";
  return (
    <span className="truncate">
      Connected · <span className="tabular-nums">{count}</span> model{count === 1 ? "" : "s"}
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
  const noun = info.needsKey ? "account" : "server";
  const failure = provider.enabled && !checking ? provider.fetchError : undefined;
  return (
    <li>
      <SettingRow
        label={
          <span className="flex min-w-0 items-center gap-1.5">
            <ProviderMark
              kind={provider.kind}
              label={provider.label}
              className={`mr-0.5 size-4 ${provider.enabled ? "text-foreground" : "text-muted-foreground/60"}`}
            />
            <span className="truncate">{provider.label}</span>
            {provider.label !== info.name && (
              <span className="shrink-0 text-muted-foreground">{info.name}</span>
            )}
          </span>
        }
        description={
          <div role="status" aria-label={`${provider.label} status`}>
            <div className="flex min-w-0 items-center gap-1.5">
              <LocalityBadge provider={provider} />
              {!failure && (
                <>
                  <span aria-hidden className="text-muted-foreground/50">
                    ·
                  </span>
                  <ProviderStatus provider={provider} checking={checking} />
                </>
              )}
            </div>
            {failure && (
              <p className="mt-0.5 flex items-start gap-1 text-destructive">
                <CircleX className="mt-px size-3 shrink-0" aria-hidden />
                {failure}
              </p>
            )}
          </div>
        }
        control={
          <>
            {failure && info.needsKey && (
              <Button size="compact" variant="secondary" onClick={onUpdate}>
                Change key…
              </Button>
            )}
            <Switch
              size="md"
              checked={provider.enabled}
              onCheckedChange={onToggle}
              aria-label={`Use ${provider.label}`}
            />
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button
                  variant="ghost"
                  size="icon-xs"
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
          </>
        }
      />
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
  const aiConfig = useAppStore((s) => s.settings.aiConfig);
  const choices = useStoredChoices();
  const changed = trimmed !== "" && trimmed !== provider.label;
  const reserved = reservedLabels(aiConfig, choices ?? [], provider.kind, provider.baseUrl);
  const taken =
    changed &&
    uniqueProviderLabel(providers, provider.kind, trimmed, provider.id, reserved) !== trimmed;

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-sm" aria-describedby={undefined}>
        <form
          className="contents"
          onSubmit={(e) => {
            e.preventDefault();
            if (changed && !taken && choices !== null) onRename(trimmed);
          }}
        >
          <DialogHeader>
            <DialogTitle>Rename {provider.label}</DialogTitle>
          </DialogHeader>
          <div className="space-y-1.5 py-2">
            <Label htmlFor="rename-label" className="text-sm text-muted-foreground">
              Name
            </Label>
            <Input
              id="rename-label"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              aria-invalid={taken}
              autoFocus
            />
            {taken ? (
              <p className="text-xs text-destructive">
                {providers.some((p) => p.kind === provider.kind && p.label === trimmed)
                  ? `Another ${kindName} provider already uses this name.`
                  : REMOVED_NAME_IN_USE}
              </p>
            ) : (
              changed && (
                <p className="text-xs text-muted-foreground">
                  Model choices that use “{provider.label}” move to “{trimmed}”.
                </p>
              )
            )}
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" size="sm" onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" size="sm" disabled={!changed || taken || choices === null}>
              Rename
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
