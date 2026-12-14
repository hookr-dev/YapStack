/**
 * AIConfig migrations and the model resolver.
 *
 * Pure functions only — no I/O, no Zustand, no Tauri. The migrations are
 * called from the persist `migrate` block in stores/appStore.ts; every AI
 * feature calls `resolveModel` to pick its provider and model.
 */
import {
  PROVIDER_KINDS,
  isDefaultAddress,
  isKnownKind,
  findProvider,
  sameModelRef,
  uniqueProviderLabel,
  type AIConfig,
  type AIProviderKind,
  type ModelChoice,
  type ModelRef,
  type Provider,
  type SlotModelChoice,
} from "./ai";

/**
 * Legacy AI settings shape — used only by the v25 migration to read the
 * pre-refactor `state.settings.ai` value. The default baseUrl is inlined to
 * support the "custom configured if baseUrl differs from default" heuristic
 * in isProviderConfigured.
 */
type LegacyAIProvider = "openai" | "openrouter" | "custom";

interface LegacyAIProviderConfig {
  apiKey: string;
  model: string;
  baseUrl: string;
  fetchedModels?: string[];
}

export interface LegacyAISettings {
  activeProvider: LegacyAIProvider;
  providers: Record<LegacyAIProvider, LegacyAIProviderConfig>;
}

const LEGACY_CUSTOM_DEFAULT_BASE_URL = "http://127.0.0.1:8080/v1";

/** Pre-v25 DictationSlot shape (`aiEnabled: boolean`, no `profileId`). */
export interface LegacyDictationSlot {
  id: string;
  name: string;
  enabled: boolean;
  aiEnabled: boolean;
  prompt: string;
  outputAction: string;
  defaultBinding?: string;
}

/** v25–v34 Connection: an endpoint and a key. Became `Provider` at v35. */
export interface ProfileEraConnection {
  id: string;
  name: string;
  kind: AIProviderKind;
  baseUrl: string;
  apiKey: string;
  availableModels?: string[];
  fetchedAt?: string;
  fetchError?: string;
}

/** v25–v34 Profile: a named Connection plus a model id. Became `ModelRef` at v35. */
export interface ProfileEraProfile {
  id: string;
  name: string;
  connectionId: string;
  model: string;
}

/** The v25–v34 persisted `aiConfig`. */
export interface ProfileEraAIConfig {
  connections: ProfileEraConnection[];
  profiles: ProfileEraProfile[];
  assignments: { chatProfileId: string | null; aiActionsProfileId: string | null };
}

export const EMPTY_PROFILE_ERA_AI_CONFIG: ProfileEraAIConfig = {
  connections: [],
  profiles: [],
  assignments: { chatProfileId: null, aiActionsProfileId: null },
};

function isProviderConfigured(
  kind: LegacyAIProvider,
  cfg: LegacyAIProviderConfig,
): boolean {
  if (kind === "custom") {
    // Custom is considered configured if either the apiKey is set OR the
    // user has changed baseUrl from the default — covers local servers
    // that don't require a key (llama.cpp, LM Studio).
    return cfg.apiKey !== "" || cfg.baseUrl !== LEGACY_CUSTOM_DEFAULT_BASE_URL;
  }
  return cfg.apiKey !== "";
}

const LEGACY_KIND_DISPLAY: Record<LegacyAIProvider, string> = {
  openai: "OpenAI",
  openrouter: "OpenRouter",
  custom: "Custom",
};

/**
 * v25: legacy single-active-provider settings → Connections + Profiles +
 * Assignments. Only the *active* provider becomes a Profile; other configured
 * providers migrate as Connections so their keys aren't lost. Slots with
 * `aiEnabled` point at the active Profile; the rest get `profileId = null`.
 */
export function migrateLegacyAISettings(
  legacy: LegacyAISettings,
  slots: LegacyDictationSlot[],
): { config: ProfileEraAIConfig; slotProfileIds: (string | null)[] } {
  const connections: ProfileEraConnection[] = [];
  const profiles: ProfileEraProfile[] = [];
  let activeProfileId: string | null = null;

  for (const kind of Object.keys(legacy.providers) as LegacyAIProvider[]) {
    const cfg = legacy.providers[kind];
    if (!isProviderConfigured(kind, cfg)) continue;

    const connectionId = crypto.randomUUID();
    const connection: ProfileEraConnection = {
      id: connectionId,
      name: LEGACY_KIND_DISPLAY[kind],
      kind,
      baseUrl: cfg.baseUrl,
      apiKey: cfg.apiKey,
    };
    if (cfg.fetchedModels && cfg.fetchedModels.length > 0) {
      connection.availableModels = cfg.fetchedModels;
    }
    connections.push(connection);

    // A "custom" provider counts as configured on baseUrl alone, so its model
    // can be empty; a Profile with model "" would be a broken default.
    if (kind === legacy.activeProvider && cfg.model.trim() !== "") {
      const profileId = crypto.randomUUID();
      profiles.push({
        id: profileId,
        name: `${LEGACY_KIND_DISPLAY[kind]} default`,
        connectionId,
        model: cfg.model,
      });
      activeProfileId = profileId;
    }
  }

  return {
    config: {
      connections,
      profiles,
      assignments: { chatProfileId: activeProfileId, aiActionsProfileId: activeProfileId },
    },
    slotProfileIds: slots.map((s) => (s.aiEnabled && activeProfileId ? activeProfileId : null)),
  };
}

