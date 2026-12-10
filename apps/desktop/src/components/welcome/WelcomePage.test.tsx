import { render, screen, within, cleanup } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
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
import { WelcomePage } from "./WelcomePage";
import { FinishSetupEntry } from "./FinishSetupEntry";
import { AboutTab } from "@/components/settings/AboutTab";
import * as copy from "./welcome-copy";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/api/app", () => ({ getVersion: vi.fn().mockResolvedValue("1.0.0") }));
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
const { fetchMock } = vi.hoisted(() => ({ fetchMock: vi.fn() }));
vi.mock("@tauri-apps/plugin-http", () => ({ fetch: fetchMock }));

const initial = useAppStore.getState();

function seed(completedFlows: Record<string, string> = {}) {
  useAppStore.setState({
    ...initial,
    welcomeVisibility: "auto",
    enginePhase: "ready",
    settings: {
      ...initial.settings,
      onboarding: { completedFlows },
      aiConfig: DEFAULT_AI_CONFIG,
      dictation: DEFAULT_DICTATION_SETTINGS,
    },
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  setupMatchMedia();
  Element.prototype.scrollIntoView = vi.fn();
});

afterEach(() => cleanup());

describe("WelcomePage", () => {
  it("shows on first launch with each setup row", () => {
    seed();
    render(<WelcomePage />);
    expect(screen.getByRole("dialog", { name: copy.WELCOME_TITLE })).toBeInTheDocument();
    for (const title of [copy.SPEECH_TITLE, copy.MIC_TITLE, copy.DICTATION_TITLE, copy.AI_TITLE, copy.SYNC_TITLE]) {
      expect(screen.getByRole("heading", { name: title })).toBeInTheDocument();
    }
  });

  it("never shows to an existing user", () => {
    seed({ initial: "2026-01-01T00:00:00.000Z" });
    render(<WelcomePage />);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("Not now closes it for this launch and writes nothing", async () => {
    seed();
    const before = useAppStore.getState().settings;
    render(<WelcomePage />);
    await userEvent.click(screen.getByRole("button", { name: copy.NOT_NOW }));

    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(useAppStore.getState().settings).toBe(before);
  });

  it("labels the primary button by whether the required rows are done", async () => {
    seed();
    render(<WelcomePage />);
    // The mic hasn't been tested yet.
    await userEvent.click(screen.getByRole("button", { name: copy.FINISH_LATER }));

    expect(useAppStore.getState().settings.onboarding.completedFlows.initial).toEqual(expect.any(String));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("says Start using YapStack once a dictation has proven the mic", () => {
    seed();
    useAppStore.setState({
      dictationHistory: [{ id: "d1" }] as never,
    });
    render(<WelcomePage />);
    expect(screen.getByRole("button", { name: copy.START })).toBeInTheDocument();
  });

  it("marks the first row that still needs the person", () => {
    seed();
    render(<WelcomePage />);
    const current = screen.getAllByRole("listitem").find((li) => li.getAttribute("aria-current") === "step");
    expect(current).toHaveTextContent(copy.MIC_TITLE);
  });

  it("About reopens it for an existing user", async () => {
    seed({ initial: "2026-01-01T00:00:00.000Z" });
    const before = useAppStore.getState().settings;
    render(
      <>
        <AboutTab onOpenGeneral={() => {}} />
        <WelcomePage />
      </>,
    );
    await userEvent.click(screen.getByRole("button", { name: "Show the welcome" }));

    expect(screen.getByRole("dialog", { name: copy.WELCOME_TITLE })).toBeInTheDocument();
    expect(useAppStore.getState().settings).toBe(before);
  });

  it("connects an AI provider inline with the Settings Connect flow", async () => {
    seed();
    fetchMock.mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => ({ data: [{ id: "llama3.1" }] }),
    } as unknown as Response);
    render(<WelcomePage />);

    await userEvent.click(screen.getByRole("button", { name: copy.AI_CONNECT }));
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
    expect(dictation.slots.map((s) => s.model)).toEqual(["off", "inherit", "inherit"]);
    const aiRow = screen.getByRole("heading", { name: copy.AI_TITLE }).closest("li")!;
    expect(within(aiRow).getByText(copy.AI_DONE)).toBeInTheDocument();
  });

  it("cancelling a failed connect saves nothing and leaves dictation without AI", async () => {
    seed();
    fetchMock.mockRejectedValue(new Error("Connection refused"));
    render(<WelcomePage />);

    await userEvent.click(screen.getByRole("button", { name: copy.AI_CONNECT }));
    await userEvent.click(screen.getByRole("button", { name: "Connect Ollama" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Is Ollama running?");
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));

    const { aiConfig, dictation } = useAppStore.getState().settings;
    expect(aiConfig.providers).toEqual([]);
    expect(dictation.slots.map((s) => s.model)).toEqual(["off", "off", "off"]);
  });

  it("sync links out to the setup wizard in Settings", async () => {
    seed();
    render(<WelcomePage />);
    await userEvent.click(screen.getByRole("button", { name: copy.SYNC_SET_UP }));

    const state = useAppStore.getState();
    expect(state.settingsRequest).toBe("sync-setup");
    expect(state.currentView).toBe("settings");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("discloses the speech model's download size and host while it downloads", () => {
    seed();
    useAppStore.setState({
      enginePhase: "downloading",
      modelDownloadProgress: 42,
      parakeetModels: [
        { variant: "TdtV3Int8", downloaded: false, approximate_size_bytes: 640_000_000 },
      ] as never,
      recommendedParakeetVariant: "TdtV3Int8",
    });
    render(<WelcomePage />);
    expect(screen.getByText("Speech recognition is a one-time 640 MB download from huggingface.co.")).toBeInTheDocument();
    expect(screen.getByText("Downloading · 42%")).toBeInTheDocument();
  });
});

describe("FinishSetupEntry", () => {
  it("stays hidden while every required row works", () => {
    seed({ initial: "2026-01-01T00:00:00.000Z" });
    render(<FinishSetupEntry />);
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });

  it("appears when a required row breaks for an existing user and reopens the welcome", async () => {
    seed({ initial: "2026-01-01T00:00:00.000Z" });
    useAppStore.setState({ enginePhase: "error" });
    render(
      <>
        <FinishSetupEntry />
        <WelcomePage />
      </>,
    );
    await userEvent.click(screen.getByRole("button", { name: copy.FINISH_SETUP(1) }));
    expect(screen.getByRole("dialog", { name: copy.WELCOME_TITLE })).toBeInTheDocument();
  });

  it("never shows during a recording", () => {
    seed({ initial: "2026-01-01T00:00:00.000Z" });
    useAppStore.setState({ enginePhase: "error", liveTranscriptionActive: true });
    render(<FinishSetupEntry />);
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});
