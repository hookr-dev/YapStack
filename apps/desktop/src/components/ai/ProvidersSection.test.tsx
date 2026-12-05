import { render, screen, waitFor, within } from "@testing-library/react";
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

const { moveMock, fetchMock } = vi.hoisted(() => ({ moveMock: vi.fn(), fetchMock: vi.fn() }));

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
vi.mock("@/lib/db", async () => {
  const actual = await vi.importActual<typeof import("@/lib/db")>("@/lib/db");
  return { ...actual, moveChatContextModelRefs: moveMock };
});

import { DEFAULT_DICTATION_SLOTS, useAppStore } from "@/stores/appStore";
import { resolveModel } from "@/lib/ai-config";
import { ProvidersSection } from "./ProvidersSection";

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
  seed();
});

describe("Providers list", () => {
  it("shows every kind, with Connect on the ones that have no provider", () => {
    render(<ProvidersSection />);
    for (const name of ["Ollama", "LM Studio", "llama.cpp", "OpenRouter", "Custom server"]) {
      expect(screen.getByRole("button", { name: `Connect ${name}` })).toBeInTheDocument();
    }
    expect(screen.queryByRole("button", { name: "Connect OpenAI" })).not.toBeInTheDocument();
    expect(screen.getAllByText("On this computer")).toHaveLength(3);
    expect(screen.getByText("Sent to OpenRouter")).toBeInTheDocument();
    expect(screen.getByRole("status", { name: "Work status" })).toHaveTextContent(
      "Sent to Work·Connected · 1 model",
    );
  });

  it("connects a cloud provider by listing its models, then sets the default model", async () => {
    seed({ ...CONFIG, providers: [], defaultModel: null });
    fetchMock.mockResolvedValue(listed(["openai/gpt-5.4-mini", "anthropic/claude-haiku-4.5"]));
    render(<ProvidersSection />);

    await userEvent.click(screen.getByRole("button", { name: "Connect OpenRouter" }));
    const dialog = screen.getByRole("dialog", { name: "Connect OpenRouter" });
    const connect = within(dialog).getByRole("button", { name: "Connect" });
    expect(connect).toBeDisabled();
    await userEvent.type(within(dialog).getByLabelText("API key"), "sk-or");
    await userEvent.click(connect);

    expect(fetchMock.mock.calls[0]![0]).toBe("https://openrouter.ai/api/v1/models");
    const useIt = await screen.findByRole("dialog", { name: "Use OpenRouter" });
    expect(useIt).toHaveTextContent("OpenRouter is connected and lists 2 models.");
    expect(within(useIt).getByRole("button", { name: /^Default model: anthropic\/claude-haiku-4\.5/ }))
      .toBeInTheDocument();
    await userEvent.click(within(useIt).getByRole("button", { name: "Done" }));

    const { aiConfig } = useAppStore.getState().settings;
    expect(aiConfig.providers).toEqual([
      expect.objectContaining({ kind: "openrouter", label: "OpenRouter", apiKey: "sk-or", enabled: true }),
    ]);
    expect(aiConfig.defaultModel).toEqual({
      kind: "openrouter",
      label: "OpenRouter",
      model: "anthropic/claude-haiku-4.5",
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
    fetchMock.mockResolvedValue(listed(["gpt-5.4-mini"]));
    render(<ProvidersSection />);
    await userEvent.click(screen.getByRole("button", { name: "Connect OpenAI" }));
    await userEvent.type(screen.getByLabelText("API key"), "sk-1");
    await userEvent.click(screen.getByRole("button", { name: "Connect" }));

    const consent = await screen.findByRole("switch", {
      name: /Use this model for dictation AI rewrite \(Clean & Focus, Engineer\)/,
    });
    expect(consent).not.toBeChecked();
    await userEvent.click(screen.getByRole("button", { name: "Done" }));

    const { aiConfig, dictation } = useAppStore.getState().settings;
    expect(aiConfig.defaultModel).toEqual({ kind: "openai", label: "OpenAI", model: "gpt-5.4-mini" });
    expect(dictation.slots.map((slot) => slot.model)).toEqual(["off", "off", "off"]);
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

  it("renaming a provider moves this device's choices with it", async () => {
    render(<ProvidersSection />);
    await openMenu("Work");
    await userEvent.click(screen.getByRole("menuitem", { name: "Rename…" }));
    const name = screen.getByLabelText("Name");
    await userEvent.clear(name);
    await userEvent.type(name, "Office");
    expect(screen.getByText("Model choices on this computer that use “Work” move to “Office”.")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Rename" }));

    const moved = { ...WORK, label: "Office" };
    const { aiConfig, dictation } = useAppStore.getState().settings;
    expect(aiConfig.defaultModel).toEqual(moved);
    expect(aiConfig.usageDefaults.dictation).toEqual(moved);
    expect(dictation.slots[0]!.model).toEqual(moved);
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
