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

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

import { useAppStore } from "@/stores/appStore";
import { ModelPicker } from "./ModelPicker";

const CONFIG: AIConfig = {
  providers: [
    {
      id: "p-cloud",
      kind: "openai",
      label: "OpenAI",
      baseUrl: "https://api.openai.com/v1",
      apiKey: "sk-x", enabled: true,
      availableModels: ["gpt-5.4-mini", "gpt-5.4"],
    },
    {
      id: "p-local",
      kind: "custom",
      label: "Ollama",
      baseUrl: "http://localhost:11434/v1",
      apiKey: "", enabled: true,
      availableModels: ["llama3.1:8b"],
    },
  ],
  defaultModel: { kind: "openai", label: "OpenAI", model: "gpt-5.4-mini" },
  usageDefaults: { actions: "inherit", dictation: "inherit", insights: "inherit" },
};

beforeEach(() => {
  Element.prototype.scrollIntoView = vi.fn();
  useAppStore.setState((s) => ({ settings: { ...s.settings, aiConfig: CONFIG } }));
});

async function open() {
  await userEvent.click(screen.getByRole("button", { name: /^Slot model:/ }));
  return screen.findByRole("listbox");
}

describe("ModelPicker", () => {
  it("names the full model and where it runs on hover, so a truncated name can still be read", () => {
    const local: ModelRef = { kind: "custom", label: "Ollama", model: "llama3.1:8b" };
    render(
      <ModelPicker ariaLabel="Insight model" variant="field" modes="inherit" value={local} onChange={() => {}} />,
    );
    const trigger = screen.getByRole("button", { name: /^Insight model:/ });
    expect(trigger.getAttribute("title")).toMatch(/^llama3\.1:8b · /);
  });

  it("keeps the field trigger at the 14px settings text; item editors shrink it themselves", () => {
    render(<ModelPicker ariaLabel="Insight model" variant="field" modes="none" value={null} onChange={() => {}} />);
    expect(screen.getByRole("button", { name: /^Insight model:/ }).className).toMatch(/(^|\s)text-body(\s|$)/);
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
    expect(screen.getByRole("button", { name: /^Insight model:/ })).toHaveTextContent("Default · gpt-5.4-mini");
  });

  it("groups models by provider and says where each provider's requests go", async () => {
    render(
      <ModelPicker ariaLabel="Slot model" modes="none" value={null} onChange={vi.fn()} />,
    );
    const list = await open();
    expect(within(list).getByText("On this computer")).toBeInTheDocument();
    expect(within(list).getByText("Sent to OpenAI")).toBeInTheDocument();
    expect(within(list).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "gpt-5.4-mini",
      "gpt-5.4",
      "llama3.1:8b",
    ]);
  });

  it("filters as you type and offers the typed text as a custom model id", async () => {
    const onChange = vi.fn();
    render(<ModelPicker ariaLabel="Slot model" modes="none" value={null} onChange={onChange} />);
    await open();
    await userEvent.keyboard("llama3.2");
    const options = screen.getAllByRole("option").map((o) => o.textContent);
    expect(options).toEqual([
      "Use “llama3.2” as the model id",
      "Use “llama3.2” as the model id",
    ]);
    await userEvent.click(screen.getAllByRole("option")[1]!);
    expect(onChange).toHaveBeenCalledWith({ kind: "custom", label: "Ollama", model: "llama3.2" });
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
    expect(screen.getByRole("button", { name: /^Slot model:/ })).toHaveTextContent("Off");
    await open();
    expect(screen.getByRole("option", { name: /Use default \(gpt-5.4-mini\)/ })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("option", { name: /Off — no AI rewrite/ }));
    expect(onChange).toHaveBeenCalledWith("off");
    unmount();

    render(<ModelPicker ariaLabel="Slot model" modes="inherit" value="inherit" inheritTarget={null} onChange={vi.fn()} />);
    expect(screen.getByRole("button", { name: /^Slot model:/ })).toHaveTextContent("Default · not set");
    await open();
    expect(screen.queryByRole("option", { name: /Off/ })).toBeNull();
  });

  it("keeps a choice whose provider is gone and shows it as Unavailable", async () => {
    const onChange = vi.fn();
    const gone: ModelRef = { kind: "openai", label: "OpenAI (work)", model: "gpt-work" };
    render(<ModelPicker ariaLabel="Slot model" modes="inherit" value={gone} onChange={onChange} />);
    const trigger = screen.getByRole("button", { name: /^Slot model:/ });
    expect(trigger).toHaveTextContent("gpt-work· Unavailable");
    await open();
    expect(screen.getByRole("note")).toHaveTextContent("Needs a model on this device");
    expect(trigger).toHaveAccessibleName(/^Slot model: gpt-work, unavailable/);
    expect(onChange).not.toHaveBeenCalled();
  });

  it("shows a choice whose provider is off as Unavailable, and lists none of its models", async () => {
    useAppStore.setState((s) => ({
      settings: {
        ...s.settings,
        aiConfig: {
          ...CONFIG,
          providers: CONFIG.providers.map((p) => (p.id === "p-cloud" ? { ...p, enabled: false } : p)),
        },
      },
    }));
    render(
      <ModelPicker ariaLabel="Slot model" modes="none" value={CONFIG.defaultModel} onChange={vi.fn()} />,
    );
    expect(screen.getByRole("button", { name: /^Slot model:/ })).toHaveTextContent(
      "gpt-5.4-mini· Unavailable",
    );
    await open();
    expect(screen.getByRole("note")).toHaveTextContent("OpenAI is off. Turn it on, or pick a model below.");
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["OffSet up", "llama3.1:8b"]);
  });
});
