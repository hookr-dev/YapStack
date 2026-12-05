import { act, render, screen, waitFor } from "@testing-library/react";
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

const { getMock, setMock, clearMock } = vi.hoisted(() => ({
  getMock: vi.fn(),
  setMock: vi.fn(),
  clearMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("sonner", () => ({
  toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() },
}));
vi.mock("@/lib/db", async () => {
  const actual = await vi.importActual<typeof import("@/lib/db")>("@/lib/db");
  return {
    ...actual,
    getChatContextModelRef: getMock,
    setChatContextModelRef: setMock,
    clearChatContextModelRef: clearMock,
  };
});

import { toast } from "sonner";
import { useAppStore } from "@/stores/appStore";
import { ChatModelPill } from "./ChatModelPill";

const LLAMA: ModelRef = { kind: "custom", label: "Ollama", model: "llama3.1:8b" };

const CONFIG: AIConfig = {
  providers: [
    { id: "c-cloud", kind: "openai", label: "OpenAI", baseUrl: "https://api.openai.com/v1", apiKey: "sk-x", enabled: true, availableModels: ["gpt-5-mini"] },
    { id: "c-local", kind: "custom", label: "Ollama", baseUrl: "http://127.0.0.1:11434/v1", apiKey: "", enabled: true, availableModels: ["llama3.1:8b"] },
  ],
  defaultModel: { kind: "openai", label: "OpenAI", model: "gpt-5-mini" },
  usageDefaults: { actions: "inherit", dictation: "inherit", insights: "inherit" },
};

beforeEach(() => {
  vi.clearAllMocks();
  Element.prototype.scrollIntoView = vi.fn();
  getMock.mockResolvedValue(null);
  setMock.mockResolvedValue(undefined);
  clearMock.mockResolvedValue(undefined);
  useAppStore.setState((s) => ({ settings: { ...s.settings, aiConfig: CONFIG } }));
});

const trigger = () => screen.getByRole("button", { name: /^Model for this chat:/ });

async function pickLlama() {
  await userEvent.click(trigger());
  // The picker opens on the default's provider; search reaches every provider.
  await userEvent.keyboard("llama");
  await userEvent.click(await screen.findByRole("option", { name: "llama3.1:8b" }));
}

describe("ChatModelPill", () => {
  it("follows the default when no override row exists", async () => {
    render(<ChatModelPill contextKey="s1" />);
    await waitFor(() => expect(getMock).toHaveBeenCalledWith("s1"));
    expect(trigger()).toHaveTextContent("Default · gpt-5-mini");
  });

  it("saves a picked model, then clears it with Use default", async () => {
    render(<ChatModelPill contextKey="s1" />);
    await waitFor(() => expect(getMock).toHaveBeenCalled());
    await pickLlama();
    expect(setMock).toHaveBeenCalledWith("s1", LLAMA);
    await waitFor(() => expect(trigger()).toHaveTextContent("llama3.1:8b"));

    await userEvent.click(trigger());
    await userEvent.click(await screen.findByRole("option", { name: /Use default/ }));
    expect(clearMock).toHaveBeenCalledWith("s1");
    await waitFor(() => expect(trigger()).toHaveTextContent("Default · gpt-5-mini"));
  });

  it("toasts on a failed write and leaves the label unchanged", async () => {
    setMock.mockRejectedValue(new Error("database is locked"));
    render(<ChatModelPill contextKey="s1" />);
    await waitFor(() => expect(getMock).toHaveBeenCalled());
    await pickLlama();
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith("Couldn't save the model choice: database is locked"),
    );
    expect(trigger()).toHaveTextContent("Default · gpt-5-mini");
  });

  it("a save that finishes after a conversation switch doesn't relabel the new conversation", async () => {
    let finishSave!: () => void;
    setMock.mockImplementation(() => new Promise<void>((resolve) => { finishSave = resolve; }));
    const { rerender } = render(<ChatModelPill contextKey="s1" />);
    await waitFor(() => expect(getMock).toHaveBeenCalledWith("s1"));
    await pickLlama();

    rerender(<ChatModelPill contextKey="s2" />);
    await waitFor(() => expect(getMock).toHaveBeenCalledWith("s2"));
    await act(async () => {
      finishSave();
    });
    expect(trigger()).toHaveTextContent("Default · gpt-5-mini");
  });

  it("shows an override whose provider was removed as Unavailable, never as the default", async () => {
    getMock.mockResolvedValue({ kind: "custom", label: "Old server", model: "qwen" });
    render(<ChatModelPill contextKey="s1" />);
    await waitFor(() => expect(trigger()).toHaveTextContent("qwen· Unavailable"));
  });
});
