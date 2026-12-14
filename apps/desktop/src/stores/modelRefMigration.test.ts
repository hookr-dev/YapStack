import { describe, it, expect, beforeEach, vi } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("sonner", () => ({
  toast: { info: vi.fn(), error: vi.fn(), warning: vi.fn(), success: vi.fn() },
}));

function seed(state: Record<string, unknown>, version: number) {
  localStorage.setItem("yapstack-settings", JSON.stringify({ state: { settings: state }, version }));
}

async function load() {
  const { useAppStore } = await import("./appStore");
  return useAppStore.getState().settings;
}

beforeEach(() => {
  vi.resetModules();
  localStorage.clear();
});

describe("persist v35: providers and model references", () => {
  it("migrates a v24 single-provider state through v25 to v35 in one load", async () => {
    seed(
      {
        ai: {
          activeProvider: "openai",
          providers: {
            openai: { apiKey: "sk-live", model: "gpt-5.4-mini", baseUrl: "https://api.openai.com/v1" },
            openrouter: { apiKey: "", model: "", baseUrl: "https://openrouter.ai/api/v1" },
            custom: { apiKey: "", model: "llama3", baseUrl: "http://localhost:11434/v1" },
          },
        },
        dictation: {
          enabled: true,
          activationMode: "hold",
          slots: [
            { id: "1", name: "Raw", enabled: true, aiEnabled: false, prompt: "", outputAction: "paste" },
            { id: "2", name: "Clean", enabled: true, aiEnabled: true, prompt: "Clean.", outputAction: "paste" },
          ],
        },
      },
      24,
    );
    const settings = await load();
    const openai = { kind: "openai", label: "OpenAI", model: "gpt-5.4-mini" };

    expect(settings.aiConfig.defaultModel).toEqual(openai);
    expect(settings.aiConfig.usageDefaults).toEqual({
      actions: "inherit",
      dictation: "inherit",
      insights: "inherit",
    });
    expect(settings.aiConfig.providers.map((p) => [p.kind, p.label, p.apiKey, p.enabled])).toEqual([
      ["openai", "OpenAI", "sk-live", true],
      ["custom", "Custom", "", true],
    ]);
    expect(settings.dictation.slots.map((s) => s.model)).toEqual(["off", openai]);
    expect(settings.dictation.slots.every((s) => !("profileId" in s))).toBe(true);
    expect(settings.insights.slots).toEqual([]);
  });

  it("migrates v34 Profiles, Insights and the chat override map", async () => {
    seed(
      {
        aiConfig: {
          connections: [
            { id: "c1", name: "OpenAI", kind: "openai", baseUrl: "https://api.openai.com/v1", apiKey: "sk-1" },
          ],
          profiles: [{ id: "p1", name: "Fast", connectionId: "c1", model: "gpt-fast" }],
          assignments: { chatProfileId: "p1", aiActionsProfileId: "p1" },
        },
        dictation: {
          enabled: true,
          activationMode: "hold",
          slots: [{ id: "1", name: "Clean", enabled: true, profileId: null, prompt: "x", outputAction: "paste" }],
        },
        insights: {
          enabled: true,
          defaultInsightId: null,
          slots: [
            { id: "i1", name: "Summary", type: "summary", profileId: null, prompt: "", trigger: { preset: "balanced" } },
            { id: "i2", name: "Gloss", type: "glossary", profileId: "p1", prompt: "", trigger: { preset: "balanced" } },
          ],
        },
      },
      34,
    );
    const settings = await load();
    const fast = { kind: "openai", label: "OpenAI", model: "gpt-fast" };

    expect(settings.dictation.slots[0]!.model).toBe("off");
    expect(settings.insights.slots.map((s) => s.model)).toEqual(["inherit", fast]);
    expect(settings.chatOverrideBackfill).toEqual({ p1: fast });
    expect(JSON.stringify(settings.chatOverrideBackfill)).not.toContain("sk-1");
  });

  it.each([35, 34])("reloads already-migrated state unchanged (stored version %i)", async (stored) => {
    const ref = { kind: "openai", label: "OpenAI", model: "gpt-fast" };
    const aiConfig = {
      providers: [
        { id: "p-1", kind: "openai", label: "OpenAI", baseUrl: "https://api.openai.com/v1", apiKey: "sk-1" },
      ],
      defaultModel: ref,
      usageDefaults: { actions: "inherit", dictation: "inherit", insights: "inherit" },
    };
    seed(
      {
        aiConfig,
        dictation: {
          enabled: true,
          activationMode: "hold",
          slots: [{ id: "1", name: "Clean", enabled: true, model: ref, prompt: "x", outputAction: "paste" }],
        },
      },
      stored,
    );
    const settings = await load();
    expect(settings.aiConfig.providers).toEqual(aiConfig.providers);
    expect(settings.aiConfig.defaultModel).toEqual(ref);
    expect(settings.dictation.slots[0]!.model).toEqual(ref);
  });

  it("still runs the later steps when it skips v35 on migrated state", async () => {
    const ref = { kind: "openai", label: "OpenAI", model: "gpt-fast" };
    const providers = [
      { id: "p-1", kind: "openai", label: "OpenAI", baseUrl: "https://api.openai.com/v1", apiKey: "sk-1" },
    ];
    seed(
      {
        aiConfig: {
          providers,
          defaultModel: ref,
          usageDefaults: { actions: "inherit", dictation: "inherit", insights: "inherit" },
        },
        showRecordingIndicator: true,
        dictation: {
          enabled: true,
          activationMode: "hold",
          slots: [{ id: "1", name: "Clean", enabled: true, model: ref, prompt: "x", outputAction: "paste" }],
        },
      },
      34,
    );
    const settings = await load();
    expect(settings.aiConfig.providers).toEqual(providers);
    expect(settings.dictation.slots[0]!.model).toEqual(ref);
    expect(settings.dictation.slots[0]!.style).toBe("verbatim");
    expect(settings as unknown as Record<string, unknown>).not.toHaveProperty("showRecordingIndicator");
  });

  it("starts a new install with no providers and every shipped slot's AI off", async () => {
    const settings = await load();
    expect(settings.aiConfig.providers).toEqual([]);
    expect(settings.aiConfig.defaultModel).toBeNull();
    expect(settings.dictation.slots.map((s) => s.model)).toEqual(["off", "off", "off"]);
    expect(settings.chatOverrideBackfill).toBeUndefined();
  });
});
