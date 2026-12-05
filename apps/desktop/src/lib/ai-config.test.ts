import { describe, it, expect } from "vitest";
import {
  EMPTY_PROFILE_ERA_AI_CONFIG,
  migrateLegacyAISettings,
  migrateProfilesToModelRefs,
  moveChoice,
  resolveModel,
  type LegacyAISettings,
  type LegacyDictationSlot,
  type ModelRequest,
  type ProfileEraAIConfig,
} from "./ai-config";
import {
  DEFAULT_AI_CONFIG,
  type AIConfig,
  type AIProviderKind,
  type ModelChoice,
  type ModelRef,
  type Provider,
} from "./ai";
import { modelDisplayName } from "./model-catalogue";
import vectors from "./model-resolver-vectors.json";

// Mirrors the pre-refactor default for the `custom` provider so the test
// fixture matches what the migration's isProviderConfigured() check expects.
const LEGACY_CUSTOM_DEFAULT_BASE_URL = "http://127.0.0.1:8080/v1";

function legacy(overrides: Partial<LegacyAISettings> = {}): LegacyAISettings {
  return {
    activeProvider: "openai",
    providers: {
      openai: { apiKey: "", model: "gpt-5.4-mini", baseUrl: "https://api.openai.com/v1" },
      openrouter: {
        apiKey: "",
        model: "anthropic/claude-haiku-4.5",
        baseUrl: "https://openrouter.ai/api/v1",
      },
      custom: {
        apiKey: "",
        model: "",
        baseUrl: LEGACY_CUSTOM_DEFAULT_BASE_URL,
      },
    },
    ...overrides,
  };
}

function slot(overrides: Partial<LegacyDictationSlot> = {}): LegacyDictationSlot {
  return {
    id: "slot-1",
    name: "Raw Dictation",
    enabled: true,
    aiEnabled: false,
    prompt: "",
    outputAction: "paste",
    ...overrides,
  };
}

