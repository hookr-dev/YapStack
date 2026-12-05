import { render, screen, within } from "@testing-library/react";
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
import type { AIConfig, ModelRef } from "@/lib/ai";
import { OPENAI_LIKE_MODELS } from "@/test/fixtures/openai-like-models";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

import { useAppStore } from "@/stores/appStore";
import { ModelPicker } from "./ModelPicker";

const MINI: ModelRef = { kind: "openai", label: "OpenAI", model: "gpt-6-luna" };
const LLAMA: ModelRef = { kind: "ollama", label: "Ollama", model: "llama3.1:8b" };

const CONFIG: AIConfig = {
  providers: [
    {
      id: "p-cloud",
      kind: "openai",
      label: "OpenAI",
      baseUrl: "https://api.openai.com/v1",
      apiKey: "sk-x",
      enabled: true,
      availableModels: OPENAI_LIKE_MODELS,
    },
    {
      id: "p-local",
      kind: "ollama",
      label: "Ollama",
      baseUrl: "http://localhost:11434/v1",
      apiKey: "",
      enabled: true,
      availableModels: ["llama3.1:8b", "nomic-embed-text:latest"],
    },
  ],
  defaultModel: MINI,
  usageDefaults: { actions: "inherit", dictation: "inherit", insights: "inherit" },
};

function seed(patch: Partial<AIConfig> = {}) {
  useAppStore.setState((s) => ({ settings: { ...s.settings, aiConfig: { ...CONFIG, ...patch } } }));
}

beforeEach(() => {
  Element.prototype.scrollIntoView = vi.fn();
  seed();
});

const trigger = () => screen.getByRole("button", { name: /^Slot model:/ });
async function open() {
  await userEvent.click(trigger());
  return screen.findByRole("listbox");
}
const optionNames = (list: HTMLElement) =>
  within(list).getAllByRole("option").map((o) => o.getAttribute("aria-label") ?? o.textContent);

