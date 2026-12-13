import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { ModelListError, type AIConfig, type ModelRef, type Provider } from "@/lib/ai";
import { OPENAI_LIKE_MODELS } from "@/test/fixtures/openai-like-models";

const { listMock } = vi.hoisted(() => ({ listMock: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@/lib/ai", async () => {
  const actual = await vi.importActual<typeof import("@/lib/ai")>("@/lib/ai");
  return { ...actual, fetchModelList: listMock };
});

import { useAppStore } from "@/stores/appStore";
import { ModelPicker } from "./ModelPicker";

const MINI: ModelRef = { kind: "openai", label: "OpenAI", model: "gpt-6-luna" };
const LLAMA: ModelRef = { kind: "ollama", label: "Ollama", model: "llama3.1:8b" };

const CHECKED_NOW = new Date().toISOString();
const CHECKED_LONG_AGO = "2026-09-14T09:00:00.000Z";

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
      fetchedAt: CHECKED_NOW,
    },
    {
      id: "p-local",
      kind: "ollama",
      label: "Ollama",
      baseUrl: "http://localhost:11434/v1",
      apiKey: "",
      enabled: true,
      availableModels: ["llama3.1:8b", "nomic-embed-text:latest"],
      fetchedAt: CHECKED_NOW,
    },
  ],
  defaultModel: MINI,
  usageDefaults: { actions: "inherit", dictation: "inherit", insights: "inherit" },
};

function seed(patch: Partial<AIConfig> = {}) {
  useAppStore.setState((s) => ({ settings: { ...s.settings, aiConfig: { ...CONFIG, ...patch } } }));
}

/** Seed with OpenAI changed. */
const seedOpenAI = (provider: Partial<Provider>, patch: Partial<AIConfig> = {}) =>
  seed({ ...patch, providers: CONFIG.providers.map((p) => (p.id === "p-cloud" ? { ...p, ...provider } : p)) });

