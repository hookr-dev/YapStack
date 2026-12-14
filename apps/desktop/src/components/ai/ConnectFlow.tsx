import { useEffect, useRef, useState, type ElementType } from "react";
import { ChevronRight, ExternalLink, Eye, EyeOff, Loader2, AlertTriangle } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Switch } from "@/components/ui/switch";
import { DEFAULT_DICTATION_SLOTS, useAppStore } from "@/stores/appStore";
import { reservedLabels, resolveModel } from "@/lib/ai-config";
import {
  UP_FRONT_GROUPS,
  catalogueFor,
  defaultModelFor,
  modelDisplayName,
} from "@/lib/model-catalogue";
import {
  PROVIDER_KINDS,
  kindForKey,
  describeModelListError,
  displayAddress,
  fetchModelList,
  uniqueProviderLabel,
  type AIConfig,
  type AIProviderKind,
  type ModelRef,
  type Provider,
} from "@/lib/ai";
import { LocalityBadge, ModelPicker } from "./ModelPicker";
import { TestedChoice } from "./TestedChoice";
import { USAGE_ROWS } from "./useModelTest";
import { REMOVED_NAME_IN_USE, useStoredChoices } from "./useStoredChoices";
import { ProviderMark } from "./ProviderMark";

/**
 * What a Connect starts from: a kind to add a provider of (with a key the
 * user already pasted, when Connect switched kinds for it), or a saved
 * provider whose key or address to update.
 */
export type ConnectRequest = { kind: AIProviderKind; provider?: Provider; apiKey?: string };

/** The shipped dictation slots that come with AI instructions. */
const SHIPPED_AI_SLOT_IDS: ReadonlySet<string> = new Set(
  DEFAULT_DICTATION_SLOTS.filter((s) => s.prompt !== "").map((s) => s.id),
);

type ConnectStatus =
  | { phase: "idle" }
  | { phase: "connecting" }
  | { phase: "failed"; summary: string; detail?: string };

/** "an" before a vowel sound in a provider's name, else "a". */
function article(name: string): string {
  return /^[aeiou]/i.test(name) ? "an" : "a";
}

/** The model the "Use it" step offers first: the catalogue's default for the kind when listed. */
function recommendedRef(provider: Provider): ModelRef | null {
  const model = defaultModelFor(catalogueFor(provider));
  return model ? { kind: provider.kind, label: provider.label, model } : null;
}

/** What Connect found, in the words the "Use it" step leads with. */
function describeCatalogue(provider: Provider): string {
  const { models } = catalogueFor(provider);
  if (models.length === 0) {
    return `${provider.label} is connected but lists no models it can use for text. Type a model id in the picker.`;
  }
  const recommended = models.filter((m) => m.group === "recommended").length;
  const rest = models.filter((m) => !UP_FRONT_GROUPS.has(m.group)).length;
  if (recommended === 0) {
    return `${provider.label} is connected and lists ${models.length} model${models.length === 1 ? "" : "s"}.`;
  }
  return `${provider.label} is connected. ${recommended} recommended model${recommended === 1 ? "" : "s"}${
    rest > 0 ? `, and ${rest} more you can search` : ""
  }.`;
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
  const [current, setCurrent] = useState(request);
  return connected ? (
    <UseItStep provider={connected} onDone={onDone} Title={Title} Description={Description} />
  ) : (
    <ConnectStep
      key={current.kind}
      request={current}
      onSwitchKind={(kind, apiKey) => setCurrent({ kind, apiKey })}
      onConnected={(provider) => (current.provider ? onDone() : setConnected(provider))}
      onCancel={onCancel}
      Title={Title}
      Description={Description}
    />
  );
}