describe("migrateLegacyAISettings", () => {
  describe("Connection emission", () => {
    it("emits no Connections when all providers are unconfigured", () => {
      const { config } = migrateLegacyAISettings(legacy(), []);
      expect(config.connections).toEqual([]);
      expect(config.profiles).toEqual([]);
      expect(config.assignments).toEqual({
        chatProfileId: null,
        aiActionsProfileId: null,
      });
    });

    it("emits one Connection when only the active provider is configured", () => {
      const { config } = migrateLegacyAISettings(
        legacy({
          providers: {
            ...legacy().providers,
            openai: {
              apiKey: "sk-test",
              model: "gpt-5.4-mini",
              baseUrl: "https://api.openai.com/v1",
            },
          },
        }),
        [],
      );
      expect(config.connections).toHaveLength(1);
      expect(config.connections[0]).toMatchObject({
        name: "OpenAI",
        kind: "openai",
        apiKey: "sk-test",
        baseUrl: "https://api.openai.com/v1",
      });
    });

    it("emits Connections for all configured providers, even non-active ones", () => {
      const { config } = migrateLegacyAISettings(
        legacy({
          providers: {
            openai: {
              apiKey: "sk-openai",
              model: "gpt-5.4-mini",
              baseUrl: "https://api.openai.com/v1",
            },
            openrouter: {
              apiKey: "sk-router",
              model: "anthropic/claude-haiku-4.5",
              baseUrl: "https://openrouter.ai/api/v1",
            },
            custom: {
              apiKey: "",
              model: "",
              baseUrl: LEGACY_CUSTOM_DEFAULT_BASE_URL,
            },
          },
        }),
        [],
      );
      expect(config.connections).toHaveLength(2);
      const kinds = config.connections.map((c) => c.kind).sort();
      expect(kinds).toEqual(["openai", "openrouter"]);
    });

    it("treats custom with a changed baseUrl (no apiKey) as configured", () => {
      const { config } = migrateLegacyAISettings(
        legacy({
          providers: {
            ...legacy().providers,
            custom: {
              apiKey: "",
              model: "llama-3.1-8b",
              baseUrl: "http://localhost:11434/v1",
            },
          },
        }),
        [],
      );
      expect(config.connections).toHaveLength(1);
      expect(config.connections[0]).toMatchObject({
        kind: "custom",
        baseUrl: "http://localhost:11434/v1",
      });
    });

    it("preserves fetchedModels as availableModels on Connection", () => {
      const { config } = migrateLegacyAISettings(
        legacy({
          providers: {
            ...legacy().providers,
            custom: {
              apiKey: "",
              model: "llama-3.1-8b",
              baseUrl: "http://localhost:11434/v1",
              fetchedModels: ["llama-3.1-8b", "qwen-2.5-32b"],
            },
          },
        }),
        [],
      );
      expect(config.connections[0]?.availableModels).toEqual([
        "llama-3.1-8b",
        "qwen-2.5-32b",
      ]);
    });
  });

  describe("Profile emission (active-only per decision #6)", () => {
    it("emits one Profile pointing at the active provider's Connection", () => {
      const { config } = migrateLegacyAISettings(
        legacy({
          activeProvider: "openai",
          providers: {
            ...legacy().providers,
            openai: {
              apiKey: "sk-openai",
              model: "gpt-5.4-mini",
              baseUrl: "https://api.openai.com/v1",
            },
            openrouter: {
              apiKey: "sk-router",
              model: "anthropic/claude-haiku-4.5",
              baseUrl: "https://openrouter.ai/api/v1",
            },
          },
        }),
        [],
      );
      expect(config.profiles).toHaveLength(1);
      const openaiConnection = config.connections.find((c) => c.kind === "openai");
      expect(config.profiles[0]).toMatchObject({
        connectionId: openaiConnection!.id,
        model: "gpt-5.4-mini",
      });
      expect(config.assignments.chatProfileId).toBe(config.profiles[0]!.id);
      expect(config.assignments.aiActionsProfileId).toBe(config.profiles[0]!.id);
    });

    it("emits no Profile when the active provider is not configured", () => {
      // openai is the active provider but has no apiKey;
      // openrouter is configured but not active.
      const { config } = migrateLegacyAISettings(
        legacy({
          activeProvider: "openai",
          providers: {
            ...legacy().providers,
            openrouter: {
              apiKey: "sk-router",
              model: "anthropic/claude-haiku-4.5",
              baseUrl: "https://openrouter.ai/api/v1",
            },
          },
        }),
        [],
      );
      expect(config.connections).toHaveLength(1);
      expect(config.connections[0]?.kind).toBe("openrouter");
      expect(config.profiles).toEqual([]);
      expect(config.assignments).toEqual({
        chatProfileId: null,
        aiActionsProfileId: null,
      });
    });

    it("emits no Profile when the active custom provider has an empty model", () => {
      // Custom counts as configured on baseUrl alone, but with no model a
      // Profile would assign Chat/AI-actions a blank, broken model on upgrade.
      const { config } = migrateLegacyAISettings(
        legacy({
          activeProvider: "custom",
          providers: {
            ...legacy().providers,
            custom: {
              apiKey: "",
              model: "",
              baseUrl: "http://localhost:11434/v1",
            },
          },
        }),
        [],
      );
      // Connection still migrates so the endpoint isn't lost...
      expect(config.connections).toHaveLength(1);
      expect(config.connections[0]?.kind).toBe("custom");
      // ...but no Profile / assignment is created.
      expect(config.profiles).toEqual([]);
      expect(config.assignments).toEqual({
        chatProfileId: null,
        aiActionsProfileId: null,
      });
    });
  });

  describe("DictationSlot migration", () => {
    const configured = () =>
      legacy({
        providers: {
          ...legacy().providers,
          openai: { apiKey: "sk-test", model: "gpt-5.4-mini", baseUrl: "https://api.openai.com/v1" },
        },
      });

    it("aiEnabled slots get the active Profile, the rest none", () => {
      const { config, slotProfileIds } = migrateLegacyAISettings(configured(), [
        slot({ id: "clean", aiEnabled: true, prompt: "clean it up" }),
        slot({ id: "raw", aiEnabled: false }),
      ]);
      expect(slotProfileIds).toEqual([config.profiles[0]!.id, null]);
    });

    it("aiEnabled slots get no Profile when no active profile exists", () => {
      const { config, slotProfileIds } = migrateLegacyAISettings(legacy(), [
        slot({ id: "clean", aiEnabled: true, prompt: "clean" }),
      ]);
      expect(config.profiles).toEqual([]);
      expect(slotProfileIds).toEqual([null]);
    });
  });
});

type VectorRefName = keyof typeof vectors.refs;

