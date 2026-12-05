import { useEffect, useRef, useState, type ElementType } from "react";
import { ChevronRight, ExternalLink, Eye, EyeOff, Loader2, AlertTriangle } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Switch } from "@/components/ui/switch";
import { DEFAULT_DICTATION_SLOTS, useAppStore } from "@/stores/appStore";
import {
  PROVIDER_KINDS,
  describeModelListError,
  displayAddress,
  fetchModelList,
  uniqueProviderLabel,
  type AIProviderKind,
  type ModelListFailure,
  type ModelRef,
  type Provider,
} from "@/lib/ai";
import { LocalityBadge, ModelPicker } from "./ModelPicker";

/**
 * What a Connect starts from: a kind to add a provider of, or a saved
 * provider whose key or address to update.
 */
export type ConnectRequest = { kind: AIProviderKind; provider?: Provider };

const LOCAL_KINDS: ReadonlySet<AIProviderKind> = new Set(["ollama", "lmstudio", "llamacpp"]);

/** The shipped dictation slots that come with AI instructions. */
const SHIPPED_AI_SLOT_IDS: ReadonlySet<string> = new Set(
  DEFAULT_DICTATION_SLOTS.filter((s) => s.prompt !== "").map((s) => s.id),
);

type ConnectStatus =
  | { phase: "idle" }
  | { phase: "connecting" }
  | { phase: "failed"; failure: ModelListFailure; summary: string; detail?: string };

/** The model the "Use it" step offers first: the kind's pick when listed, else the first listed. */
function recommendedRef(provider: Provider): ModelRef | null {
  const models = provider.availableModels ?? [];
  const pick = PROVIDER_KINDS[provider.kind].recommendedModel;
  const model = pick && models.includes(pick) ? pick : models[0];
  return model ? { kind: provider.kind, label: provider.label, model } : null;
}

export interface ConnectFlowProps {
  request: ConnectRequest;
  /** Called after the provider is saved and, for a new one, the "Use it" step is done. */
  onDone: () => void;
  onCancel: () => void;
  /** The heading and description elements; a dialog host passes its own for labelling. */
  Title?: ElementType;
  Description?: ElementType;
}

/**
 * Connect a provider, then put it to use. Connect lists the provider's models:
 * success saves the provider (turned on) and moves to "Use it", failure shows
 * the reason inline and saves nothing. Hosts supply the chrome: Settings wraps
 * it in a dialog, onboarding renders it inline.
 */
export function ConnectFlow({
  request,
  onDone,
  onCancel,
  Title = "h3",
  Description = "p",
}: ConnectFlowProps) {
  const [connected, setConnected] = useState<Provider | null>(null);
  return connected ? (
    <UseItStep provider={connected} onDone={onDone} Title={Title} Description={Description} />
  ) : (
    <ConnectStep
      request={request}
      onConnected={(provider) => (request.provider ? onDone() : setConnected(provider))}
      onCancel={onCancel}
      Title={Title}
      Description={Description}
    />
  );
}