/**
 * The reference migration gives a choice whose Profile or Connection is
 * already gone. No provider can have an empty label (the editor and the
 * migration always fill one), so it stays Unavailable on every device and
 * fails loudly, as it did before.
 */
function goneRef(model: string): ModelRef {
  return { kind: "custom", label: "", model };
}

export interface ModelRefMigration {
  config: AIConfig;
  slotChoices: SlotModelChoice[];
  insightChoices: ModelChoice[];
  /**
   * Keyless map from every Profile id to its reference. The
   * `chat_context_settings` backfill reads it after hydration, because SQLite
   * is async and `migrate` is not.
   */
  chatOverrideRefs: Record<string, ModelRef>;
}

/**
 * v35: Connections become providers and Profiles become portable model
 * references. Each feature resolves to the same address, key and model, or
 * the same class of error, before and after, with two exceptions that turn an
 * error into a working default: an Insight with no Profile now follows the
 * default, and AI actions with no assignment follow chat's model.
 */
export function migrateProfilesToModelRefs(
  old: ProfileEraAIConfig,
  slotProfileIds: (string | null)[],
  insightProfileIds: (string | null)[],
): ModelRefMigration {
  const providers: Provider[] = [];
  for (const c of old.connections) {
    const desired = c.name.trim() || PROVIDER_KINDS[c.kind].name;
    const provider: Provider = {
      id: c.id,
      kind: c.kind,
      label: uniqueProviderLabel(providers, c.kind, desired),
      baseUrl: c.baseUrl,
      apiKey: c.apiKey,
      enabled: true,
    };
    if (c.availableModels !== undefined) provider.availableModels = c.availableModels;
    if (c.fetchedAt !== undefined) provider.fetchedAt = c.fetchedAt;
    if (c.fetchError !== undefined) provider.fetchError = c.fetchError;
    providers.push(provider);
  }

  const chatOverrideRefs: Record<string, ModelRef> = {};
  for (const p of old.profiles) {
    const provider = providers.find((x) => x.id === p.connectionId);
    chatOverrideRefs[p.id] = provider
      ? { kind: provider.kind, label: provider.label, model: p.model }
      : goneRef(p.model);
  }
  const refOf = (profileId: string): ModelRef => chatOverrideRefs[profileId] ?? goneRef("");

  const { chatProfileId, aiActionsProfileId } = old.assignments;
  const defaultModel = chatProfileId === null ? null : refOf(chatProfileId);
  let actions: ModelChoice = "inherit";
  if (aiActionsProfileId !== null) {
    const ref = refOf(aiActionsProfileId);
    if (!defaultModel || !sameModelRef(ref, defaultModel)) actions = ref;
  }

  return {
    config: {
      providers,
      defaultModel,
      usageDefaults: { actions, dictation: "inherit", insights: "inherit" },
    },
    slotChoices: slotProfileIds.map((id) => (id === null ? "off" : refOf(id))),
    insightChoices: insightProfileIds.map((id) => (id === null ? "inherit" : refOf(id))),
    chatOverrideRefs,
  };
}

/** True when a stored choice names this provider by kind and label. */
export function choiceUsesProvider(
  choice: SlotModelChoice | null,
  provider: Pick<ModelRef, "kind" | "label">,
): boolean {
  return (
    typeof choice === "object" &&
    choice !== null &&
    choice.kind === provider.kind &&
    choice.label === provider.label
  );
}

/**
 * Labels a provider of `kind` at `baseUrl` can't take because `choices` still
 * name them: taking one would resume those choices at an address they weren't
 * made for. A cloud account or local server at its kind's default address can
 * take the label back, unless the provider that had it was removed at another address.
 */
export function reservedLabels(
  config: AIConfig,
  choices: (SlotModelChoice | null)[],
  kind: AIProviderKind,
  baseUrl: string,
): string[] {
  const named = choices.flatMap((c) =>
    typeof c === "object" && c !== null && c.kind === kind ? [c.label] : [],
  );
  if (!isDefaultAddress(kind, baseUrl)) return named;
  return named.filter((label) =>
    config.removedAtOtherAddress?.some((r) => r.kind === kind && r.label === label),
  );
}

/**
 * Point a choice that names provider `from` at provider `to`. Renaming a
 * provider is the one user action that rewrites stored choices, and only on
 * this device.
 */
