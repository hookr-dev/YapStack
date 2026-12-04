import { render, screen, waitFor } from "@testing-library/react";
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

const { moveMock } = vi.hoisted(() => ({ moveMock: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("sonner", () => ({
  toast: { success: vi.fn(), error: vi.fn(), info: vi.fn(), warning: vi.fn() },
}));
vi.mock("@/lib/db", async () => {
  const actual = await vi.importActual<typeof import("@/lib/db")>("@/lib/db");
  return { ...actual, moveChatContextModelRefs: moveMock };
});

import { useAppStore } from "@/stores/appStore";
import { ProvidersSection } from "./ProvidersSection";

const WORK: ModelRef = { kind: "openai", label: "Work", model: "gpt-5" };

const CONFIG: AIConfig = {
  providers: [
    { id: "p-home", kind: "openai", label: "OpenAI", baseUrl: "https://api.openai.com/v1", apiKey: "sk-h", availableModels: [] },
    { id: "p-work", kind: "openai", label: "Work", baseUrl: "https://api.openai.com/v1", apiKey: "sk-w", availableModels: [] },
  ],
  defaultModel: WORK,
  usageDefaults: { actions: "inherit", dictation: WORK, insights: "inherit" },
};

function seed() {
  const s = useAppStore.getState().settings;
  useAppStore.setState({
    settings: {
      ...s,
      aiConfig: CONFIG,
      dictation: { ...s.dictation, slots: [{ ...s.dictation.slots[1]!, model: WORK }] },
      insights: { ...s.insights, slots: [] },
    },
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  moveMock.mockResolvedValue(undefined);
  seed();
});

describe("ProvidersSection", () => {
  it("removing a provider lists what becomes Unavailable and rewrites no choice", async () => {
    render(<ProvidersSection />);
    await userEvent.click(screen.getByRole("button", { name: "Remove Work" }));
    expect(screen.getByText("Default model")).toBeInTheDocument();
    expect(screen.getByText("Dictation AI rewrite")).toBeInTheDocument();
    expect(screen.getByText("Dictation slot “Clean & Focus”")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Remove provider" }));

    const { aiConfig, dictation } = useAppStore.getState().settings;
    expect(aiConfig.providers.map((p) => p.id)).toEqual(["p-home"]);
    expect(aiConfig.defaultModel).toEqual(WORK);
    expect(aiConfig.usageDefaults.dictation).toEqual(WORK);
    expect(dictation.slots[0]!.model).toEqual(WORK);
  });

  it("renaming a provider moves this device's choices with it", async () => {
    render(<ProvidersSection />);
    await userEvent.click(screen.getByRole("button", { name: "Edit Work" }));
    const name = screen.getByDisplayValue("Work");
    await userEvent.clear(name);
    await userEvent.type(name, "Office");
    expect(screen.getByText(/move to “Office”/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Save" }));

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
    await userEvent.click(screen.getByRole("button", { name: "Edit Work" }));
    const name = screen.getByDisplayValue("Work");
    await userEvent.clear(name);
    await userEvent.type(name, "OpenAI");
    expect(screen.getByText("Another OpenAI provider already uses this name.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  });
});