beforeEach(() => {
  listMock.mockReset();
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
  it("names the full model and where it runs on hover, so a truncated name can still be read", () => {
    render(<ModelPicker ariaLabel="Insight model" variant="field" modes="inherit" value={LLAMA} onChange={() => {}} />);
    const field = screen.getByRole("button", { name: /^Insight model:/ });
    expect(field.getAttribute("title")).toMatch(/^llama3\.1:8b · /);
  });

  it("mutes a followed default that has no model yet, like Off", () => {
    render(
      <ModelPicker ariaLabel="Insight model" variant="field" modes="inherit" value="inherit" inheritTarget={null} onChange={() => {}} />,
    );
    const field = screen.getByRole("button", { name: /^Insight model:/ });
    expect(field).toHaveTextContent("Default · not set");
    expect(field).toHaveClass("text-muted-foreground");
  });

  it("shows a followed default as “Default · <model>”", () => {
    render(
      <ModelPicker
        ariaLabel="Insight model"
        variant="field"
        modes="inherit"
        value="inherit"
        inheritTarget={CONFIG.defaultModel}
        onChange={() => {}}
      />,
    );
    expect(screen.getByRole("button", { name: /^Insight model:/ })).toHaveTextContent("Default · GPT-6 Luna");
  });

  it("opens on the current provider with its recommended models up front, and folds the rest", async () => {
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={MINI} onChange={vi.fn()} />);
    expect(trigger()).toHaveTextContent("GPT-6 Luna");
    const list = await open();
    expect(screen.getByRole("button", { name: "OpenAI · Connected" })).toHaveAttribute("aria-pressed", "true");
    expect(within(list).getByText("Sent to OpenAI")).toBeInTheDocument();
    expect(optionNames(list)).toEqual([
      "GPT-6 Luna (gpt-6-luna), Fast",
      "GPT-6.1 Terra (gpt-6.1-terra), Balanced",
      "GPT-6.2 Sol (gpt-6.2-sol), More capable",
      "GPT-6.2 Astra (gpt-6.2-astra), Most capable",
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
    expect(optionNames(list)).toEqual(["GPT-6 Luna (gpt-6-luna), Fast", "GPT-6.2 Sol (gpt-6.2-sol), More capable"]);
    await userEvent.click(within(list).getByRole("option", { name: /^GPT-6.2 Sol/ }));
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
    expect(screen.getByRole("note")).toHaveTextContent("Pick a model below.");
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
    expect(within(list).queryByRole("option", { name: /GPT-6.1 Terra/ })).toBeNull();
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

  it("keeps a current choice from a collapsed group at the top, once", async () => {
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={{ ...MINI, model: "gpt-5.2" }} onChange={vi.fn()} />);
    const list = await open();
    expect(optionNames(list)[0]).toBe("gpt-5.2");
    await userEvent.click(within(list).getByRole("option", { name: /^Older models/ }));
    expect(optionNames(list).filter((n) => n === "gpt-5.2")).toHaveLength(1);
  });

  it("remembers picks, and the model a pick replaced, as Recent", async () => {
    const onChange = vi.fn();
    const old: ModelRef = { ...MINI, model: "gpt-5.2" };
    const { rerender } = render(<ModelPicker ariaLabel="Slot model" modes="none" value={old} onChange={onChange} />);
    await open();
    await userEvent.click(screen.getByRole("option", { name: /^GPT-6 Luna/ }));
    expect(onChange).toHaveBeenCalledWith(MINI);
    expect(useAppStore.getState().settings.aiConfig.recents).toEqual([MINI, old]);

    rerender(<ModelPicker ariaLabel="Slot model" modes="none" value={MINI} onChange={onChange} />);
    const list = await open();
    expect(within(within(list).getByRole("group", { name: "Recent" })).getAllByRole("option")).toHaveLength(1);
    expect(optionNames(list)[0]).toBe("gpt-5.2");
  });

  it("heads stand-ins Newest available, and folds nothing for a provider with five models or fewer", async () => {
    seedOpenAI({ availableModels: ["gpt-5.5", "gpt-5.4", "gpt-5.4-mini", "gpt-5.2", "gpt-4o", "chat-latest"] });
    const { unmount } = render(<ModelPicker ariaLabel="Slot model" modes="none" value={null} onChange={vi.fn()} />);
    let list = await open();
    expect(within(list).queryByRole("group", { name: "Recommended" })).toBeNull();
    const newest = within(list).getByRole("group", { name: "Newest available" });
    expect(within(newest).getAllByRole("option").map((o) => o.getAttribute("aria-label"))).toEqual(["gpt-5.5", "gpt-5.4", "gpt-5.2"]);
    unmount();

    seedOpenAI({ availableModels: ["gpt-5.5", "gpt-5.4", "gpt-4o", "gpt-4o-2024-08-06", "chat-latest"] });
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={null} onChange={vi.fn()} />);
    list = await open();
    expect(optionNames(list)).toHaveLength(5);
    expect(within(list).queryByRole("option", { name: /models\d+$/ })).toBeNull();
  });

  it("says when a provider lists no text models, and offers Refresh and adding an id", async () => {
    seedOpenAI({ availableModels: ["whisper-1"] });
    listMock.mockResolvedValue(["whisper-1", "gpt-6-luna"]);
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={null} onChange={vi.fn()} />);
    const list = await open();
    expect(list).toHaveTextContent("OpenAI lists no text models.");
    expect(within(list).getByRole("button", { name: "Add a model id" })).toBeInTheDocument();
    await userEvent.click(within(list).getByRole("button", { name: "Refresh" }));
    expect(await within(list).findByRole("option", { name: /^GPT-6 Luna/ })).toBeInTheDocument();
  });

  describe("pressing Enter on a control runs it and picks nothing", () => {
    const onChange = vi.fn();
    beforeEach(() => onChange.mockReset());

    async function pressEnter(name: string | RegExp) {
      const button = await screen.findByRole("button", { name });
      button.focus();
      expect(button).toHaveFocus();
      await userEvent.keyboard("{Enter}");
    }
    const show = async () => {
      render(<ModelPicker ariaLabel="Slot model" modes="none" value={null} onChange={onChange} />);
      return open();
    };
    afterEach(() => expect(onChange).not.toHaveBeenCalled());

    it("Show updates", async () => {
      seedOpenAI({ availableModels: ["gpt-5.6-luna"], fetchedAt: CHECKED_LONG_AGO });
      listMock.mockResolvedValue(["gpt-6-luna"]);
      const list = await show();
      await pressEnter("Show updates");
      expect(optionNames(list)).toEqual(["GPT-6 Luna (gpt-6-luna), Fast"]);
    });

    it("Check failed", async () => {
      seedOpenAI({ availableModels: ["gpt-5.6-luna"], fetchedAt: CHECKED_LONG_AGO });
      listMock.mockRejectedValue(new ModelListError("key-rejected", "HTTP 401"));
      const list = await show();
      await pressEnter("Check failed");
      expect(list).toHaveTextContent("Last check failed");
    });

    it("the refresh button, which keeps focus while it checks", async () => {
      let answer!: (models: string[]) => void;
      listMock.mockReturnValue(new Promise<string[]>((resolve) => (answer = resolve)));
      await show();
      await pressEnter("Refresh OpenAI models");
      expect(screen.getByRole("button", { name: "Checking OpenAI" })).toHaveFocus();
      await userEvent.keyboard("{Enter}");
      expect(listMock).toHaveBeenCalledTimes(1);
      await act(async () => answer(["gpt-6-luna"]));
      expect(screen.getByRole("button", { name: "Refresh OpenAI models" })).toHaveFocus();
    });

    it("Models…", async () => {
      await show();
      await pressEnter("Models…");
      expect(await screen.findByRole("dialog", { name: /OpenAI/ })).toBeInTheDocument();
    });

    it("the empty pane's Refresh", async () => {
      seedOpenAI({ availableModels: ["whisper-1"] });
      listMock.mockResolvedValue(["gpt-6-luna"]);
      const list = await show();
      await pressEnter("Refresh");
      expect(await within(list).findByRole("option", { name: /^GPT-6 Luna/ })).toBeInTheDocument();
    });

    it("the empty pane's Add a model id", async () => {
      seedOpenAI({ availableModels: ["whisper-1"] });
      await show();
      await pressEnter("Add a model id");
      expect(await screen.findByRole("dialog", { name: /OpenAI/ })).toBeInTheDocument();
    });

    it("Connect one, with no providers", async () => {
      seed({ providers: [], defaultModel: null });
      await show();
      await pressEnter("Connect one to choose a model");
      expect(useAppStore.getState().currentView).toBe("settings");
    });

    it("a favorite star", async () => {
      await show();
      await pressEnter("Add GPT-6.2 Sol to favorites");
      expect(useAppStore.getState().settings.aiConfig.favorites).toEqual([{ ...MINI, model: "gpt-6.2-sol" }]);
    });

    it("a rail button", async () => {
      await show();
      await pressEnter("Ollama · Connected");
      expect(optionNames(screen.getByRole("listbox"))).toEqual(["llama3.1:8b"]);
    });

    it("a highlighted fold header", async () => {
      const list = await show();
      await userEvent.keyboard("{ArrowUp}");
      const older = within(list).getByRole("option", { name: /^Older models/ });
      expect(older).toHaveAttribute("data-selected", "true");
      await userEvent.keyboard("{Enter}");
      expect(older).toHaveAttribute("aria-expanded", "true");
    });
  });

  describe("when it opens on a list over a day old", () => {
    const STALE = { availableModels: ["gpt-5.6-luna", "gpt-5.6-sol"], fetchedAt: CHECKED_LONG_AGO };

    it("refreshes in the background without moving the rows until asked", async () => {
      let answer!: (models: string[]) => void;
      listMock.mockReturnValue(new Promise<string[]>((resolve) => (answer = resolve)));
      seedOpenAI(STALE);
      const onChange = vi.fn();
      render(<ModelPicker ariaLabel="Slot model" modes="none" value={null} onChange={onChange} />);
      const list = await open();
      expect(listMock.mock.calls).toEqual([["openai", "https://api.openai.com/v1", "sk-x"]]);
      const before = ["GPT-5.6 Luna (gpt-5.6-luna), Fast", "GPT-5.6 Sol (gpt-5.6-sol), More capable"];
      expect(optionNames(list)).toEqual(before);
      expect(screen.getByRole("button", { name: "Checking OpenAI" })).toHaveAttribute("aria-disabled", "true");
      expect(screen.getByRole("status")).toBeEmptyDOMElement();

      await act(async () => answer(["gpt-6-luna", "gpt-5.6-luna", "gpt-5.6-sol"]));
      expect(optionNames(list)).toEqual(before);
      expect(screen.getByRole("status")).toHaveTextContent("OpenAI models checked.");
      await userEvent.click(screen.getByRole("button", { name: "Show updates" }));
      expect(optionNames(list)).toEqual(["GPT-6 Luna (gpt-6-luna), Fast", before[1], "GPT-5.6 Luna (gpt-5.6-luna)"]);
      expect(onChange).not.toHaveBeenCalled();
    });

    it("never changes a stored choice when a newer version arrives", async () => {
      listMock.mockResolvedValue(["gpt-6-luna", "gpt-5.6-luna"]);
      const stored: ModelRef = { ...MINI, model: "gpt-5.6-luna" };
      seedOpenAI(STALE, { defaultModel: stored, favorites: [] });
      const onChange = vi.fn();
      render(<ModelPicker ariaLabel="Slot model" modes="none" value={stored} onChange={onChange} />);
      await open();
      await userEvent.click(await screen.findByRole("button", { name: "Show updates" }));
      expect(onChange).not.toHaveBeenCalled();
      expect(useAppStore.getState().settings.aiConfig.defaultModel).toEqual(stored);
    });

    it("keeps the old list when the check fails, and says so", async () => {
      listMock.mockRejectedValue(new ModelListError("key-rejected", "HTTP 401"));
      seedOpenAI(STALE);
      render(<ModelPicker ariaLabel="Slot model" modes="none" value={null} onChange={vi.fn()} />);
      const list = await open();
      const failed = await screen.findByRole("button", { name: "Check failed" });
      expect(screen.getByRole("status")).toHaveTextContent("OpenAI check failed.");
      expect(optionNames(list)).toHaveLength(2);
      expect(screen.getByRole("button", { name: /^OpenAI · .*needs attention$/ })).toBeInTheDocument();
      await userEvent.click(failed);
      expect(list).toHaveTextContent("Last check failed");
      expect(optionNames(list)).toHaveLength(3);

      await userEvent.keyboard("{Escape}");
      await waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
      await open();
      expect(listMock).toHaveBeenCalledTimes(1);
    });
  });
});