// The matrix lives as JSON so a later port of the resolver to another
// language is held to the same cases.
describe("resolveModel vectors", () => {
  const refOf = (name: string) => vectors.refs[name as VectorRefName] as ModelRef;
  const choiceOf = (name: string) =>
    name === "inherit" || name === "off" ? name : refOf(name);
  const configOf = (name: string): AIConfig => {
    const c = vectors.configs[name as keyof typeof vectors.configs];
    return {
      providers: vectors.providers as Provider[],
      defaultModel: c.defaultModel === null ? null : refOf(c.defaultModel),
      usageDefaults: {
        actions: choiceOf(c.usageDefaults.actions) as ModelChoice,
        dictation: choiceOf(c.usageDefaults.dictation) as ModelChoice,
        insights: choiceOf(c.usageDefaults.insights) as ModelChoice,
      },
    };
  };
  const requestOf = (r: { usage: string; override?: string | null; choice?: string }) =>
    ("override" in r
      ? { usage: r.usage, override: r.override ? refOf(r.override) : null }
      : { usage: r.usage, choice: choiceOf(r.choice!) }) as ModelRequest;

  it("covers every usage and every outcome", () => {
    const usages = new Set(vectors.cases.map((c) => c.request.usage));
    const outcomes = new Set(
      vectors.cases.map((c) => ("reason" in c.expected ? c.expected.reason : c.expected.status)),
    );
    expect([...usages].sort()).toEqual(["actions", "chat", "dictation", "insights"]);
    expect([...outcomes].sort()).toEqual(["no-provider", "not-set-up", "off", "provider-off", "ready"]);
  });

  it("is the only place a hook picks a model", () => {
    const hooks = import.meta.glob<string>(["../hooks/*.ts", "!../hooks/*.test.ts"], {
      query: "?raw",
      import: "default",
      eager: true,
    });
    for (const consumer of ["useChatMessages", "useDictation", "useInsightEngine"]) {
      expect(hooks[`../hooks/${consumer}.ts`]).toContain("resolveModel(");
    }
    for (const [path, source] of Object.entries(hooks)) {
      expect(source, path).not.toMatch(/usageDefaults|\.defaultModel\b|findProvider\(/);
    }
  });

  it.each(vectors.cases)("$name", ({ config, request, expected }) => {
    const result = resolveModel(configOf(config), requestOf(request));
    if (result.status === "ready") {
      expect({
        status: result.status,
        source: result.source,
        providerId: result.provider.id,
        model: result.model,
      }).toEqual(expected);
    } else if (result.status === "unavailable" && result.source !== null) {
      const { ref: _, ...rest } = result;
      expect(rest).toEqual(expected);
    } else {
      expect(result).toEqual(expected);
    }
  });
});

// ---------------------------------------------------------------------------
// G-MIG: every feature resolves to the same (address, key, model), or to the
// same class of error, before and after the v35 migration.
// ---------------------------------------------------------------------------

type Outcome =
  | { kind: "ready"; baseUrl: string; apiKey: string; model: string }
  | { kind: "not-set-up" }
  | { kind: "unavailable" }
  | { kind: "off" };

type OldRequest =
  | { usage: "chat" | "actions"; override: string | null }
  | { usage: "dictation" | "insights"; choice: string | null };

/** The Profile-era resolver's contract, as the AIP2 vectors pinned it. */
function resolveBefore(old: ProfileEraAIConfig, request: OldRequest): Outcome {
  let profileId: string | null;
  if ("override" in request) {
    const { override } = request;
    if (override !== null && old.profiles.some((p) => p.id === override)) profileId = override;
    else
      profileId =
        request.usage === "chat"
          ? old.assignments.chatProfileId
          : old.assignments.aiActionsProfileId;
  } else {
    if (request.choice === null) return { kind: request.usage === "dictation" ? "off" : "not-set-up" };
    profileId = request.choice;
  }
  if (profileId === null) return { kind: "not-set-up" };
  const profile = old.profiles.find((p) => p.id === profileId);
  const connection = profile && old.connections.find((c) => c.id === profile.connectionId);
  if (!profile || !connection) return { kind: "unavailable" };
  return { kind: "ready", baseUrl: connection.baseUrl, apiKey: connection.apiKey, model: profile.model };
}

function outcomeOf(result: ReturnType<typeof resolveModel>): Outcome {
  if (result.status === "off") return { kind: "off" };
  if (result.status === "ready") {
    return {
      kind: "ready",
      baseUrl: result.provider.baseUrl,
      apiKey: result.provider.apiKey,
      model: result.model,
    };
  }
  return { kind: result.reason === "not-set-up" ? "not-set-up" : "unavailable" };
}

interface MigrationFixture {
  name: string;
  config: ProfileEraAIConfig;
  slots: (string | null)[];
  insights: (string | null)[];
  /** `chat_context_settings.profile_id` values. */
  overrides: (string | null)[];
}

const OPENAI_URL = "https://api.openai.com/v1";
const conn = (id: string, name: string, kind: AIProviderKind = "openai", apiKey = `key-${id}`) => ({
  id,
  name,
  kind,
  baseUrl: kind === "custom" ? "http://127.0.0.1:11434/v1" : OPENAI_URL,
  apiKey,
});
const prof = (id: string, connectionId: string, model = `model-${id}`) => ({
  id,
  name: `Profile ${id}`,
  connectionId,
  model,
});

const FIXTURES: MigrationFixture[] = [
  {
    name: "no AI at all",
    config: EMPTY_PROFILE_ERA_AI_CONFIG,
    slots: [null, null, null],
    insights: [null],
    overrides: [null],
  },
  {
    name: "one Connection with one Profile",
    config: {
      connections: [conn("c1", "OpenAI")],
      profiles: [prof("p1", "c1")],
      assignments: { chatProfileId: "p1", aiActionsProfileId: "p1" },
    },
    slots: [null, "p1"],
    insights: ["p1"],
    overrides: [null, "p1"],
  },
  {
    name: "two Connections of one kind with distinct names, chat and actions on different Profiles",
    config: {
      connections: [conn("c-a", "Personal"), conn("c-b", "Work")],
      profiles: [prof("p-a", "c-a"), prof("p-b", "c-b")],
      assignments: { chatProfileId: "p-a", aiActionsProfileId: "p-b" },
    },
    slots: ["p-a", "p-b", null],
    insights: ["p-b"],
    overrides: [null, "p-a", "p-b"],
  },
  {
    name: "two Connections of one kind with the same name",
    config: {
      connections: [conn("c-a", "OpenAI"), conn("c-b", "OpenAI"), conn("c-c", "OpenAI")],
      profiles: [prof("p-a", "c-a", "same-model"), prof("p-b", "c-b", "same-model"), prof("p-c", "c-c")],
      assignments: { chatProfileId: "p-b", aiActionsProfileId: "p-a" },
    },
    slots: ["p-a", "p-b", "p-c"],
    insights: ["p-c", "p-a"],
    overrides: ["p-a", "p-b", "p-c"],
  },
  {
    name: "same name across kinds, local and cloud",
    config: {
      connections: [conn("c-cloud", "Mine"), conn("c-local", "Mine", "custom", "")],
      profiles: [prof("p-cloud", "c-cloud"), prof("p-local", "c-local")],
      assignments: { chatProfileId: "p-local", aiActionsProfileId: "p-cloud" },
    },
    slots: ["p-local", "p-cloud"],
    insights: ["p-local"],
    overrides: ["p-cloud", "p-local"],
  },
  {
    name: "a Profile whose Connection is missing",
    config: {
      connections: [conn("c1", "OpenAI")],
      profiles: [prof("p1", "c1"), prof("p-orphan", "c-deleted")],
      assignments: { chatProfileId: "p-orphan", aiActionsProfileId: "p-orphan" },
    },
    slots: ["p-orphan", "p1"],
    insights: ["p-orphan"],
    overrides: [null, "p-orphan", "p1"],
  },
  {
    name: "actions only",
    config: {
      connections: [conn("c1", "OpenAI")],
      profiles: [prof("p1", "c1")],
      assignments: { chatProfileId: null, aiActionsProfileId: "p1" },
    },
    slots: [null],
    insights: [],
    overrides: [null, "p1"],
  },
  {
    name: "slots, Insights and overrides naming a deleted Profile",
    config: {
      connections: [conn("c1", "OpenAI")],
      profiles: [prof("p1", "c1")],
      assignments: { chatProfileId: "p1", aiActionsProfileId: "p-deleted" },
    },
    slots: ["p-deleted"],
    insights: ["p-deleted"],
    overrides: ["p-deleted"],
  },
];

/** Every feature a fixture has, as the old and the migrated requests. */
function featureRequests(f: MigrationFixture, m: ReturnType<typeof migrateProfilesToModelRefs>) {
  // The backfill gives a row whose Profile is unknown no override.
  const overrideRef = (id: string | null) => (id === null ? null : m.chatOverrideRefs[id] ?? null);
  return [
    ...f.overrides.flatMap((o) =>
      (["chat", "actions"] as const).map((usage) => ({
        label: `${usage} with override ${o}`,
        before: { usage, override: o } as OldRequest,
        after: { usage, override: overrideRef(o) } as ModelRequest,
      })),
    ),
    ...f.slots.map((id, i) => ({
      label: `dictation slot ${i} (${id})`,
      before: { usage: "dictation", choice: id } as OldRequest,
      after: { usage: "dictation", choice: m.slotChoices[i]! } as ModelRequest,
    })),
    ...f.insights.map((id, i) => ({
      label: `insight ${i} (${id})`,
      before: { usage: "insights", choice: id } as OldRequest,
      after: { usage: "insights", choice: m.insightChoices[i]! } as ModelRequest,
    })),
  ];
}

/**
 * The two intentional changes, both from an error to a working default: an
 * Insight with no Profile, and AI actions with no assignment while chat has one.
 */
function isIntentionalChange(f: MigrationFixture, before: OldRequest): boolean {
  if (before.usage === "insights") return before.choice === null;
  if (before.usage === "actions") {
    const overrideUsable =
      before.override !== null && f.config.profiles.some((p) => p.id === before.override);
    return !overrideUsable && f.config.assignments.aiActionsProfileId === null;
  }
  return false;
}

describe("v35 migration: G-MIG equivalence", () => {
  it.each(FIXTURES)("$name: every feature resolves the same", (f) => {
    const m = migrateProfilesToModelRefs(f.config, f.slots, f.insights);
    for (const { label, before, after } of featureRequests(f, m)) {
      const expected = resolveBefore(f.config, before);
      const actual = outcomeOf(resolveModel(m.config, after));
      if (isIntentionalChange(f, before)) {
        // Follows the main default now: the same outcome chat gets.
        expect(actual, label).toEqual(
          outcomeOf(resolveModel(m.config, { usage: "chat", override: null })),
        );
      } else {
        expect(actual, label).toEqual(expected);
      }
    }
  });

  it("flags the intentional changes only where the old outcome was an error", () => {
    for (const f of FIXTURES) {
      const m = migrateProfilesToModelRefs(f.config, f.slots, f.insights);
      for (const { before } of featureRequests(f, m)) {
        if (isIntentionalChange(f, before)) {
          expect(resolveBefore(f.config, before).kind).toBe("not-set-up");
        }
      }
    }
  });

  it("an Insight with no Profile now runs on the default model", () => {
    const f = FIXTURES[1]!;
    const m = migrateProfilesToModelRefs(f.config, f.slots, [null]);
    expect(m.insightChoices).toEqual(["inherit"]);
    expect(outcomeOf(resolveModel(m.config, { usage: "insights", choice: "inherit" }))).toEqual({
      kind: "ready",
      baseUrl: OPENAI_URL,
      apiKey: "key-c1",
      model: "model-p1",
    });
  });

  it("de-duplicates labels per kind, in order, and keeps ids", () => {
    const m = migrateProfilesToModelRefs(FIXTURES[3]!.config, [], []);
    expect(m.config.providers.map((p) => [p.id, p.label])).toEqual([
      ["c-a", "OpenAI"],
      ["c-b", "OpenAI (2)"],
      ["c-c", "OpenAI (3)"],
    ]);
    const local = migrateProfilesToModelRefs(FIXTURES[4]!.config, [], []);
    expect(local.config.providers.map((p) => p.label)).toEqual(["Mine", "Mine"]);
  });

  it("turns slots with no Profile off and keeps explicit slots explicit", () => {
    const m = migrateProfilesToModelRefs(FIXTURES[1]!.config, [null, "p1"], []);
    expect(m.slotChoices).toEqual(["off", { kind: "openai", label: "OpenAI", model: "model-p1" }]);
    // Same model as the default, still explicit: never collapsed into "inherit".
    expect(m.config.defaultModel).toEqual(m.slotChoices[1]);
  });

  it("stores actions as Use default when it matches chat, and seeds nothing else", () => {
    const m = migrateProfilesToModelRefs(FIXTURES[1]!.config, [], []);
    expect(m.config.usageDefaults).toEqual({
      actions: "inherit",
      dictation: "inherit",
      insights: "inherit",
    });
    expect(Object.keys(m.config).sort()).toEqual(["defaultModel", "providers", "usageDefaults"]);
  });

  it("keeps keys only on providers, never in the override map", () => {
    const m = migrateProfilesToModelRefs(FIXTURES[2]!.config, [], []);
    expect(JSON.stringify(m.chatOverrideRefs)).not.toContain("key-");
    expect(Object.keys(m.chatOverrideRefs).sort()).toEqual(["p-a", "p-b"]);
  });
});

describe("portable references across devices", () => {
  const ref: ModelRef = { kind: "openai", label: "OpenAI (work)", model: "gpt-work" };
  const device = (providers: Provider[]): AIConfig => ({ ...DEFAULT_AI_CONFIG, providers });
  const desktop = device([
    { id: "desk-1", kind: "openai", label: "OpenAI", baseUrl: OPENAI_URL, apiKey: "sk-desk-personal", enabled: true },
    { id: "desk-2", kind: "openai", label: "OpenAI (work)", baseUrl: OPENAI_URL, apiKey: "sk-desk-work", enabled: true },
  ]);
  const laptop = device([
    { id: "lap-9", kind: "openai", label: "OpenAI (work)", baseUrl: OPENAI_URL, apiKey: "sk-lap-work", enabled: true },
  ]);
  const phone = device([
    { id: "ph-1", kind: "openai", label: "OpenAI", baseUrl: OPENAI_URL, apiKey: "sk-ph", enabled: true },
  ]);

  it("resolves on each device to its own provider with the same kind and label", () => {
    const onDesktop = resolveModel(desktop, { usage: "dictation", choice: ref });
    const onLaptop = resolveModel(laptop, { usage: "dictation", choice: ref });
    expect(onDesktop.status === "ready" && onDesktop.provider.id).toBe("desk-2");
    expect(onLaptop.status === "ready" && onLaptop.provider.id).toBe("lap-9");
  });

  it("is Unavailable on a device without that account, never another account of the kind", () => {
    const onPhone = resolveModel(phone, { usage: "dictation", choice: ref });
    expect(onPhone).toMatchObject({ status: "unavailable", reason: "no-provider", ref });
  });

  it("is Unavailable, not a crash, when it names a kind this build doesn't know", () => {
    const foreign = { kind: "foundation-models", label: "Apple Intelligence", model: "system" } as unknown as ModelRef;
    const onDesktop = resolveModel(desktop, { usage: "dictation", choice: foreign });
    expect(onDesktop).toMatchObject({ status: "unavailable", reason: "no-provider" });
    expect(onDesktop.status === "unavailable" && onDesktop.message).toBe(
      'system is unavailable: no foundation-models provider named "Apple Intelligence" is set up on this computer. Open Settings → AI to pick a model.',
    );
    expect(modelDisplayName(foreign.kind, "system")).toBe("system");
  });

  it("carries no device-local provider id", () => {
    const m = migrateProfilesToModelRefs(FIXTURES[2]!.config, ["p-b"], []);
    expect(JSON.stringify([m.config.defaultModel, m.config.usageDefaults, m.slotChoices])).not.toMatch(
      /c-a|c-b/,
    );
  });
});

describe("moveChoice", () => {
  const from = { kind: "openai" as const, label: "OpenAI" };
  const to = { kind: "openai" as const, label: "OpenAI (home)" };

  it("moves a choice that names the renamed provider and leaves the rest", () => {
    expect(moveChoice({ ...from, model: "m" }, from, to)).toEqual({ ...to, model: "m" });
    expect(moveChoice({ kind: "openai", label: "Other", model: "m" }, from, to)).toEqual({
      kind: "openai",
      label: "Other",
      model: "m",
    });
    expect(moveChoice("inherit", from, to)).toBe("inherit");
    expect(moveChoice("off", from, to)).toBe("off");
    expect(moveChoice(null, from, to)).toBe(null);
  });
});

// G-ROUTE: a choice that can't run never becomes a call to another provider.
describe("G-ROUTE: no re-routing", () => {
  const working: Provider = { id: "b", kind: "openai", label: "Backup", baseUrl: OPENAI_URL, apiKey: "sk-b", enabled: true };
  const removed: ModelRef = { kind: "openai", label: "Primary", model: "m-a" };
  const config: AIConfig = {
    providers: [working],
    defaultModel: { kind: "openai", label: "Backup", model: "m-b" },
    usageDefaults: { actions: removed, dictation: removed, insights: removed },
  };
  const requests: ModelRequest[] = [
    { usage: "chat", override: removed },
    { usage: "actions", override: removed },
    { usage: "actions", override: null },
    { usage: "dictation", choice: removed },
    { usage: "dictation", choice: "inherit" },
    { usage: "insights", choice: removed },
    { usage: "insights", choice: "inherit" },
  ];

  it.each(requests)("%o stays unavailable while another provider works", (request) => {
    expect(resolveModel(config, request)).toMatchObject({ status: "unavailable", ref: removed });
  });
});
