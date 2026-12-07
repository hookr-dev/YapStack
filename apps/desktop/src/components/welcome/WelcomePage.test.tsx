import { render, screen, cleanup, act } from "@testing-library/react";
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
import { focusedDictationTarget } from "@/lib/dictation-target";
import { DEFAULT_DICTATION_SETTINGS, useAppStore } from "@/stores/appStore";
import { ANALYTICS_LABEL } from "@/components/settings/privacy-copy";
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
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
const { fetchMock } = vi.hoisted(() => ({ fetchMock: vi.fn() }));
vi.mock("@tauri-apps/plugin-http", () => ({ fetch: fetchMock }));

const initial = useAppStore.getState();
const FINISHED = { initial: "2026-01-01T00:00:00.000Z" };

function seed(completedFlows: Record<string, string> = {}) {
  useAppStore.setState({
    ...initial,
    welcomeVisibility: "auto",
    enginePhase: "ready",
    osPermissions: { microphone: "Granted", accessibility: "Unavailable", automation: "Unavailable" },
    settings: {
      ...initial.settings,
      onboarding: { completedFlows },
      aiConfig: DEFAULT_AI_CONFIG,
      dictation: DEFAULT_DICTATION_SETTINGS,
    },
  });
}

function heading() {
  return screen.getByRole("heading", { level: 1 }).textContent;
}

async function press(name: string) {
  await userEvent.click(screen.getByRole("button", { name }));
}

beforeEach(() => {
  vi.clearAllMocks();
  setupMatchMedia();
  Element.prototype.scrollIntoView = vi.fn();
});

afterEach(() => cleanup());

describe("setup", () => {
  it("opens on the welcome screen at first launch", () => {
    seed();
    render(<WelcomePage />);
    expect(screen.getByRole("dialog", { name: copy.SETUP_LABEL })).toBeInTheDocument();
    expect(heading()).toBe(copy.WELCOME_TITLE);
    expect(screen.getByRole("progressbar", { name: copy.PROGRESS_LABEL })).toHaveAttribute("aria-valuenow", "1");
  });

  it("never shows to an existing user", () => {
    seed(FINISHED);
    render(<WelcomePage />);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("Not now closes it for this launch and writes nothing", async () => {
    seed();
    const before = useAppStore.getState().settings;
    render(<WelcomePage />);
    await press(copy.GET_STARTED);
    await press(copy.NOT_NOW);

    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(useAppStore.getState().settings).toBe(before);
  });

  it("walks forward and back through one decision per step", async () => {
    seed();
    render(<WelcomePage />);
    await press(copy.GET_STARTED);
    expect(heading()).toBe(copy.MIC_TITLE_WINDOWS);
    expect(screen.getByRole("button", { name: copy.CONTINUE })).toBeDisabled();

    await press(copy.SKIP);
    expect(heading()).toBe(copy.SPEECH_TITLE);
    expect(screen.getByText(copy.SPEECH_READY(null))).toBeInTheDocument();
    await press(copy.BACK);
    expect(heading()).toBe(copy.MIC_TITLE_WINDOWS);
  });

  it("the mic check moves on once it hears a voice", async () => {
    seed();
    const { commands } = await import("@/lib/tauri");
    vi.mocked(commands.peekCaptureEnergy).mockResolvedValue({ status: "ok", data: { mic_rms: 0.05, system_rms: 0 } });
    render(<WelcomePage />);
    await press(copy.GET_STARTED);

    expect(await screen.findByText(copy.MIC_HEARD, {}, { timeout: 2000 })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: copy.CONTINUE })).toBeEnabled();
  });

  it("shows the model download on later steps and keeps going in the background", async () => {
    seed();
    useAppStore.setState({ enginePhase: "downloading", modelDownloadProgress: 42 });
    render(<WelcomePage />);
    expect(screen.getByText(copy.SPEECH_CHIP)).toBeInTheDocument();
    expect(screen.getByText("42%")).toBeInTheDocument();
    await press(copy.GET_STARTED);
    await press(copy.SKIP);

    expect(heading()).toBe(copy.SPEECH_TITLE);
    expect(screen.queryByText(copy.SPEECH_CHIP)).not.toBeInTheDocument();
    expect(screen.getByText(copy.SPEECH_BACKGROUND)).toBeInTheDocument();
    await press(copy.CONTINUE);
    expect(heading()).toBe(copy.PRACTICE_TITLE);
    expect(screen.getByText(copy.PRACTICE_WAITING)).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: copy.PRACTICE_FIELD })).toBeDisabled();
  });

  it("About reopens it at the welcome screen for an existing user, writing nothing", async () => {
    seed(FINISHED);
    useAppStore.setState({ dictationHistory: [{ id: "d1" }] as never });
    const before = useAppStore.getState().settings;
    render(
      <>
        <AboutTab onOpenGeneral={() => {}} />
        <WelcomePage />
      </>,
    );
    await press("Show the welcome");

    expect(heading()).toBe(copy.WELCOME_TITLE);
    expect(useAppStore.getState().settings).toBe(before);
  });

  it("finishing marks setup done and keeps analytics on by default", async () => {
    seed();
    useAppStore.setState({ dictationHistory: [{ id: "d1" }] as never });
    render(<WelcomePage />);
    // A dictation from an earlier launch resumes past the mic and practice.
    expect(heading()).toBe(copy.AI_TITLE);
    expect(screen.getByText(copy.RESUMED)).toBeInTheDocument();
    await press(copy.AI_SKIP);

    expect(heading()).toBe(copy.DONE_TITLE);
    expect(screen.getByRole("switch", { name: ANALYTICS_LABEL })).toBeChecked();
    await press(copy.START);
    expect(useAppStore.getState().settings.onboarding.completedFlows.initial).toEqual(expect.any(String));
    expect(useAppStore.getState().settings.analyticsEnabled).toBe(true);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("turning analytics off on the last step saves it", async () => {
    seed();
    useAppStore.setState({ dictationHistory: [{ id: "d1" }] as never });
    render(<WelcomePage />);
    await press(copy.AI_SKIP);
    await userEvent.click(screen.getByRole("switch", { name: ANALYTICS_LABEL }));
    expect(useAppStore.getState().settings.analyticsEnabled).toBe(false);
  });

  it("connects an AI provider inline with the Settings Connect flow", async () => {
    seed();
    useAppStore.setState({ dictationHistory: [{ id: "d1" }] as never });
    fetchMock.mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => ({ data: [{ id: "llama3.1" }] }),
    } as unknown as Response);
    render(<WelcomePage />);

    await press("Connect Ollama");
    expect(await screen.findByText("Ollama is connected and lists 1 model.")).toBeInTheDocument();
    await press("Done");

    expect(useAppStore.getState().settings.aiConfig.providers).toEqual([
      expect.objectContaining({ kind: "ollama", label: "Ollama", enabled: true }),
    ]);
    expect(screen.getByRole("button", { name: copy.CONTINUE })).toBeInTheDocument();
  });
});

