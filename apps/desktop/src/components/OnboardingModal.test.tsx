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
import { setupMatchMedia } from "@/test/match-media";
import { DEFAULT_AI_CONFIG } from "@/lib/ai";
import { DEFAULT_DICTATION_SETTINGS, useAppStore } from "@/stores/appStore";
import type { OnboardingState } from "@/stores/appStore";
import { getActiveFlow } from "./onboarding-utils";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
const { fetchMock } = vi.hoisted(() => ({ fetchMock: vi.fn() }));
vi.mock("@tauri-apps/plugin-http", () => ({ fetch: fetchMock }));

beforeEach(() => {
  vi.clearAllMocks();
  setupMatchMedia();
});

// --- Flow registry ---

describe("getActiveFlow", () => {
  it("returns the initial flow when completedFlows is empty", () => {
    const state: OnboardingState = { completedFlows: {} };
    const flow = getActiveFlow(state);
    expect(flow).not.toBeNull();
    expect(flow!.id).toBe("initial");
  });

  it("returns null when initial flow is completed", () => {
    const state: OnboardingState = {
      completedFlows: { initial: "2025-01-01T00:00:00.000Z" },
    };
    expect(getActiveFlow(state)).toBeNull();
  });

  it("returns null when state is undefined (pre-hydration)", () => {
    expect(getActiveFlow(undefined)).toBeNull();
  });
});

// --- Replay behavior ---

describe("Replay", () => {
  it("deleting only the initial key re-enables the initial flow", () => {
    const state: OnboardingState = {
      completedFlows: {
        initial: "2025-01-01T00:00:00.000Z",
        feature_x: "2025-02-01T00:00:00.000Z",
      },
    };
    // Simulate replay: delete only the initial key
    const { initial: _, ...rest } = state.completedFlows;
    const newState: OnboardingState = { completedFlows: rest };

    const flow = getActiveFlow(newState);
    expect(flow).not.toBeNull();
    expect(flow!.id).toBe("initial");
  });

  it("preserves other flow keys after replay", () => {
    const state: OnboardingState = {
      completedFlows: {
        initial: "2025-01-01T00:00:00.000Z",
        feature_x: "2025-02-01T00:00:00.000Z",
      },
    };
    const { initial: _, ...rest } = state.completedFlows;
    expect(rest).toEqual({ feature_x: "2025-02-01T00:00:00.000Z" });
  });
});

// --- Migration v17→v18 ---

describe("Migration v17→v18", () => {
  function migrateV17toV18(old: Record<string, unknown>) {
    old.onboarding = {
      completedFlows: old.onboardingCompleted
        ? { initial: new Date().toISOString() }
        : {},
    };
    delete old.onboardingCompleted;
    return old;
  }

  it("converts onboardingCompleted: true to completedFlows with initial", () => {
    const old: Record<string, unknown> = { onboardingCompleted: true };
    const result = migrateV17toV18(old);
    const onboarding = result.onboarding as OnboardingState;
    expect(onboarding.completedFlows).toHaveProperty("initial");
    expect(typeof onboarding.completedFlows.initial).toBe("string");
  });

  it("converts onboardingCompleted: false to empty completedFlows", () => {
    const old: Record<string, unknown> = { onboardingCompleted: false };
    const result = migrateV17toV18(old);
    const onboarding = result.onboarding as OnboardingState;
    expect(onboarding.completedFlows).toEqual({});
  });

  it("deletes the onboardingCompleted key", () => {
    const old: Record<string, unknown> = { onboardingCompleted: true };
    const result = migrateV17toV18(old);
    expect(result).not.toHaveProperty("onboardingCompleted");
  });
});

// --- Accessibility ---

describe("OnboardingModal accessibility", () => {
  it("has an accessible name via sr-only title", async () => {
    // Render with incomplete onboarding so the modal appears
    useAppStore.setState({
      settings: {
        ...useAppStore.getState().settings,
        onboarding: { completedFlows: {} },
      },
    });
    // Dynamic import to avoid hoisting issues with the full component
    const { OnboardingModal } = await import("./OnboardingModal");
    render(<OnboardingModal />);
    expect(screen.getByText("Setup")).toHaveClass("sr-only");
  });
});

describe("OnboardingModal AI step", () => {
  async function reachAIStep() {
    useAppStore.setState({
      settings: {
        ...useAppStore.getState().settings,
        onboarding: { completedFlows: {} },
        aiConfig: DEFAULT_AI_CONFIG,
        dictation: DEFAULT_DICTATION_SETTINGS,
      },
    });
    const { OnboardingModal } = await import("./OnboardingModal");
    render(<OnboardingModal />);
    await userEvent.click(screen.getByRole("button", { name: /^Get Started/ }));
    await userEvent.click(screen.getByRole("button", { name: /^Next/ }));
    expect(screen.getByRole("heading", { name: "Connect an AI provider" })).toBeInTheDocument();
  }

  it("new installs ship every dictation slot with AI off", () => {
    expect(DEFAULT_DICTATION_SETTINGS.slots.map((s) => s.model)).toEqual(["off", "off", "off"]);
  });

  it("connects a local server inline, uses it for dictation, and moves on", async () => {
    Element.prototype.scrollIntoView = vi.fn();
    fetchMock.mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => ({ data: [{ id: "llama3.1" }] }),
    } as unknown as Response);
    await reachAIStep();
    expect(screen.getByRole("button", { name: "Skip — set up AI later" })).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "Connect Ollama" }));
    expect(await screen.findByText("Ollama is connected and lists 1 model.")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("switch", {
        name: /Use this model for dictation AI rewrite \(Clean & Focus, Engineer\)/,
      }),
    );
    await userEvent.click(screen.getByRole("button", { name: "Done" }));

    const { aiConfig, dictation } = useAppStore.getState().settings;
    expect(aiConfig.providers).toEqual([
      expect.objectContaining({ kind: "ollama", label: "Ollama", enabled: true }),
    ]);
    expect(aiConfig.defaultModel).toEqual({ kind: "ollama", label: "Ollama", model: "llama3.1" });
    expect(dictation.slots.map((s) => s.model)).toEqual(["off", "inherit", "inherit"]);
    expect(screen.queryByRole("heading", { name: "Connect an AI provider" })).not.toBeInTheDocument();
  });

  it("leaves dictation off unless the switch is turned on, and Skip saves nothing", async () => {
    Element.prototype.scrollIntoView = vi.fn();
    fetchMock.mockRejectedValue(new Error("Connection refused"));
    await reachAIStep();
    await userEvent.click(screen.getByRole("button", { name: "Connect Ollama" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Is Ollama running?");
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    const list = screen.getByRole("list");
    expect(within(list).getByRole("button", { name: "Connect Ollama" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Skip — set up AI later" }));

    const { aiConfig, dictation } = useAppStore.getState().settings;
    expect(aiConfig.providers).toEqual([]);
    expect(dictation.slots.map((s) => s.model)).toEqual(["off", "off", "off"]);
  });
});