function ConnectStep({
  request,
  onConnected,
  onCancel,
  Title,
  Description,
}: {
  request: ConnectRequest;
  onConnected: (provider: Provider) => void;
  onCancel: () => void;
  Title: ElementType;
  Description: ElementType;
}) {
  const { kind, provider: existing } = request;
  const info = PROVIDER_KINDS[kind];
  const local = LOCAL_KINDS.has(kind);
  const providers = useAppStore((s) => s.settings.aiConfig.providers);
  const another = !existing && providers.some((p) => p.kind === kind);

  const [label, setLabel] = useState(() =>
    existing ? existing.label : uniqueProviderLabel(providers, kind, info.name),
  );
  const [apiKey, setApiKey] = useState(existing?.apiKey ?? "");
  const [baseUrl, setBaseUrl] = useState(existing?.baseUrl ?? info.defaultBaseUrl);
  const [showKey, setShowKey] = useState(false);
  const [status, setStatus] = useState<ConnectStatus>({ phase: "idle" });

  // A Connect that finishes after the host closed this step saves nothing.
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const trimmedLabel = label.trim();
  const labelTaken =
    !existing &&
    trimmedLabel !== "" &&
    uniqueProviderLabel(providers, kind, trimmedLabel) !== trimmedLabel;
  const canConnect =
    status.phase !== "connecting" &&
    trimmedLabel !== "" &&
    !labelTaken &&
    baseUrl.trim() !== "" &&
    (!info.needsKey || apiKey.trim() !== "");

  async function connect() {
    setStatus({ phase: "connecting" });
    let models: string[];
    try {
      models = await fetchModelList(baseUrl, apiKey);
    } catch (e) {
      if (mounted.current) {
        setStatus({ phase: "failed", ...describeModelListError(e, kind, baseUrl) });
      }
      return;
    }
    if (!mounted.current) return;
    const { settings, updateSettings } = useAppStore.getState();
    const config = settings.aiConfig;
    const saved: Provider = {
      id: existing?.id ?? crypto.randomUUID(),
      kind,
      label: existing?.label ?? trimmedLabel,
      baseUrl: baseUrl.trim(),
      apiKey: apiKey.trim(),
      enabled: existing?.enabled ?? true,
      availableModels: models,
      fetchedAt: new Date().toISOString(),
    };
    updateSettings({
      aiConfig: {
        ...config,
        providers: existing
          ? config.providers.map((p) => (p.id === existing.id ? saved : p))
          : [...config.providers, saved],
      },
    });
    onConnected(saved);
  }

  // Connect on a local server asks for nothing, so opening it is the probe.
  const probed = useRef(false);
  useEffect(() => {
    if (!local || existing || probed.current) return;
    probed.current = true;
    void connect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const noun = local || kind === "custom" ? "server" : "account";
  const title = existing
    ? `Update ${existing.label}`
    : another
      ? `Add another ${info.name} ${noun}`
      : `Connect ${info.name}`;
  const description = info.needsKey
    ? "Paste an API key. YapStack checks it by listing your models."
    : local
      ? `YapStack looks for ${info.name} at ${displayAddress(baseUrl)}.`
      : "Enter the address of a server that speaks the OpenAI API.";

  const keyField = (
    <div className="space-y-1.5">
      <Label htmlFor="connect-key" className="text-xs text-muted-foreground">
        API key{!info.needsKey && <span className="text-muted-foreground/70"> (optional)</span>}
      </Label>
      <div className="relative">
        <Input
          id="connect-key"
          type={showKey ? "text" : "password"}
          value={apiKey}
          onChange={(e) => setApiKey(e.target.value)}
          placeholder={info.needsKey ? "sk-…" : "Leave blank if the server needs none"}
          className="h-8 pr-8 text-xs"
          autoFocus={info.needsKey}
          autoComplete="off"
          spellCheck={false}
        />
        <button
          type="button"
          aria-label={showKey ? "Hide key" : "Show key"}
          className="absolute right-2 top-1/2 -translate-y-1/2 text-muted-foreground transition-colors hover:text-foreground"
          onClick={() => setShowKey((s) => !s)}
        >
          {showKey ? <EyeOff className="size-3.5" /> : <Eye className="size-3.5" />}
        </button>
      </div>
      {info.keyUrl && (
        <Button variant="link" size="inline" asChild>
          <a href={info.keyUrl} target="_blank" rel="noopener noreferrer">
            Get a key
            <ExternalLink />
          </a>
        </Button>
      )}
    </div>
  );

  const addressField = (
    <div className="space-y-1.5">
      <Label htmlFor="connect-address" className="text-xs text-muted-foreground">
        Address
      </Label>
      <Input
        id="connect-address"
        value={baseUrl}
        onChange={(e) => setBaseUrl(e.target.value)}
        placeholder="http://127.0.0.1:8000/v1"
        className="h-8 text-xs"
        autoFocus={kind === "custom" && !existing}
        spellCheck={false}
      />
    </div>
  );

  return (
    <form
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        if (canConnect) void connect();
      }}
    >
      <div className="space-y-1">
        <Title className="text-sm font-semibold">{title}</Title>
        <Description className="text-xs text-muted-foreground">{description}</Description>
        {baseUrl.trim() !== "" && (
          <LocalityBadge provider={{ baseUrl, label: trimmedLabel || info.name }} />
        )}
      </div>

      {another && (
        <div className="space-y-1.5">
          <Label htmlFor="connect-label" className="text-xs text-muted-foreground">
            Account name
          </Label>
          <Input
            id="connect-label"
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            placeholder={`${info.name} (work)`}
            className="h-8 text-xs"
            aria-invalid={labelTaken}
          />
          {labelTaken && (
            <p className="text-[11px] text-destructive">
              Another {info.name} {noun} already uses this name.
            </p>
          )}
        </div>
      )}

      {info.needsKey && keyField}
      {kind === "custom" && (
        <>
          {addressField}
          {keyField}
        </>
      )}
      {kind !== "custom" && (
        <Collapsible defaultOpen={!!existing && local}>
          <CollapsibleTrigger className="group flex items-center gap-1 text-[11px] text-muted-foreground transition-colors hover:text-foreground">
            <ChevronRight className="size-3 transition-transform group-data-[state=open]:rotate-90" />
            Advanced
          </CollapsibleTrigger>
          <CollapsibleContent className="space-y-3 pt-3">
            {addressField}
            {!info.needsKey && keyField}
          </CollapsibleContent>
        </Collapsible>
      )}

      {status.phase === "failed" && (
        <div
          role="alert"
          className="flex gap-2 rounded-md border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs text-destructive"
        >
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
          <div className="min-w-0 space-y-1">
            <p>{status.summary}</p>
            {status.detail && (
              <details className="text-[11px] text-muted-foreground">
                <summary className="cursor-default">Details</summary>
                <p className="break-words pt-1">{status.detail}</p>
              </details>
            )}
          </div>
        </div>
      )}

      <div className="flex justify-end gap-2">
        <Button type="button" variant="outline" size="sm" onClick={onCancel}>
          Cancel
        </Button>
        <Button type="submit" size="sm" disabled={!canConnect}>
          {status.phase === "connecting" && <Loader2 className="size-3 animate-spin" />}
          {status.phase === "connecting"
            ? "Connecting…"
            : status.phase === "failed"
              ? "Try again"
              : "Connect"}
        </Button>
      </div>
    </form>
  );
}