describe("ModelPicker", () => {
  it("opens on the current provider with its recommended models up front, and folds the rest", async () => {
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={MINI} onChange={vi.fn()} />);
    expect(trigger()).toHaveTextContent("GPT-6 Luna");
    const list = await open();
    expect(screen.getByRole("button", { name: "OpenAI · Connected" })).toHaveAttribute("aria-pressed", "true");
    expect(within(list).getByText("Sent to OpenAI")).toBeInTheDocument();
    expect(optionNames(list)).toEqual([
      "GPT-6 Luna (gpt-6-luna)",
      "GPT-6.1 Terra (gpt-6.1-terra)",
      "GPT-6.2 Sol (gpt-6.2-sol)",
      "GPT-6.2 Astra (gpt-6.2-astra)",
      expect.stringMatching(/^More models\d+$/),
      expect.stringMatching(/^Older models\d+$/),
    ]);

    await userEvent.click(within(list).getByRole("option", { name: /^Older models/ }));
    const older = optionNames(list);
    // Newest first: a 5.x family before 4o, a later snapshot before an earlier one.
    expect(older.indexOf("gpt-5.2")).toBeLessThan(older.indexOf("gpt-4o-2024-08-06"));
    expect(older.indexOf("gpt-4o-2024-11-20")).toBeLessThan(older.indexOf("gpt-4o-2024-08-06"));
    // Never offered: models that can't write text here.
    for (const id of ["text-embedding-3-small", "tts-1", "whisper-1", "dall-e-3", "omni-moderation-latest", "gpt-5.4-codex", "gpt-5.5-pro"]) {
      expect(older).not.toContain(id);
    }
  });

  it("searches every provider at once, best match first, and offers the typed text as a model id", async () => {
    const onChange = vi.fn();
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={MINI} onChange={onChange} />);
    await open();
    await userEvent.keyboard("llama");
    const list = screen.getByRole("listbox");
    expect(optionNames(list)[0]).toBe("llama3.1:8b");
    expect(within(list).queryByRole("option", { name: /nomic-embed/ })).toBeNull();

    await userEvent.clear(screen.getByPlaceholderText("Search all models or type a model id"));
    await userEvent.keyboard("llama3.2");
    expect(optionNames(screen.getByRole("listbox"))).toEqual([
      "Use “llama3.2” on OpenAI",
      "Use “llama3.2” on Ollama",
    ]);
    await userEvent.click(screen.getByRole("option", { name: "Use “llama3.2” on Ollama" }));
    expect(onChange).toHaveBeenCalledWith({ ...LLAMA, model: "llama3.2" });
  });

  it("stars a model without picking it, and opens on Favorites next time", async () => {
    const onChange = vi.fn();
    const { unmount } = render(<ModelPicker ariaLabel="Slot model" modes="none" value={MINI} onChange={onChange} />);
    await open();
    await userEvent.click(screen.getByRole("button", { name: "Add GPT-6.2 Sol to favorites" }));
    expect(onChange).not.toHaveBeenCalled();
    expect(useAppStore.getState().settings.aiConfig.favorites).toEqual([{ ...MINI, model: "gpt-6.2-sol" }]);
    unmount();

    render(<ModelPicker ariaLabel="Slot model" modes="none" value={MINI} onChange={onChange} />);
    const list = await open();
    expect(screen.getByRole("button", { name: "Favorites" })).toHaveAttribute("aria-pressed", "true");
    expect(optionNames(list)).toEqual(["GPT-6.2 Sol (gpt-6.2-sol)"]);
    await userEvent.click(within(list).getByRole("option", { name: "GPT-6.2 Sol (gpt-6.2-sol)" }));
    expect(onChange).toHaveBeenCalledWith({ ...MINI, model: "gpt-6.2-sol" });
  });

  it("keeps a favorite whose provider is off, as Unavailable and not pickable", async () => {
    seed({
      favorites: [LLAMA, { ...MINI, model: "gpt-6.2-sol" }],
      providers: CONFIG.providers.map((p) => (p.id === "p-local" ? { ...p, enabled: false } : p)),
    });
    const onChange = vi.fn();
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={MINI} onChange={onChange} />);
    const list = await open();
    const gone = within(list).getByRole("option", { name: "llama3.1:8b, Unavailable" });
    expect(gone).toHaveAttribute("aria-disabled", "true");
    await userEvent.click(gone);
    expect(onChange).not.toHaveBeenCalled();
  });

  it("offers only the modes its host can store", async () => {
    const onChange = vi.fn();
    const { unmount } = render(
      <ModelPicker
        ariaLabel="Slot model"
        modes="off-or-inherit"
        value="off"
        inheritTarget={CONFIG.defaultModel}
        onChange={onChange}
      />,
    );
    expect(trigger()).toHaveTextContent("Off");
    await open();
    expect(screen.getByRole("option", { name: /Use default \(GPT-6 Luna\)/ })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("option", { name: /Off — no AI rewrite/ }));
    expect(onChange).toHaveBeenCalledWith("off");
    unmount();

    render(<ModelPicker ariaLabel="Slot model" modes="inherit" value="inherit" inheritTarget={null} onChange={vi.fn()} />);
    expect(trigger()).toHaveTextContent("Default · not set");
    await open();
    expect(screen.queryByRole("option", { name: /Off/ })).toBeNull();
  });

  it("keeps a choice whose provider is gone and shows it as Unavailable", async () => {
    const onChange = vi.fn();
    const gone: ModelRef = { kind: "openai", label: "OpenAI (work)", model: "gpt-work" };
    render(<ModelPicker ariaLabel="Slot model" modes="inherit" value={gone} onChange={onChange} />);
    expect(trigger()).toHaveTextContent("gpt-work· Unavailable");
    expect(trigger()).toHaveAccessibleName(/^Slot model: gpt-work, unavailable/);
    await open();
    expect(screen.getByRole("note")).toHaveTextContent("Needs a model on this device");
    expect(onChange).not.toHaveBeenCalled();
  });

  it("shows a choice whose provider is off as Unavailable, with a way to set it up", async () => {
    seed({ providers: CONFIG.providers.map((p) => (p.id === "p-cloud" ? { ...p, enabled: false } : p)) });
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={MINI} onChange={vi.fn()} />);
    expect(trigger()).toHaveTextContent("GPT-6 Luna· Unavailable");
    const list = await open();
    expect(screen.getByRole("note")).toHaveTextContent("OpenAI is off. Turn it on, or pick a model below.");
    expect(optionNames(list)).toEqual(["OpenAI is offSet up OpenAI"]);
  });

  it("keeps a stored model the provider doesn't list in view, marked Not listed", async () => {
    const custom: ModelRef = { ...MINI, model: "ft:gpt-6-luna:acme" };
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={custom} onChange={vi.fn()} />);
    expect(trigger()).not.toHaveTextContent("Unavailable");
    const list = await open();
    expect(optionNames(list)[0]).toBe("ft:gpt-6-luna:acme, Not listed");
  });

  it("leaves hidden models out of the list and out of search", async () => {
    seed({ providers: CONFIG.providers.map((p) => (p.id === "p-cloud" ? { ...p, hiddenModels: ["gpt-6.1-terra"] } : p)) });
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={MINI} onChange={vi.fn()} />);
    const list = await open();
    expect(optionNames(list)).not.toContain("GPT-6.1 Terra (gpt-6.1-terra)");
    await userEvent.keyboard("terra");
    expect(within(screen.getByRole("listbox")).queryByRole("option", { name: /GPT-6.1 Terra/ })).toBeNull();
  });

  it("says what the rail's red dot means, in words", async () => {
    seed({
      providers: CONFIG.providers.map((p) =>
        p.id === "p-local" ? { ...p, fetchError: "Can't reach localhost:11434. Is Ollama running?" } : p,
      ),
    });
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={MINI} onChange={vi.fn()} />);
    await open();
    const ollama = screen.getByRole("button", {
      name: "Ollama · Can't reach localhost:11434. Is Ollama running?, needs attention",
    });
    expect(within(ollama).getByRole("img", { name: "needs attention" })).toHaveClass("bg-destructive");
  });
});
