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
import { SettingRow, SettingsSection } from "@/components/settings/SettingRow";
import type { ConnectRequest } from "./ConnectFlow";
import { LocalityBadge } from "./ModelPicker";

/** Order of the Connect rows: local servers, then cloud, then custom. */
const KIND_ORDER: AIProviderKind[] = ["ollama", "lmstudio", "llamacpp", "openai", "openrouter", "custom"];

const USAGE_LABELS = {
  actions: "AI actions & summaries",
  dictation: "Dictation AI rewrite",
  insights: "Live insights",
} as const;

/**
 * Configured providers, those that are on first, then those that are off in
 * `KIND_ORDER`; and each kind in `KIND_ORDER` that has none, to connect.
 */
function listRows(providers: Provider[]): { configured: Provider[]; unconnected: AIProviderKind[] } {
  return {
    configured: [
      ...providers.filter((p) => p.enabled),
      ...KIND_ORDER.flatMap((kind) => providers.filter((p) => p.kind === kind && !p.enabled)),
    ],
    unconnected: KIND_ORDER.filter((kind) => !providers.some((p) => p.kind === kind)),
  };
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
      providers: config.providers.map((p) => (p.id === provider.id ? next : p)),
      defaultModel: move(config.defaultModel),
      usageDefaults: {
        actions: move(config.usageDefaults.actions),
        dictation: move(config.usageDefaults.dictation),
        insights: move(config.usageDefaults.insights),
      },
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
 * The Providers list: one row per configured provider, then a Connect row per
 * kind with none. Connecting is the host's job (`onConnect`), so Settings can
 * open a dialog and onboarding can show the flow inline.
 */
export function ProvidersList({ onConnect }: { onConnect: (request: ConnectRequest) => void }) {
  const providers = useAppStore((s) => s.settings.aiConfig.providers);
  const { check, checkingId } = useProviderCheck();
  const [renaming, setRenaming] = useState<Provider | null>(null);
  const [removing, setRemoving] = useState<{ provider: Provider; affected: string[] } | null>(null);

  const { configured, unconnected } = listRows(providers);

  return (
    <>
      {configured.length > 0 && (
        <ul>
          {configured.map((provider) => (
            <ProviderRow
              key={provider.id}
              provider={provider}
              checking={checkingId === provider.id}
              onToggle={(enabled) => updateProvider(provider.id, { enabled })}
              onTest={() => void check(provider.id)}
              onRename={() => setRenaming(provider)}
              onUpdate={() => onConnect({ kind: provider.kind, provider })}
              onAddAnother={() => onConnect({ kind: provider.kind })}
              onRemove={() => setRemoving({ provider, affected: choicesUsing(provider) })}
            />
          ))}
        </ul>
      )}
      {unconnected.length > 0 && (
        <SettingsSection title="Connect a provider">
          <ul>
            {unconnected.map((kind) => (
              <KindRow key={kind} kind={kind} onConnect={() => onConnect({ kind })} />
            ))}
          </ul>
        </SettingsSection>
      )}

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
  return (
    <li>
      <SettingRow
        label={info.name}
        description={
          kind === "custom" ? (
            "Any server that speaks the OpenAI API"
          ) : (
            <LocalityBadge provider={{ baseUrl: info.defaultBaseUrl, label: info.name }} />
          )
        }
        control={
          <Button
            size="compact"
            variant="secondary"
            onClick={onConnect}
            aria-label={`Connect ${info.name}`}
          >
            Connect
          </Button>
        }
      />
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
  const count = provider.availableModels?.length;
  if (count === undefined) return <span>Not checked yet</span>;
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
  onRename,
  onUpdate,
  onAddAnother,
  onRemove,
}: {
  provider: Provider;
  checking: boolean;
  onToggle: (enabled: boolean) => void;
  onTest: () => void;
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
          <span className="flex min-w-0 items-baseline gap-1.5">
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