describe("the practice dictation", () => {
  async function toPractice() {
    render(<WelcomePage />);
    await press(copy.GET_STARTED);
    await press(copy.SKIP);
    await press(copy.CONTINUE);
    expect(heading()).toBe(copy.PRACTICE_TITLE);
  }

  it("shows the shortcut as keycaps that light while the keys are held", async () => {
    seed();
    await toPractice();
    const keys = screen.getByRole("img", { name: "CommandOrControl+Shift+D" });
    expect(keys).toHaveTextContent("Ctrl");
    const user = userEvent.setup();
    await user.keyboard("{Control>}");
    expect(keys.querySelector(".bg-primary")).toHaveTextContent("Ctrl");
    await user.keyboard("{/Control}");
    expect(keys.querySelector(".bg-primary")).toBeNull();
  });

  it("Hold to Talk runs the real dictation start and stop", async () => {
    seed();
    await toPractice();
    const starts: unknown[] = [];
    const stops: unknown[] = [];
    const onStart = (e: Event) => starts.push((e as CustomEvent).detail);
    const onStop = () => stops.push(true);
    window.addEventListener("yapstack:dictation-start", onStart);
    window.addEventListener("yapstack:dictation-stop", onStop);

    const user = userEvent.setup();
    await user.pointer({ keys: "[MouseLeft>]", target: screen.getByRole("button", { name: copy.HOLD_TO_TALK }) });
    expect(starts).toEqual([{ slotId: DEFAULT_DICTATION_SETTINGS.slots[0].id }]);
    expect(screen.getByRole("textbox", { name: copy.PRACTICE_FIELD })).toHaveFocus();
    await user.pointer({ keys: "[/MouseLeft]" });
    expect(stops).toHaveLength(1);

    window.removeEventListener("yapstack:dictation-start", onStart);
    window.removeEventListener("yapstack:dictation-stop", onStop);
  });

  it("types a dictation into the focused practice field and celebrates once", async () => {
    seed();
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    await toPractice();
    const field = screen.getByRole("textbox", { name: copy.PRACTICE_FIELD });
    expect(focusedDictationTarget()).toBeNull();
    act(() => field.focus());

    act(() => focusedDictationTarget()?.("Remind me to send the deck"));
    expect(await screen.findByText(copy.PRACTICE_DONE)).toBeInTheDocument();
    expect(field).toHaveValue("Remind me to send the deck");
    expect(screen.getByRole("button", { name: copy.CONTINUE })).toBeEnabled();

    act(() => field.blur());
    expect(focusedDictationTarget()).toBeNull();
  });

  it("asks to turn dictation on when it is off", async () => {
    seed();
    useAppStore.setState((s) => ({
      settings: { ...s.settings, dictation: { ...s.settings.dictation, enabled: false } },
    }));
    await toPractice();
    await press(copy.TURN_ON);
    expect(useAppStore.getState().settings.dictation.enabled).toBe(true);
  });
});

describe("FinishSetupEntry", () => {
  it("stays hidden while nothing is off", () => {
    seed(FINISHED);
    render(<FinishSetupEntry />);
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });

  it("appears when something breaks for an existing user and opens setup at that step", async () => {
    seed(FINISHED);
    useAppStore.setState({ enginePhase: "error" });
    render(
      <>
        <FinishSetupEntry />
        <WelcomePage />
      </>,
    );
    await userEvent.click(screen.getByRole("button", { name: copy.FINISH_SETUP_LABEL(1) }));
    expect(heading()).toBe(copy.SPEECH_TITLE);
  });

  it("never shows during a recording", () => {
    seed(FINISHED);
    useAppStore.setState({ enginePhase: "error", liveTranscriptionActive: true });
    render(<FinishSetupEntry />);
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});
