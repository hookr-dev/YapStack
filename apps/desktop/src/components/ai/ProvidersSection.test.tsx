import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { DEFAULT_AI_CONFIG, type AIConfig, type ModelRef } from "@/lib/ai";

const { moveMock, chatRefsMock, fetchMock, testMock } = vi.hoisted(() => ({
  moveMock: vi.fn(),
  chatRefsMock: vi.fn(),
  fetchMock: vi.fn(),
  testMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-http", () => ({ fetch: fetchMock }));
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("sonner", () => ({
  toast: { success: vi.fn(), error: vi.fn(), info: vi.fn(), warning: vi.fn() },
}));
vi.mock("@/lib/ai", async () => {
  const actual = await vi.importActual<typeof import("@/lib/ai")>("@/lib/ai");
  return { ...actual, testModel: testMock };
});
vi.mock("@/lib/db", async () => {
  const actual = await vi.importActual<typeof import("@/lib/db")>("@/lib/db");
  return { ...actual, moveChatContextModelRefs: moveMock, listChatContextModelRefs: chatRefsMock };
});

import { DEFAULT_DICTATION_SLOTS, useAppStore } from "@/stores/appStore";
import { checkProvider } from "@/hooks/useProviderCheck";
import { resolveModel } from "@/lib/ai-config";
import { buildInsight } from "@/lib/insights";
import { ProvidersSection } from "./ProvidersSection";
import { OPENAI_LIKE_MODELS } from "@/test/fixtures/openai-like-models";

const WORK: ModelRef = { kind: "openai", label: "Work", model: "gpt-5" };

const CONFIG: AIConfig = {
  providers: [
    { id: "p-home", kind: "openai", label: "OpenAI", baseUrl: "https://api.openai.com/v1", apiKey: "sk-h", enabled: true, availableModels: ["gpt-5"] },
    { id: "p-work", kind: "openai", label: "Work", baseUrl: "https://api.openai.com/v1", apiKey: "sk-w", enabled: true, availableModels: ["gpt-5"] },
  ],
  defaultModel: WORK,
  usageDefaults: { actions: "inherit", dictation: WORK, insights: "inherit" },
};

function seed(aiConfig: AIConfig = CONFIG) {
  const s = useAppStore.getState().settings;
  useAppStore.setState({
    settings: {
      ...s,
      aiConfig,
      dictation: { ...s.dictation, slots: [{ ...DEFAULT_DICTATION_SLOTS[1]!, model: WORK }] },
      insights: { ...s.insights, slots: [] },
    },
  });
}

const listed = (ids: string[]) =>
  ({ ok: true, status: 200, json: async () => ({ data: ids.map((id) => ({ id })) }) }) as unknown as Response;

async function openMenu(label: string) {
  await userEvent.click(screen.getByRole("button", { name: `${label} options` }));
}

beforeEach(() => {
  vi.clearAllMocks();
  Element.prototype.scrollIntoView = vi.fn();
  moveMock.mockResolvedValue(undefined);
  chatRefsMock.mockResolvedValue([]);
  seed();
});

describe("Providers list", () => {
  it("lists the connected providers, then offers every other kind grouped by where text goes", () => {
    render(<ProvidersSection />);
    expect(screen.getByRole("status", { name: "Work status" })).toHaveTextContent(
      "Sent to Work·Connected · 1 model",
    );
    const groups = Object.fromEntries(
      ["Cloud", "On this computer", "Other"].map((name) => [
        name,
        within(screen.getByRole("region", { name }))
          .getAllByRole("button", { name: /^Connect / })
          .map((b) => b.getAttribute("aria-label")),
      ]),
    );
    expect(groups).toEqual({
      Cloud: ["Connect Anthropic", "Connect Google Gemini", "Connect OpenRouter"],
      "On this computer": ["Connect Ollama", "Connect LM Studio", "Connect llama.cpp"],
      Other: ["Connect Custom server"],
    });
  });

  it("looks for each local server at its default address and says which are running", async () => {
    fetchMock.mockImplementation(async (url: string) =>
      url.startsWith("http://127.0.0.1:1234/")
        ? listed(["qwen3-8b", "nomic-embed-text"])
        : Promise.reject(new Error("Connection refused")),
    );
    render(<ProvidersSection />);
    const local = screen.getByRole("region", { name: "On this computer" });
    await waitFor(() => expect(local).toHaveTextContent("LM StudioRunning · 1 model"));
    expect(local).toHaveTextContent("OllamaNot running");
    expect(within(local).getAllByRole("listitem")[0]).toHaveTextContent("LM Studio");
    expect(fetchMock.mock.calls.map((c) => c[0]).sort()).toEqual([
      "http://127.0.0.1:11434/v1/models",
      "http://127.0.0.1:1234/v1/models",
      "http://127.0.0.1:8080/v1/models",
    ]);
  });

  it("links each cloud provider's key page, and offers to switch when a pasted key is another provider's", async () => {
    seed({ ...CONFIG, providers: [], defaultModel: null });
    fetchMock.mockImplementation(async (url: string) =>
      url.startsWith("https://api.anthropic.com/")
        ? listed(["claude-haiku-5-5", "claude-sonnet-5-5"])
        : Promise.reject(new Error("Connection refused")),
    );
    render(<ProvidersSection />);
    await userEvent.click(screen.getByRole("button", { name: "Connect OpenAI" }));
    const dialog = screen.getByRole("dialog", { name: "Connect OpenAI" });
    expect(within(dialog).getByRole("link", { name: /Get a key from OpenAI/ })).toHaveAttribute(
      "href",
      "https://platform.openai.com/api-keys",
    );
    await userEvent.type(within(dialog).getByLabelText("API key"), "sk-ant-api03-k");
    expect(within(dialog).getByRole("status")).toHaveTextContent("This looks like an Anthropic key.");

    await userEvent.click(within(dialog).getByRole("button", { name: "Connect Anthropic instead" }));
    const anthropic = screen.getByRole("dialog", { name: "Connect Anthropic" });
    expect(within(anthropic).getByLabelText("API key")).toHaveValue("sk-ant-api03-k");
    expect(within(anthropic).queryByRole("status")).not.toBeInTheDocument();
    // A bare "sk-" key could be OpenAI's or another lab's, so it never prompts a switch.
    await userEvent.clear(within(anthropic).getByLabelText("API key"));
    await userEvent.type(within(anthropic).getByLabelText("API key"), "sk-proj-k");
    expect(within(anthropic).queryByRole("status")).not.toBeInTheDocument();
    await userEvent.clear(within(anthropic).getByLabelText("API key"));
    await userEvent.type(within(anthropic).getByLabelText("API key"), "sk-ant-api03-k");
    await userEvent.click(within(anthropic).getByRole("button", { name: "Connect" }));

    expect(fetchMock).toHaveBeenCalledWith(
      "https://api.anthropic.com/v1/models?limit=1000",
      expect.objectContaining({ headers: { "x-api-key": "sk-ant-api03-k", "anthropic-version": "2023-06-01" } }),
    );
    const useIt = await screen.findByRole("dialog", { name: "Use Anthropic" });
    expect(within(useIt).getByRole("button", { name: /^Default model: Claude Haiku 5\.5/ })).toBeInTheDocument();
  });

  it("connects a cloud provider by listing its models, then sets the default model", async () => {
    seed({ ...CONFIG, providers: [], defaultModel: null });
    fetchMock.mockResolvedValue(listed(["openai/gpt-6-luna", "anthropic/claude-haiku-5.5"]));
    render(<ProvidersSection />);

    await userEvent.click(screen.getByRole("button", { name: "Connect OpenRouter" }));
    const dialog = screen.getByRole("dialog", { name: "Connect OpenRouter" });
    const connect = within(dialog).getByRole("button", { name: "Connect" });
    expect(connect).toBeDisabled();
    await userEvent.type(within(dialog).getByLabelText("API key"), "sk-or");
    await userEvent.click(connect);

    expect(fetchMock).toHaveBeenCalledWith("https://openrouter.ai/api/v1/models", expect.anything());
    const useIt = await screen.findByRole("dialog", { name: "Use OpenRouter" });
    expect(useIt).toHaveTextContent("OpenRouter is connected. 2 recommended models.");
    expect(within(useIt).getByRole("button", { name: /^Default model: Claude Haiku 5\.5/ }))
      .toBeInTheDocument();
    await userEvent.click(within(useIt).getByRole("button", { name: "Done" }));

    const { aiConfig } = useAppStore.getState().settings;
    expect(aiConfig.providers).toEqual([
      expect.objectContaining({ kind: "openrouter", label: "OpenRouter", apiKey: "sk-or", enabled: true }),
    ]);
    expect(aiConfig.defaultModel).toEqual({
      kind: "openrouter",
      label: "OpenRouter",
      model: "anthropic/claude-haiku-5.5",
    });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("offers dictation AI rewrite for the shipped slots, and changes nothing unless it's turned on", async () => {
    const s = useAppStore.getState().settings;
    useAppStore.setState({
      settings: {
        ...s,
        aiConfig: { ...DEFAULT_AI_CONFIG },
        dictation: { ...s.dictation, slots: DEFAULT_DICTATION_SLOTS },
      },
    });
    fetchMock.mockResolvedValue(listed(["gpt-6-luna"]));
    render(<ProvidersSection />);
    await userEvent.click(screen.getByRole("button", { name: "Connect OpenAI" }));
    await userEvent.type(screen.getByLabelText("API key"), "sk-1");
    await userEvent.click(screen.getByRole("button", { name: "Connect" }));

    const consent = await screen.findByRole("switch", {
      name: /Turn on AI rewrite for Clean & Focus and Engineer/,
    });
    expect(consent).not.toBeChecked();
    await userEvent.click(screen.getByRole("button", { name: "Done" }));

    const { aiConfig, dictation } = useAppStore.getState().settings;
    expect(aiConfig.defaultModel).toEqual({ kind: "openai", label: "OpenAI", model: "gpt-6-luna" });
    expect(dictation.slots.map((slot) => slot.model)).toEqual(["off", "off", "off"]);
  });

  it("goes from Connect straight to Use it: a picker and a Test for each feature, saved on Done", async () => {
    const s = useAppStore.getState().settings;
    useAppStore.setState({
      settings: {
        ...s,
        aiConfig: { ...DEFAULT_AI_CONFIG },
        dictation: { ...s.dictation, slots: DEFAULT_DICTATION_SLOTS },
      },
    });
    fetchMock.mockResolvedValue(listed(OPENAI_LIKE_MODELS));
    testMock.mockResolvedValue({ ok: true });
    render(<ProvidersSection />);
    await userEvent.click(screen.getByRole("button", { name: "Connect OpenAI" }));
    await userEvent.type(screen.getByLabelText("API key"), "sk-1");
    await userEvent.click(screen.getByRole("button", { name: "Connect" }));

    const useIt = await screen.findByRole("dialog", { name: "Use OpenAI" });
    // A 100-model list reads as a short recommendation, not a count of everything.
    expect(useIt).toHaveTextContent(/OpenAI is connected\. 4 recommended models, and \d+ more you can search\./);
    expect(within(useIt).getByRole("button", { name: /^Default model: GPT-6 Luna/ })).toBeInTheDocument();
    for (const feature of ["AI actions & summaries", "Dictation AI rewrite", "Live insights"]) {
      expect(within(useIt).getByRole("button", { name: new RegExp(`^${feature}: Default · GPT-6 Luna`) }))
        .toBeInTheDocument();
      expect(within(useIt).getByRole("button", { name: `Test ${feature}` })).toBeInTheDocument();
    }

    // Test runs what the feature would, with the choice on screen.
    await userEvent.click(within(useIt).getByRole("button", { name: "Test Dictation AI rewrite" }));
    expect(testMock).toHaveBeenCalledWith(expect.objectContaining({ kind: "openai", label: "OpenAI" }), "gpt-6-luna");
    expect(await within(useIt).findByText("GPT-6 Luna answered. It works.")).toBeInTheDocument();

    // Point Live insights at a different model, then turn dictation on.
    await userEvent.click(within(useIt).getByRole("button", { name: /^Live insights:/ }));
    await userEvent.click(await screen.findByRole("option", { name: "GPT-6.2 Sol (gpt-6.2-sol), More capable" }));
    await userEvent.click(within(useIt).getByRole("switch", { name: /Turn on AI rewrite for Clean & Focus and Engineer/ }));
    await userEvent.click(within(useIt).getByRole("button", { name: "Done" }));

    const { aiConfig, dictation } = useAppStore.getState().settings;
    expect(aiConfig.defaultModel).toEqual({ kind: "openai", label: "OpenAI", model: "gpt-6-luna" });
    expect(aiConfig.usageDefaults).toEqual({
      actions: "inherit",
      dictation: "inherit",
      insights: { kind: "openai", label: "OpenAI", model: "gpt-6.2-sol" },
    });
    expect(dictation.slots.map((slot) => slot.model)).toEqual(["off", "inherit", "inherit"]);
  });

  it("a failed Test says why and never tries another model", async () => {
    seed({ ...CONFIG, providers: [], defaultModel: null });
    fetchMock.mockResolvedValue(listed(["gpt-6-luna"]));
    testMock.mockResolvedValue({ ok: false, error: "OpenAI rejected the key." });
    render(<ProvidersSection />);
    await userEvent.click(screen.getByRole("button", { name: "Connect OpenAI" }));
    await userEvent.type(screen.getByLabelText("API key"), "sk-1");
    await userEvent.click(screen.getByRole("button", { name: "Connect" }));
    const useIt = await screen.findByRole("dialog", { name: "Use OpenAI" });
    await userEvent.click(within(useIt).getByRole("button", { name: "Test Default model" }));
    expect(await within(useIt).findByText("OpenAI rejected the key.")).toBeInTheDocument();
    expect(testMock).toHaveBeenCalledTimes(1);
  });

  it("manages a provider's models: counts, hide from the picker, add an id by hand", async () => {
    seed({
      ...CONFIG,
      providers: [{ ...CONFIG.providers[0]!, availableModels: ["gpt-6-luna", "gpt-6.2-sol", "gpt-4o", "whisper-1"] }],
    });
    render(<ProvidersSection />);
    await openMenu("OpenAI");
    await userEvent.click(screen.getByRole("menuitem", { name: "Models…" }));
    const dialog = await screen.findByRole("dialog", { name: "OpenAI models" });
    expect(dialog).toHaveTextContent("3 models · 0 favorites · 0 hidden");
    expect(dialog).toHaveTextContent("Left out: 1 model OpenAI lists that can’t write text here");

    await userEvent.click(within(dialog).getByRole("switch", { name: "Show gpt-4o in the picker" }));
    expect(useAppStore.getState().settings.aiConfig.providers[0]!.hiddenModels).toEqual(["gpt-4o"]);
    expect(dialog).toHaveTextContent("3 models · 0 favorites · 1 hidden");

    await userEvent.type(within(dialog).getByLabelText("Model id to add"), "ft:gpt-6-luna:acme{Enter}");
    expect(useAppStore.getState().settings.aiConfig.providers[0]!.customModels).toEqual(["ft:gpt-6-luna:acme"]);
    expect(within(dialog).getByText("Added by you")).toBeInTheDocument();

    await userEvent.click(within(dialog).getByRole("button", { name: "Add GPT-6.2 Sol to favorites" }));
    expect(useAppStore.getState().settings.aiConfig.favorites).toEqual([
      { kind: "openai", label: "OpenAI", model: "gpt-6.2-sol" },
    ]);
  });

  it("shows a rejected key inline, saves nothing, and keeps the dialog open", async () => {
    fetchMock.mockResolvedValue({ ok: false, status: 401 } as Response);
    render(<ProvidersSection />);

    await userEvent.click(screen.getByRole("button", { name: "Connect OpenRouter" }));
    const dialog = screen.getByRole("dialog", { name: "Connect OpenRouter" });
    await userEvent.type(within(dialog).getByLabelText("API key"), "sk-bad");
    await userEvent.click(within(dialog).getByRole("button", { name: "Connect" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Key rejected. Check the key and try again.",
    );
    expect(within(dialog).getByRole("button", { name: "Try again" })).toBeEnabled();
    expect(useAppStore.getState().settings.aiConfig.providers).toHaveLength(2);
  });

  it("probes a local server as soon as Connect opens, and says when it isn't running", async () => {
    fetchMock.mockRejectedValue(new Error("Connection refused"));
    render(<ProvidersSection />);

    await userEvent.click(screen.getByRole("button", { name: "Connect Ollama" }));
    const dialog = screen.getByRole("dialog", { name: "Connect Ollama" });
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Can't reach 127.0.0.1:11434. Is Ollama running?",
    );
    expect(fetchMock.mock.calls[0]![0]).toBe("http://127.0.0.1:11434/v1/models");
    expect(useAppStore.getState().settings.aiConfig.providers).toHaveLength(2);
  });

  it("adds another account under a distinct name", async () => {
    fetchMock.mockResolvedValue(listed(["gpt-5"]));
    render(<ProvidersSection />);
    await openMenu("Work");
    await userEvent.click(screen.getByRole("menuitem", { name: "Add another account…" }));

    const dialog = screen.getByRole("dialog", { name: "Add another OpenAI account" });
    const name = within(dialog).getByLabelText("Account name");
    expect(name).toHaveValue("OpenAI (2)");
    await userEvent.clear(name);
    await userEvent.type(name, "Work");
    expect(within(dialog).getByText("Another OpenAI account already uses this name.")).toBeInTheDocument();
    await userEvent.clear(name);
    await userEvent.type(name, "Side project");
    await userEvent.type(within(dialog).getByLabelText("API key"), "sk-side");
    await userEvent.click(within(dialog).getByRole("button", { name: "Connect" }));
    await userEvent.click(await screen.findByRole("button", { name: "Done" }));

    const { aiConfig } = useAppStore.getState().settings;
    expect(aiConfig.providers.map((p) => p.label)).toEqual(["OpenAI", "Work", "Side project"]);
    expect(aiConfig.defaultModel).toEqual(WORK);
  });

  it("turning a provider off leaves its choices stored and Unavailable, never re-routed", async () => {
    render(<ProvidersSection />);
    await userEvent.click(screen.getByRole("switch", { name: "Use Work" }));

    expect(screen.getByRole("status", { name: "Work status" })).toHaveTextContent("Off");
    const { aiConfig, dictation } = useAppStore.getState().settings;
    expect(aiConfig.providers.find((p) => p.id === "p-work")).toMatchObject({
      enabled: false,
      apiKey: "sk-w",
      availableModels: ["gpt-5"],
    });
    expect(aiConfig.defaultModel).toEqual(WORK);
    expect(dictation.slots[0]!.model).toEqual(WORK);

    // Another enabled OpenAI provider serves the same model; it must not be used.
    for (const request of [
      { usage: "chat", override: null },
      { usage: "dictation", choice: "inherit" },
      { usage: "dictation", choice: WORK },
    ] as const) {
      expect(resolveModel(aiConfig, request)).toMatchObject({
        status: "unavailable",
        reason: "provider-off",
        ref: WORK,
      });
    }
  });

  it("Test re-lists models and shows a failure on the status line", async () => {
    fetchMock.mockRejectedValue(new Error("offline"));
    render(<ProvidersSection />);
    await openMenu("Work");
    await userEvent.click(screen.getByRole("menuitem", { name: "Test" }));

    await waitFor(() =>
      expect(screen.getByRole("status", { name: "Work status" })).toHaveTextContent(
        "Can't reach api.openai.com. Check the address and your connection.",
      ),
    );
    expect(useAppStore.getState().settings.aiConfig.providers[1]!.availableModels).toEqual(["gpt-5"]);
  });

  it("renaming keeps what a check brought while the dialog was open", async () => {
    render(<ProvidersSection />);
    await openMenu("Work");
    await userEvent.click(screen.getByRole("menuitem", { name: "Rename…" }));
    const name = screen.getByLabelText("Name");
    await userEvent.clear(name);
    await userEvent.type(name, "Office");
    const id = useAppStore.getState().settings.aiConfig.providers.find((p) => p.label === "Work")!.id;
    fetchMock.mockResolvedValue(listed(["gpt-6-luna"]));
    await act(() => checkProvider(id));
    await userEvent.click(screen.getByRole("button", { name: "Rename" }));

    expect(useAppStore.getState().settings.aiConfig.providers.find((p) => p.id === id)).toMatchObject({
      label: "Office",
      availableModels: ["gpt-6-luna"],
    });
  });

  it("renaming a provider moves this device's choices and favorites with it", async () => {
    const HOME = { kind: "openai" as const, label: "OpenAI", model: "gpt-5" };
    seed({ ...CONFIG, favorites: [WORK, HOME] });
    render(<ProvidersSection />);
    await openMenu("Work");
    await userEvent.click(screen.getByRole("menuitem", { name: "Rename…" }));
    const name = screen.getByLabelText("Name");
    await userEvent.clear(name);
    await userEvent.type(name, "Office");
    expect(screen.getByText("Model choices that use “Work” move to “Office”.")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Rename" }));

    const moved = { ...WORK, label: "Office" };
    const { aiConfig, dictation } = useAppStore.getState().settings;
    expect(aiConfig.defaultModel).toEqual(moved);
    expect(aiConfig.usageDefaults.dictation).toEqual(moved);
    expect(dictation.slots[0]!.model).toEqual(moved);
    expect(aiConfig.favorites).toEqual([moved, HOME]);
    await waitFor(() =>
      expect(moveMock).toHaveBeenCalledWith(
        expect.objectContaining({ kind: "openai", label: "Work" }),
        expect.objectContaining({ kind: "openai", label: "Office" }),
      ),
    );
  });

  it("refuses a name another provider of the same kind uses", async () => {
    render(<ProvidersSection />);
    await openMenu("Work");
    await userEvent.click(screen.getByRole("menuitem", { name: "Rename…" }));
    const name = screen.getByLabelText("Name");
    await userEvent.clear(name);
    await userEvent.type(name, "OpenAI");
    expect(screen.getByText("Another OpenAI provider already uses this name.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Rename" })).toBeDisabled();
  });

  it("removing a provider lists what becomes Unavailable and rewrites no choice", async () => {
    render(<ProvidersSection />);
    await openMenu("Work");
    await userEvent.click(screen.getByRole("menuitem", { name: "Remove…" }));
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText("Default model")).toBeInTheDocument();
    expect(within(dialog).getByText("Dictation AI rewrite")).toBeInTheDocument();
    expect(within(dialog).getByText("Dictation slot “Clean & Focus”")).toBeInTheDocument();
    await userEvent.click(within(dialog).getByRole("button", { name: "Remove" }));

    const { aiConfig, dictation } = useAppStore.getState().settings;
    expect(aiConfig.providers.map((p) => p.id)).toEqual(["p-home"]);
    expect(aiConfig.defaultModel).toEqual(WORK);
    expect(aiConfig.usageDefaults.dictation).toEqual(WORK);
    expect(dictation.slots[0]!.model).toEqual(WORK);
  });
});

describe("a removed provider's name", () => {
  const SERVER: ModelRef = { kind: "custom", label: "Custom server", model: "llama3" };
  const OPENAI: ModelRef = { kind: "openai", label: "OpenAI", model: "gpt-5" };

  /** One provider that `ref` names, used by the default, a slot and an insight. */
  function seedNamed(ref: ModelRef, baseUrl: string) {
    seed({
      providers: [
        { id: "old", kind: ref.kind, label: ref.label, baseUrl, apiKey: "k", enabled: true, availableModels: [ref.model] },
      ],
      defaultModel: ref,
      usageDefaults: { actions: "inherit", dictation: "inherit", insights: "inherit" },
    });
    const { settings, updateSettings } = useAppStore.getState();
    updateSettings({
      dictation: { ...settings.dictation, slots: [{ ...DEFAULT_DICTATION_SLOTS[1]!, model: ref }] },
      insights: { ...settings.insights, slots: [{ ...buildInsight("Recap"), model: ref }] },
    });
  }

  async function remove(label: string) {
    await openMenu(label);
    await userEvent.click(screen.getByRole("menuitem", { name: "Remove…" }));
    await userEvent.click(screen.getByRole("button", { name: "Remove" }));
  }

  async function connect(kindName: string, fields: { address?: string; key?: string }) {
    fetchMock.mockResolvedValue(listed(["llama3", "gpt-5"]));
    await userEvent.click(screen.getByRole("button", { name: `Connect ${kindName}` }));
    const dialog = screen.getByRole("dialog");
    if (fields.address) {
      const advanced = within(dialog).queryByRole("button", { name: "Advanced" });
      if (advanced) await userEvent.click(advanced);
      const address = within(dialog).getByLabelText("Address");
      await userEvent.clear(address);
      await userEvent.type(address, fields.address);
    }
    if (fields.key) await userEvent.type(within(dialog).getByLabelText(/^API key/), fields.key);
    await userEvent.click(within(dialog).getByRole("button", { name: "Connect" }));
    await screen.findByRole("dialog", { name: /^Use / });
  }

  const labels = () => useAppStore.getState().settings.aiConfig.providers.map((p) => p.label);

  function statuses() {
    const { aiConfig, dictation, insights } = useAppStore.getState().settings;
    return [
      resolveModel(aiConfig, { usage: "chat", override: null }).status,
      resolveModel(aiConfig, { usage: "dictation", choice: dictation.slots[0]!.model }).status,
      resolveModel(aiConfig, { usage: "insights", choice: insights.slots[0]!.model }).status,
    ];
  }
  const ALL_UNAVAILABLE = ["unavailable", "unavailable", "unavailable"];

  it("isn't given to a new custom server while choices still name it", async () => {
    seedNamed(SERVER, "http://10.0.0.5:8000/v1");
    render(<ProvidersSection />);
    await remove("Custom server");
    await connect("Custom server", { address: "https://api.example.com/v1", key: "k2" });

    expect(labels()).toEqual(["Custom server (2)"]);
    expect(statuses()).toEqual(ALL_UNAVAILABLE);
  });

  it("isn't given to a new provider while only a chat names it", async () => {
    seed({ ...CONFIG, providers: [], defaultModel: null });
    chatRefsMock.mockResolvedValue([SERVER]);
    render(<ProvidersSection />);
    await connect("Custom server", { address: "https://api.example.com/v1" });
    expect(labels()).toEqual(["Custom server (2)"]);
  });

  it("comes back with the same cloud provider at its own address", async () => {
    seedNamed(OPENAI, "https://api.openai.com/v1");
    render(<ProvidersSection />);
    await remove("OpenAI");
    expect(statuses()).toEqual(ALL_UNAVAILABLE);
    await connect("OpenAI", { key: "sk-new" });

    expect(labels()).toEqual(["OpenAI"]);
    expect(statuses()).toEqual(["ready", "ready", "ready"]);
  });

  it("isn't given to a cloud provider connected at an edited address", async () => {
    seedNamed(OPENAI, "https://api.openai.com/v1");
    render(<ProvidersSection />);
    await remove("OpenAI");
    await connect("OpenAI", { address: "https://proxy.example.com/v1", key: "k" });

    expect(labels()).toEqual(["OpenAI (2)"]);
    expect(statuses()).toEqual(ALL_UNAVAILABLE);
  });

  it("isn't given back when the removed cloud provider was at an edited address", async () => {
    seedNamed(OPENAI, "https://proxy.example.com/v1");
    render(<ProvidersSection />);
    await remove("OpenAI");
    await connect("OpenAI", { key: "sk-new" });

    expect(labels()).toEqual(["OpenAI (2)"]);
    expect(statuses()).toEqual(ALL_UNAVAILABLE);
  });

  // Opening Connect on a local server looks for it at its default address.
  it.each([
    ["ollama", "Ollama", "http://127.0.0.1:11434/v1"],
    ["lmstudio", "LM Studio", "http://127.0.0.1:1234/v1"],
    ["llamacpp", "llama.cpp", "http://127.0.0.1:8080/v1"],
  ] as const)("comes back with %s at its default address", async (kind, label, address) => {
    seedNamed({ kind, label, model: "llama3" }, address);
    render(<ProvidersSection />);
    await remove(label);
    expect(statuses()).toEqual(ALL_UNAVAILABLE);
    fetchMock.mockResolvedValue(listed(["llama3"]));
    await userEvent.click(screen.getByRole("button", { name: `Connect ${label}` }));
    await screen.findByRole("dialog", { name: /^Use / });

    expect(labels()).toEqual([label]);
    expect(statuses()).toEqual(["ready", "ready", "ready"]);
  });

  it("isn't given back when the removed local server was at another address", async () => {
    seedNamed({ kind: "ollama", label: "Ollama", model: "llama3" }, "http://10.0.0.5:11434/v1");
    render(<ProvidersSection />);
    await remove("Ollama");
    fetchMock.mockResolvedValue(listed(["llama3"]));
    await userEvent.click(screen.getByRole("button", { name: "Connect Ollama" }));
    await screen.findByRole("dialog", { name: /^Use / });

    expect(labels()).toEqual(["Ollama (2)"]);
    expect(statuses()).toEqual(ALL_UNAVAILABLE);
  });

  it("isn't given to a local server connected at another address", async () => {
    seedNamed({ kind: "ollama", label: "Ollama", model: "llama3" }, "http://127.0.0.1:11434/v1");
    render(<ProvidersSection />);
    await remove("Ollama");
    fetchMock.mockRejectedValueOnce(new Error("refused")).mockResolvedValue(listed(["llama3"]));
    await userEvent.click(screen.getByRole("button", { name: "Connect Ollama" }));
    const again = await screen.findByRole("button", { name: "Try again" });
    await userEvent.click(screen.getByRole("button", { name: "Advanced" }));
    await userEvent.clear(screen.getByLabelText("Address"));
    await userEvent.type(screen.getByLabelText("Address"), "http://10.0.0.5:11434/v1");
    await userEvent.click(again);
    await screen.findByRole("dialog", { name: /^Use / });

    expect(labels()).toEqual(["Ollama (2)"]);
    expect(statuses()).toEqual(ALL_UNAVAILABLE);
  });

  it("can't be taken by renaming another provider", async () => {
    seedNamed(SERVER, "http://10.0.0.5:8000/v1");
    const { settings, updateSettings } = useAppStore.getState();
    const other = { ...settings.aiConfig.providers[0]!, id: "other", label: "Other" };
    updateSettings({ aiConfig: { ...settings.aiConfig, providers: [other] } });
    render(<ProvidersSection />);
    await openMenu("Other");
    await userEvent.click(screen.getByRole("menuitem", { name: "Rename…" }));
    const name = screen.getByLabelText("Name");
    await userEvent.clear(name);
    await userEvent.type(name, "Custom server");

    expect(
      screen.getByText("Model choices still use this name for a provider you removed."),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Rename" })).toBeDisabled();
  });
});