function ConnectStep({
  request,
  onSwitchKind,
  onConnected,
  onCancel,
  Title,
  Description,
}: {
  request: ConnectRequest;
  onSwitchKind: (kind: AIProviderKind, apiKey: string) => void;
  onConnected: (provider: Provider) => void;
  onCancel: () => void;
  Title: ElementType;
  Description: ElementType;
}) {
  const { kind, provider: existing } = request;
  const info = PROVIDER_KINDS[kind];
  const local = info.group === "local";
  const aiConfig = useAppStore((s) => s.settings.aiConfig);
  const { providers } = aiConfig;
  const another = !existing && providers.some((p) => p.kind === kind);
  const choices = useStoredChoices();

  const [typedLabel, setTypedLabel] = useState<string | null>(existing?.label ?? null);
  const [apiKey, setApiKey] = useState(existing?.apiKey ?? request.apiKey ?? "");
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

  const reserved = reservedLabels(aiConfig, choices ?? [], kind, baseUrl);
  const label = typedLabel ?? uniqueProviderLabel(providers, kind, info.name, undefined, reserved);
  const trimmedLabel = label.trim();
  const labelTaken =
    !existing &&
    trimmedLabel !== "" &&
    uniqueProviderLabel(providers, kind, trimmedLabel, undefined, reserved) !== trimmedLabel;
  const canConnect =
    choices !== null &&
    status.phase !== "connecting" &&
    trimmedLabel !== "" &&
    !labelTaken &&
    baseUrl.trim() !== "" &&
    (!info.needsKey || apiKey.trim() !== "");

  async function connect() {
    setStatus({ phase: "connecting" });
    let models: string[];
    try {
      models = await fetchModelList(kind, baseUrl, apiKey);
    } catch (e) {
      if (mounted.current) {
        setStatus({ phase: "failed", ...describeModelListError(e, kind, baseUrl) });
      }
      return;
    }
    if (!mounted.current) return;
    const { settings, updateSettings } = useAppStore.getState();
    const config = settings.aiConfig;
    // An update keeps the provider's hidden and hand-added models.
    const saved: Provider = {
      ...existing,
      id: existing?.id ?? crypto.randomUUID(),
      kind,
      label: existing?.label ?? trimmedLabel,
      baseUrl: baseUrl.trim(),
      apiKey: apiKey.trim(),
      enabled: existing?.enabled ?? true,
      availableModels: models,
      fetchedAt: new Date().toISOString(),
      fetchError: undefined,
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
    if (!local || existing || !choices || probed.current) return;
    probed.current = true;
    void connect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [choices]);

  const noun = local || kind === "custom" ? "server" : "account";
  const title = existing
    ? `Update ${existing.label}`
    : another
      ? `Add another ${info.name} ${noun}`
      : `Connect ${info.name}`;
  // A key that plainly belongs to another cloud provider: its prefix is longer
  // than this kind's, so a bare "sk-" key (OpenAI, DeepSeek and others) never
  // counts. Connect says so and offers to switch; it never sends the key
  // somewhere the user didn't pick.
  const keyKind = kindForKey(apiKey);
  const otherKind =
    !existing &&
    info.group === "cloud" &&
    keyKind &&
    keyKind !== kind &&
    (PROVIDER_KINDS[keyKind].keyPrefix?.length ?? 0) > (info.keyPrefix?.length ?? 0)
      ? keyKind
      : undefined;

  const description = info.needsKey
    ? `Paste an API key from ${info.name}.`
    : local
      ? `YapStack looks for ${info.name} at ${displayAddress(baseUrl)}.`
      : "Enter the address of a server that speaks the OpenAI API.";

  const keyField = (
    <div className="space-y-1.5">
      <div className="flex items-baseline justify-between gap-2">
        <Label htmlFor="connect-key" className="text-sm text-muted-foreground">
          API key{!info.needsKey && <span className="text-muted-foreground/70"> (optional)</span>}
        </Label>
        {info.keyUrl && (
          <Button variant="link" size="inline" className="text-xs" asChild>
            <a href={info.keyUrl} target="_blank" rel="noopener noreferrer">
              Get a key from {info.name}
              <ExternalLink />
            </a>
          </Button>
        )}
      </div>
      <div className="relative">
        <Input
          density="compact"
          id="connect-key"
          type={showKey ? "text" : "password"}
          value={apiKey}
          onChange={(e) => setApiKey(e.target.value)}
          placeholder={info.keyPrefix ? `${info.keyPrefix}…` : "Leave blank if the server needs none"}
          className="pr-8"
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
      {otherKind && (
        <p role="status" className="flex flex-wrap items-baseline gap-x-1.5 text-xs text-muted-foreground">
          This looks like {article(PROVIDER_KINDS[otherKind].name)} {PROVIDER_KINDS[otherKind].name} key.
          <Button
            type="button"
            variant="link"
            size="inline"
            className="text-xs"
            onClick={() => onSwitchKind(otherKind, apiKey)}
          >
            Connect {PROVIDER_KINDS[otherKind].name} instead
          </Button>
        </p>
      )}
    </div>
  );

  const addressField = (
    <div className="space-y-1.5">
      <Label htmlFor="connect-address" className="text-sm text-muted-foreground">
        Address
      </Label>
      <Input
        density="compact"
        id="connect-address"
        value={baseUrl}
        onChange={(e) => setBaseUrl(e.target.value)}
        placeholder="http://127.0.0.1:8000/v1"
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
        <Title className="flex items-center gap-2 text-sm font-semibold">
          <ProviderMark kind={kind} label={existing?.label} className="size-4" />
          {title}
        </Title>
        <Description className="text-sm text-muted-foreground">{description}</Description>
        {baseUrl.trim() !== "" && (
          <LocalityBadge provider={{ baseUrl, label: trimmedLabel || info.name }} />
        )}
      </div>

      {another && (
        <div className="space-y-1.5">
          <Label htmlFor="connect-label" className="text-sm text-muted-foreground">
            Account name
          </Label>
          <Input
            density="compact"
            id="connect-label"
            value={label}
            onChange={(e) => setTypedLabel(e.target.value)}
            placeholder={`${info.name} (work)`}
            aria-invalid={labelTaken}
          />
          {labelTaken && (
            <p className="text-xs text-destructive">
              {providers.some((p) => p.kind === kind && p.label === trimmedLabel)
                ? `Another ${info.name} ${noun} already uses this name.`
                : REMOVED_NAME_IN_USE}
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
          <CollapsibleTrigger className="group flex items-center gap-1 text-xs text-muted-foreground transition-colors hover:text-foreground">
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
          className="flex gap-2 rounded-md border border-destructive/30 bg-destructive/5 px-3 py-2 text-sm text-destructive"
        >
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
          <div className="min-w-0 space-y-1">
            <p>{status.summary}</p>
            {status.detail && (
              <details className="text-xs text-muted-foreground">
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
  const aiConfig = useAppStore((s) => s.settings.aiConfig);
  const slots = useAppStore((s) => s.settings.dictation.slots);
  const [defaultModel, setDefaultModel] = useState<ModelRef | null>(
    () => aiConfig.defaultModel ?? recommendedRef(provider),
  );
  const [usageDefaults, setUsageDefaults] = useState(aiConfig.usageDefaults);
  const [useForDictation, setUseForDictation] = useState(false);

  // Test what each feature would run with the choices on screen, saved or not.
  const draft: AIConfig = { ...aiConfig, defaultModel, usageDefaults };

  // Shipped slots that come with instructions and still have AI off. Ticking
  // the switch is the consent to send their dictated text to a model.
  const offerSlots = slots.filter((s) => SHIPPED_AI_SLOT_IDS.has(s.id) && s.model === "off");
  const dictationModel = resolveModel(draft, { usage: "dictation", choice: "inherit" });
  const offerDictation = offerSlots.length > 0 && dictationModel.status === "ready";

  function done() {
    const { settings, updateSettings } = useAppStore.getState();
    const followIds = new Set(offerDictation && useForDictation ? offerSlots.map((s) => s.id) : []);
    updateSettings({
      aiConfig: {
        ...settings.aiConfig,
        ...(defaultModel && { defaultModel }),
        usageDefaults,
      },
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
        <Title className="flex items-center gap-2 text-sm font-semibold">
          <ProviderMark kind={provider.kind} label={provider.label} className="size-4" />
          Use {provider.label}
        </Title>
        <Description className="text-sm text-muted-foreground">{describeCatalogue(provider)}</Description>
      </div>
      <div className="space-y-1.5">
        <Label className="text-sm text-muted-foreground">Default model</Label>
        <TestedChoice label="Default model" config={draft} request={{ usage: "chat", override: null }}>
          <ModelPicker
            ariaLabel="Default model"
            variant="field"
            modes="none"
            value={defaultModel}
            onChange={setDefaultModel}
          />
        </TestedChoice>
        <p className="text-xs text-muted-foreground">
          Chat and every AI feature use this model.
        </p>
      </div>
      <div className="space-y-1.5">
        <Label className="text-sm text-muted-foreground">Each feature</Label>
        <div className="divide-y divide-border rounded-md border border-border">
          {USAGE_ROWS.map(({ usage, label, request }) => (
            <div key={usage} className="px-3 py-2">
              <TestedChoice label={label} config={draft} request={request} title={label}>
                <ModelPicker
                  ariaLabel={label}
                  variant="field"
                  modes="inherit"
                  value={usageDefaults[usage]}
                  inheritTarget={defaultModel}
                  onChange={(next) => setUsageDefaults((u) => ({ ...u, [usage]: next }))}
                />
              </TestedChoice>
            </div>
          ))}
        </div>
      </div>
      {offerDictation && (
        <label className="flex items-start gap-3 rounded-md border border-border px-3 py-2.5">
          <span className="min-w-0 flex-1 space-y-0.5">
            <span className="block text-sm font-medium">
              Turn on AI rewrite for {offerSlots.map((s) => s.name).join(" and ")}
            </span>
            <span className="block text-xs text-muted-foreground">
              {offerSlots.length === 1 ? "That slot sends" : "Those slots send"} what you dictate to{" "}
              {dictationModel.status === "ready" ? modelDisplayName(dictationModel.provider.kind, dictationModel.model) : "this model"}{" "}
              before pasting it.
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
