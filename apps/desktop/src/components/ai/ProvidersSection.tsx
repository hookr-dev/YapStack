import { useEffect, useState } from "react";
import { toast } from "sonner";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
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
  AlertTriangle,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  Server,
  Trash2,
} from "lucide-react";
import { PROVIDER_KIND_NAMES, type Provider } from "@/lib/ai";
import { choiceUsesProvider, moveChoice } from "@/lib/ai-config";
import { moveChatContextModelRefs } from "@/lib/db";
import { ProviderEditorDialog } from "./ProviderEditorDialog";
import { LocalityBadge } from "./ModelPicker";
import { PROVIDER_KIND_ICONS } from "./providerKindIcons";
import { useRefreshProviderModels } from "@/hooks/useRefreshProviderModels";

interface EditState {
  open: boolean;
  mode: "create" | "edit";
  initial?: Provider;
}

interface DeleteState {
  provider: Provider;
  /** Choices on this device that will read Unavailable once it's gone. */
  affected: string[];
}

const USAGE_LABELS = {
  actions: "AI actions & summaries",
  dictation: "Dictation AI rewrite",
  insights: "Live insights",
} as const;

export function ProvidersSection({
  autoOpenEditor = false,
  onAutoOpenConsumed,
}: {
  autoOpenEditor?: boolean;
  onAutoOpenConsumed?: () => void;
} = {}) {
  const aiConfig = useAppStore((s) => s.settings.aiConfig);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const { refresh, refreshingId } = useRefreshProviderModels();

  const [editState, setEditState] = useState<EditState>({
    open: false,
    mode: "create",
  });
  const [deleteState, setDeleteState] = useState<DeleteState | null>(null);

  useEffect(() => {
    if (autoOpenEditor) {
      setEditState({ open: true, mode: "create" });
      onAutoOpenConsumed?.();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const providers = aiConfig.providers;
  const hasProviders = providers.length > 0;

  const handleCreate = () => {
    setEditState({ open: true, mode: "create" });
  };

  const handleEdit = (p: Provider) => {
    setEditState({ open: true, mode: "edit", initial: p });
  };

  // Saving a renamed provider moves this device's choices with it, in the same
  // step. That is the only path that rewrites a stored choice.
  const handleSubmit = (next: Provider) => {
    const { settings } = useAppStore.getState();
    const config = settings.aiConfig;
    const previous = config.providers.find((p) => p.id === next.id);
    const nextProviders = previous
      ? config.providers.map((p) => (p.id === next.id ? next : p))
      : [...config.providers, next];
    if (!previous || (previous.kind === next.kind && previous.label === next.label)) {
      updateSettings({ aiConfig: { ...config, providers: nextProviders } });
      return;
    }
    const move = <T extends Parameters<typeof moveChoice>[0]>(c: T) => moveChoice(c, previous, next);
    updateSettings({
      aiConfig: {
        providers: nextProviders,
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
    moveChatContextModelRefs(previous, next).catch((e: unknown) => {
      toast.error(
        `Couldn't move chat model choices to "${next.label}": ${e instanceof Error ? e.message : String(e)}`,
      );
    });
  };

  const handleRequestDelete = (provider: Provider) => {
    const { settings } = useAppStore.getState();
    const affected: string[] = [];
    if (choiceUsesProvider(aiConfig.defaultModel, provider)) affected.push("Default model");
    for (const usage of ["actions", "dictation", "insights"] as const) {
      if (choiceUsesProvider(aiConfig.usageDefaults[usage], provider)) {
        affected.push(USAGE_LABELS[usage]);
      }
    }
    for (const s of settings.dictation.slots) {
      if (choiceUsesProvider(s.model, provider)) affected.push(`Dictation slot “${s.name}”`);
    }
    for (const s of settings.insights.slots) {
      if (choiceUsesProvider(s.model, provider)) affected.push(`Insight “${s.name}”`);
    }
    setDeleteState({ provider, affected });
  };

  // Removing a provider strips its key and catalogue and nothing else. Every
  // choice that names it stays stored and reads Unavailable: re-pointing it
  // would send that content to a provider the user didn't pick.
  const handleConfirmDelete = () => {
    if (!deleteState) return;
    const config = useAppStore.getState().settings.aiConfig;
    updateSettings({
      aiConfig: {
        ...config,
        providers: config.providers.filter((p) => p.id !== deleteState.provider.id),
      },
    });
    setDeleteState(null);
  };

  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between gap-3">
        <div>
          <h4 className="text-[11px] font-medium uppercase text-muted-foreground">
            Providers
          </h4>
          <p className="text-[11px] text-muted-foreground/70">
            The AI services and local servers YapStack can use.
          </p>
        </div>
        {hasProviders && (
          <Button
            size="sm"
            variant="outline"
            onClick={handleCreate}
            className="shrink-0 text-xs"
          >
            <Plus className="mr-1 h-3 w-3" />
            Add provider
          </Button>
        )}
      </div>

      {hasProviders ? (
        <div className="divide-y divide-border rounded-md border border-border bg-card">
          {providers.map((p) => (
            <ProviderRow
              key={p.id}
              provider={p}
              refreshing={refreshingId === p.id}
              onRefresh={() => refresh(p.id)}
              onEdit={() => handleEdit(p)}
              onDelete={() => handleRequestDelete(p)}
            />
          ))}
        </div>
      ) : (
        <EmptyState onAdd={handleCreate} />
      )}

      <ProviderEditorDialog
        open={editState.open}
        onOpenChange={(open) => setEditState((s) => ({ ...s, open }))}
        mode={editState.mode}
        initial={editState.initial}
        providers={providers}
        onSubmit={handleSubmit}
      />

      {deleteState && (
        <AlertDialog
          open
          onOpenChange={(open) => {
            if (!open) setDeleteState(null);
          }}
        >
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>
                Remove &ldquo;{deleteState.provider.label}&rdquo;?
              </AlertDialogTitle>
              <AlertDialogDescription asChild>
                <div className="space-y-2 text-xs">
                  <p>Its API key and model list are deleted from this computer.</p>
                  {deleteState.affected.length > 0 && (
                    <>
                      <p>
                        These keep their model choice and show as Unavailable until you
                        pick another model:
                      </p>
                      <ul className="list-disc pl-5 text-muted-foreground">
                        {deleteState.affected.map((name) => (
                          <li key={name}>{name}</li>
                        ))}
                      </ul>
                    </>
                  )}
                  <p className="text-muted-foreground">
                    Chats that picked one of its models show it as Unavailable too.
                  </p>
                </div>
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="bg-destructive text-white hover:bg-destructive/90"
                onClick={handleConfirmDelete}
              >
                Remove provider
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      )}
    </div>
  );
}

function ProviderRow({
  provider,
  refreshing,
  onRefresh,
  onEdit,
  onDelete,
}: {
  provider: Provider;
  refreshing: boolean;
  onRefresh: () => void;
  onEdit: () => void;
  onDelete: () => void;
}) {
  const Icon = PROVIDER_KIND_ICONS[provider.kind];

  return (
    <div className="flex items-center gap-2.5 px-3 py-2">
      <Icon className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5">
          <span className="truncate text-xs font-medium">{provider.label}</span>
          <Badge variant="secondary" className="px-1.5 py-0 text-[11px]">
            {PROVIDER_KIND_NAMES[provider.kind]}
          </Badge>
        </div>
        <div className="mt-0.5 flex min-w-0 items-center gap-1 text-[11px] text-muted-foreground">
          <LocalityBadge provider={provider} />
          <span className="shrink-0 text-muted-foreground/50">·</span>
          <StatusInline provider={provider} refreshing={refreshing} />
        </div>
      </div>
      <Button
        variant="ghost"
        size="icon-sm"
        className="text-muted-foreground hover:text-foreground"
        onClick={onRefresh}
        disabled={refreshing}
        aria-label={`Refresh models for ${provider.label}`}
        title="Refresh models"
      >
        {refreshing ? (
          <Loader2 className="h-3 w-3 animate-spin" />
        ) : (
          <RefreshCw className="h-3 w-3" />
        )}
      </Button>
      <Button
        variant="ghost"
        size="icon-sm"
        className="text-muted-foreground hover:text-foreground"
        onClick={onEdit}
        aria-label={`Edit ${provider.label}`}
      >
        <Pencil className="h-3 w-3" />
      </Button>
      <Button
        variant="ghost"
        size="icon-sm"
        className="text-muted-foreground hover:text-destructive"
        onClick={onDelete}
        aria-label={`Remove ${provider.label}`}
      >
        <Trash2 className="h-3 w-3" />
      </Button>
    </div>
  );
}

function StatusInline({
  provider,
  refreshing,
}: {
  provider: Provider;
  refreshing: boolean;
}) {
  if (refreshing) {
    return (
      <span className="flex shrink-0 items-center gap-1">
        <Loader2 className="h-3 w-3 animate-spin" />
        Checking…
      </span>
    );
  }
  if (provider.fetchError) {
    return (
      <span
        className="flex shrink-0 items-center gap-1 text-destructive"
        title={provider.fetchError}
      >
        <AlertTriangle className="h-3 w-3" />
        Couldn&rsquo;t list models
      </span>
    );
  }
  const count = provider.availableModels?.length;
  if (count === undefined) {
    return <span className="shrink-0">Not checked yet</span>;
  }
  return (
    <span className="shrink-0">
      {count} model{count === 1 ? "" : "s"}
    </span>
  );
}

function EmptyState({ onAdd }: { onAdd: () => void }) {
  return (
    <div className="rounded-md border border-dashed border-border px-6 py-5 text-center">
      <div className="mx-auto mb-2 flex h-7 w-7 items-center justify-center rounded-full bg-muted">
        <Server className="h-3 w-3 text-muted-foreground" />
      </div>
      <p className="mx-auto max-w-xs text-[11px] leading-relaxed text-muted-foreground">
        Connect OpenAI, OpenRouter, or a server on this computer to use AI
        features like dictation rewrite and chat.
      </p>
      <Button size="sm" onClick={onAdd} className="mt-3 text-xs">
        <Plus className="mr-1 h-3 w-3" />
        Add provider
      </Button>
    </div>
  );
}