export function moveChoice<T extends SlotModelChoice | null>(
  choice: T,
  from: Pick<ModelRef, "kind" | "label">,
  to: Pick<ModelRef, "kind" | "label">,
): T {
  return choiceUsesProvider(choice, from)
    ? ({ ...(choice as ModelRef), kind: to.kind, label: to.label } as T)
    : choice;
}

/**
 * What a feature asks the resolver. Chat and actions sent from the chat bar
 * carry that bar's override (null when none is set). A dictation slot or an
 * Insight carries its own choice.
 */
type DictationRequest = { usage: "dictation"; choice: SlotModelChoice };
type FeatureRequest =
  | { usage: "chat" | "actions"; override: ModelRef | null }
  | { usage: "insights"; choice: ModelChoice };
export type ModelRequest = FeatureRequest | DictationRequest;

/** The precedence stage a choice came from. */
export type ModelSource = "override" | "item" | "usage-default" | "main-default";

export type ModelResolution =
  | { status: "ready"; source: ModelSource; provider: Provider; model: string }
  | {
      status: "unavailable";
      source: null;
      reason: "not-set-up";
      message: string;
    }
  | {
      status: "unavailable";
      source: ModelSource;
      reason: "no-provider" | "provider-off";
      ref: ModelRef;
      message: string;
    };

export const NOT_SET_UP_MESSAGE =
  "No AI model is set up. Open Settings → AI to choose a default model.";

/**
 * A kind's name, or the raw kind when this build doesn't know it: a reference
 * synced from a newer build or another platform still reads Unavailable.
 */
function kindName(kind: string): string {
  return isKnownKind(kind) ? PROVIDER_KINDS[kind].name : kind;
}

/** Why a reference can't run on this device, in the words every surface shows. */
export function unavailableMessage(ref: ModelRef): string {
  const model = ref.model || "This choice";
  const why = ref.label
    ? `no ${kindName(ref.kind)} provider named "${ref.label}" is set up on this computer`
    : "its provider was removed";
  return `${model} is unavailable: ${why}. Open Settings → AI to pick a model.`;
}

/** Why a reference names a provider that is turned off. */
export function providerOffMessage(ref: ModelRef): string {
  return `${ref.model || "This choice"} is unavailable: ${ref.label} is turned off. Turn it on in Settings → AI, or pick another model.`;
}

function pickRef(
  config: AIConfig,
  request: ModelRequest,
): { source: ModelSource; ref: ModelRef } | "off" | null {
  if ("override" in request) {
    if (request.override) return { source: "override", ref: request.override };
  } else {
    if (request.choice === "off") return "off";
    if (request.choice !== "inherit") return { source: "item", ref: request.choice };
  }
  return inheritStage(config, request.usage);
}

function inheritStage(
  config: AIConfig,
  usage: ModelRequest["usage"],
): { source: ModelSource; ref: ModelRef } | null {
  if (usage !== "chat") {
    const usageDefault = config.usageDefaults[usage];
    if (usageDefault !== "inherit") return { source: "usage-default", ref: usageDefault };
  }
  return config.defaultModel ? { source: "main-default", ref: config.defaultModel } : null;
}

/** The model a choice of `inherit` runs on for a usage now: its usage default, else the main default. */
export function inheritTarget(config: AIConfig, usage: ModelRequest["usage"]): ModelRef | null {
  return inheritStage(config, usage)?.ref ?? null;
}

/**
 * The one answer to "which (provider, model) does this feature use now".
 * Precedence: the chat-bar override, the item's choice, the usage default,
 * the main default. A stage hands over to the next only when it holds no
 * choice (`inherit`). A reference with no matching provider on this device,
 * or whose provider is off, is `unavailable`, never a fall-through to another
 * model. Only a dictation slot
 * can be `off`: it never sends text to a model.
 */
export function resolveModel(
  config: AIConfig,
  request: DictationRequest,
): ModelResolution | { status: "off" };
export function resolveModel(
  config: AIConfig,
  request: FeatureRequest,
): ModelResolution;
export function resolveModel(
  config: AIConfig,
  request: ModelRequest,
): ModelResolution | { status: "off" };
export function resolveModel(
  config: AIConfig,
  request: ModelRequest,
): ModelResolution | { status: "off" } {
  const picked = pickRef(config, request);
  if (picked === "off") return { status: "off" };
  if (picked === null) {
    return { status: "unavailable", source: null, reason: "not-set-up", message: NOT_SET_UP_MESSAGE };
  }
  const { source, ref } = picked;
  const provider = findProvider(config.providers, ref);
  if (!provider) {
    return {
      status: "unavailable",
      source,
      reason: "no-provider",
      ref,
      message: unavailableMessage(ref),
    };
  }
  if (!provider.enabled) {
    return {
      status: "unavailable",
      source,
      reason: "provider-off",
      ref,
      message: providerOffMessage(ref),
    };
  }
  return { status: "ready", source, provider, model: ref.model };
}