function UseItStep({
  provider,
  onDone,
  Title,
  Description,
}: {
  provider: Provider;
  onDone: () => void;
  Title: ElementType;
  Description: ElementType;
}) {
  const currentDefault = useAppStore((s) => s.settings.aiConfig.defaultModel);
  const dictationFollowsDefault = useAppStore(
    (s) => s.settings.aiConfig.usageDefaults.dictation === "inherit",
  );
  const slots = useAppStore((s) => s.settings.dictation.slots);
  const [defaultModel, setDefaultModel] = useState<ModelRef | null>(
    () => currentDefault ?? recommendedRef(provider),
  );
  const [useForDictation, setUseForDictation] = useState(false);
  const count = provider.availableModels?.length ?? 0;

  // Shipped slots that come with instructions and still have AI off. Ticking
  // the switch is the consent to send their dictated text to a model.
  const offerSlots = slots.filter((s) => SHIPPED_AI_SLOT_IDS.has(s.id) && s.model === "off");
  const offerDictation = dictationFollowsDefault && defaultModel !== null && offerSlots.length > 0;

  function done() {
    const { settings, updateSettings } = useAppStore.getState();
    const followIds = new Set(offerDictation && useForDictation ? offerSlots.map((s) => s.id) : []);
    updateSettings({
      ...(defaultModel && { aiConfig: { ...settings.aiConfig, defaultModel } }),
      ...(followIds.size > 0 && {
        dictation: {
          ...settings.dictation,
          slots: settings.dictation.slots.map((s) =>
            followIds.has(s.id) ? { ...s, model: "inherit" as const } : s,
          ),
        },
      }),
    });
    onDone();
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="space-y-1">
        <Title className="text-sm font-semibold">Use {provider.label}</Title>
        <Description className="text-xs text-muted-foreground">
          {count > 0
            ? `${provider.label} is connected and lists ${count} model${count === 1 ? "" : "s"}.`
            : `${provider.label} is connected but lists no models. Type a model id in the picker.`}
        </Description>
      </div>
      <div className="space-y-1.5">
        <Label className="text-xs text-muted-foreground">Default model</Label>
        <ModelPicker
          ariaLabel="Default model"
          variant="field"
          modes="none"
          value={defaultModel}
          onChange={setDefaultModel}
        />
        <p className="text-[11px] text-muted-foreground">
          Chat and every AI feature use this model unless you pick another.
        </p>
      </div>
      {offerDictation && (
        <label className="flex items-start gap-3 rounded-md border border-border px-3 py-2.5">
          <span className="min-w-0 flex-1 space-y-0.5">
            <span className="block text-xs font-medium">
              Use this model for dictation AI rewrite ({offerSlots.map((s) => s.name).join(", ")})
            </span>
            <span className="block text-[11px] text-muted-foreground">
              Those slots send what you dictate to this model before pasting it.
            </span>
          </span>
          <Switch checked={useForDictation} onCheckedChange={setUseForDictation} />
        </label>
      )}
      <div className="flex justify-end">
        <Button size="sm" onClick={done}>
          Done
        </Button>
      </div>
    </div>
  );
}
