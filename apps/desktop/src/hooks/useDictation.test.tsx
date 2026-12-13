import { renderHook, waitFor } from "@testing-library/react";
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
import type { AIConfig, ModelRef, SlotModelChoice } from "@/lib/ai";

const { providerFetchMock, insertDictationHistoryMock } = vi.hoisted(() => ({
  providerFetchMock: vi.fn(),
  insertDictationHistoryMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-global-shortcut", () => ({
  register: vi.fn().mockResolvedValue(undefined),
  unregister: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@tauri-apps/plugin-http", () => ({ fetch: providerFetchMock }));
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@aptabase/tauri", () => ({
  trackEvent: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("sonner", () => ({
  toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() },
}));
vi.mock("@/lib/db", async () => {
  const actual = await vi.importActual<typeof import("@/lib/db")>("@/lib/db");
  return { ...actual, insertDictationHistory: insertDictationHistoryMock };
});

import { listen, emit } from "@tauri-apps/api/event";
import { toast, type Action } from "sonner";
import { commands } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { EVENTS } from "@/lib/events";
import { useDictation } from "./useDictation";
import { setDictationTarget } from "@/lib/dictation-target";
import { formatArgs } from "@/lib/logger";
import {
  PASTE_BLOCKED_ACTION,
  PASTE_BLOCKED_BODY,
  PASTE_BLOCKED_TITLE,
} from "@/components/welcome/welcome-copy";

const PROVIDER_A = "https://provider-a.test/v1";
const PROVIDER_B = "https://provider-b.test/v1";

const CONFIG: AIConfig = {
  providers: [
    { id: "c-a", kind: "openai", label: "Provider A", baseUrl: PROVIDER_A, apiKey: "sk-bad", enabled: true },
    { id: "c-b", kind: "openai", label: "Provider B", baseUrl: PROVIDER_B, apiKey: "sk-good", enabled: true },
  ],
  defaultModel: { kind: "openai", label: "Provider B", model: "model-b" },
  usageDefaults: { actions: "inherit", dictation: "inherit", insights: "inherit" },
};

const MODEL_A: ModelRef = { kind: "openai", label: "Provider A", model: "model-a" };

const SPOKEN = "um so send the report by friday";
const POLISHED = "so send the report by friday";

function jsonResponse(status: number, body: unknown) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function completion(content: string) {
  return jsonResponse(200, {
    id: "c1",
    object: "chat.completion",
    created: 0,
    model: "model-a",
    choices: [{ index: 0, message: { role: "assistant", content }, finish_reason: "stop" }],
  });
}

type Handler = (e: { payload: unknown }) => void;

function backendEmit(event: string, payload: unknown) {
  for (const [name, handler] of vi.mocked(listen).mock.calls) {
    if (name === event) (handler as Handler)({ payload });
  }
}

function bubbleStates() {
  return vi
    .mocked(emit)
    .mock.calls.filter(([name]) => name === EVENTS.DICTATION_STATE)
    .map(([, payload]) => (payload as { state: string }).state);
}

async function speakAndStop(slotId: string) {
  window.dispatchEvent(new CustomEvent("yapstack:dictation-start", { detail: { slotId } }));
  await waitFor(() => expect(commands.startLiveTranscription).toHaveBeenCalled());
  const sessionId = vi.mocked(commands.startLiveTranscription).mock.calls[0][0].session_id;
  await waitFor(() => expect(bubbleStates()).toContain("recording"));
  backendEmit(EVENTS.LIVE_TRANSCRIPTION_SEGMENT, {
    source_kind: "dictation",
    session_id: sessionId,
    segments: [{ text: SPOKEN }],
  });
  window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
  await waitFor(() => expect(commands.stopLiveTranscription).toHaveBeenCalled());
  backendEmit(EVENTS.LIVE_TRANSCRIPTION_STATUS, {
    source_kind: "dictation",
    session_id: sessionId,
    phase: "Stopped",
  });
}

async function dictate(slotId: string) {
  await speakAndStop(slotId);
  await waitFor(() => expect(insertDictationHistoryMock).toHaveBeenCalled(), { timeout: 3000 });
}

function setSlot(outputAction: "paste" | "clipboard", model: SlotModelChoice = MODEL_A) {
  useAppStore.setState((s) => ({
    enginePhase: "ready",
    captureStatus: { state: "Capturing" } as never,
    currentView: "note-list",
    settingsRequest: null,
    settings: {
      ...s.settings,
      aiConfig: CONFIG,
      dictationDuckEnabled: false,
      dictation: {
        ...s.settings.dictation,
        enabled: true,
        slots: [
          {
            id: "slot-clean",
            name: "Clean & Focus",
            enabled: true,
            style: "standard",
            model,
            prompt: "Clean this up.",
            outputAction,
            defaultBinding: "Control+Shift+C",
          },
        ],
      },
    },
  }));
}

afterEach(() => {
  vi.useRealTimers();
});

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(emit).mockResolvedValue(undefined);
  insertDictationHistoryMock.mockResolvedValue(undefined);
  vi.mocked(commands.polishText).mockResolvedValue({ kind: "text", text: POLISHED });
  setSlot("paste");
});

describe("useDictation AI rewrite failure", () => {
  it.each([
    ["paste", 401, "Incorrect API key provided", true, "pasted-raw", "The API key was rejected."],
    ["clipboard", 404, "model 'model-a' not found", false, "copied-raw", "The model wasn't found."],
  ] as const)(
    "%s slot delivers the polished words, shows the reason on the bubble only, and never calls another provider",
    async (outputAction, status, message, paste, state, reason) => {
      setSlot(outputAction);
      providerFetchMock.mockImplementation(async () => jsonResponse(status, { error: { message } }));
      renderHook(() => useDictation());

      await dictate("slot-clean");

      expect(commands.clipboardPaste).toHaveBeenCalledWith(POLISHED, paste);
      await waitFor(() =>
        expect(emit).toHaveBeenCalledWith(EVENTS.DICTATION_STATE, { state, reason }),
      );
      expect(toast.error).not.toHaveBeenCalled();
      const urls = providerFetchMock.mock.calls.map(([url]) => String(url));
      expect(urls.length).toBeGreaterThan(0);
      expect(urls.every((u) => u.startsWith(PROVIDER_A))).toBe(true);
      expect(insertDictationHistoryMock).toHaveBeenCalledWith(
        expect.objectContaining({ input_text: SPOKEN, output_text: POLISHED, ai_enabled: 0 }),
      );
    },
  );

  it("leaves the bubble up when a new dictation starts before the failure bubble times out", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    providerFetchMock.mockImplementation(async () =>
      jsonResponse(401, { error: { message: "Incorrect API key provided" } }),
    );
    renderHook(() => useDictation());
    await dictate("slot-clean");
    await waitFor(() =>
      expect(emit).toHaveBeenCalledWith(EVENTS.DICTATION_STATE, expect.objectContaining({ state: "pasted-raw" })),
    );
    const failedAt = Date.now();

    vi.advanceTimersByTime(2000);
    window.dispatchEvent(new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }));
    await waitFor(() => expect(commands.startLiveTranscription).toHaveBeenCalledTimes(2));
    vi.mocked(commands.hideOverlayPanel).mockClear();
    vi.advanceTimersByTime(6000 - (Date.now() - failedAt));

    expect(commands.hideOverlayPanel).not.toHaveBeenCalled();
  });

  it("opens the AI settings tab when the bubble asks", async () => {
    renderHook(() => useDictation());

    await waitFor(() =>
      expect(listen).toHaveBeenCalledWith(EVENTS.DICTATION_OPEN_AI_SETTINGS, expect.any(Function)),
    );
    backendEmit(EVENTS.DICTATION_OPEN_AI_SETTINGS, undefined);

    expect(useAppStore.getState().currentView).toBe("settings");
    expect(useAppStore.getState().settingsRequest).toBe("ai");
  });

  it("pastes the rewrite with no failure surface when the provider answers", async () => {
    providerFetchMock.mockImplementation(async () => completion("Send the report by Friday."));
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(commands.polishText).toHaveBeenCalledWith(SPOKEN, "standard");
    const [, init] = providerFetchMock.mock.calls[0];
    const body = JSON.parse(String((init as RequestInit).body));
    expect(body.messages).toContainEqual({ role: "user", content: POLISHED });
    expect(commands.clipboardPaste).toHaveBeenCalledWith("Send the report by Friday.", true);
    expect(toast.error).not.toHaveBeenCalled();
    expect(bubbleStates()).not.toContain("pasted-raw");
    expect(insertDictationHistoryMock).toHaveBeenCalledWith(
      expect.objectContaining({ ai_enabled: 1 }),
    );
  });

  it("restores personal-word spellings in the rewrite and never sends the word list", async () => {
    useAppStore.setState((s) => ({
      settings: {
        ...s.settings,
        personalWords: [{ id: "w1", spelling: "Kubernetes", soundsLike: ["cooper netties"] }],
      },
    }));
    providerFetchMock.mockImplementation(async () => completion("Deploy to kubernetes."));
    vi.mocked(commands.restorePolishSpellings).mockResolvedValueOnce("Deploy to Kubernetes.");
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(commands.restorePolishSpellings).toHaveBeenCalledWith("Deploy to kubernetes.");
    expect(commands.clipboardPaste).toHaveBeenCalledWith("Deploy to Kubernetes.", true);
    const [, init] = providerFetchMock.mock.calls[0];
    expect(String((init as RequestInit).body)).not.toMatch(/cooper netties|Kubernetes/);
  });

  it("logs why the rewrite failed without the server's text, which can repeat the dictation", async () => {
    const logged = vi.spyOn(console, "error").mockImplementation(() => {});
    providerFetchMock.mockImplementation(async () =>
      jsonResponse(400, { error: { message: `Bad request: ${POLISHED}` } }),
    );
    renderHook(() => useDictation());

    await dictate("slot-clean");

    const lines = logged.mock.calls.map((args) => formatArgs(args)).join("\n");
    logged.mockRestore();
    expect(lines).toContain("The AI server returned an error (400).");
    expect(lines).not.toContain(POLISHED);
  });

  it("surfaces an unavailable model and never falls back to the chat default", async () => {
    setSlot("paste", { kind: "openai", label: "Removed account", model: "model-a" });
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(providerFetchMock).not.toHaveBeenCalled();
    expect(commands.clipboardPaste).toHaveBeenCalledWith(POLISHED, true);
    await waitFor(() =>
      expect(emit).toHaveBeenCalledWith(EVENTS.DICTATION_STATE, {
        state: "pasted-raw",
        reason:
          'model-a is unavailable: no OpenAI provider named "Removed account" is set up on this computer. Open Settings → AI to pick a model.',
      }),
    );
  });

  it("sends nothing to a model when the slot's AI is off", async () => {
    setSlot("paste", "off");
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(providerFetchMock).not.toHaveBeenCalled();
    expect(commands.clipboardPaste).toHaveBeenCalledWith(POLISHED, true);
    expect(bubbleStates()).not.toContain("processing");
    expect(toast.error).not.toHaveBeenCalled();
  });
});

describe("useDictation non-actionable text", () => {
  it("delivers nothing and shows no speech when the polished text is non-actionable", async () => {
    vi.mocked(commands.polishText).mockResolvedValue({ kind: "nonActionable" });
    renderHook(() => useDictation());

    await speakAndStop("slot-clean");

    await waitFor(() => expect(bubbleStates()).toContain("no-speech"));
    expect(commands.polishText).toHaveBeenCalledWith(SPOKEN, "standard");
    expect(commands.clipboardPaste).not.toHaveBeenCalled();
    expect(providerFetchMock).not.toHaveBeenCalled();
    expect(insertDictationHistoryMock).not.toHaveBeenCalled();
  });
});

describe("useDictation paste permission", () => {
  it.each([
    ["Accessibility isn't allowed", "NotDetermined", "Granted"],
    ["System Events is turned off", "Granted", "Denied"],
  ] as const)("copies instead of pasting when %s, and routes to the helper", async (_name, ax, ae) => {
    setSlot("paste", "off");
    vi.mocked(commands.checkAccessibilityPermission).mockResolvedValueOnce({ status: "ok", data: ax });
    vi.mocked(commands.checkAutomationPermission).mockResolvedValueOnce({ status: "ok", data: ae });
    useAppStore.setState({ pasteBlocked: false, welcomeVisibility: "auto" });
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(commands.clipboardPaste).toHaveBeenCalledTimes(1);
    expect(commands.clipboardPaste).toHaveBeenCalledWith(POLISHED, false);
    await waitFor(() => expect(bubbleStates()).toContain("paste-blocked"));
    expect(useAppStore.getState().pasteBlocked).toBe(true);
    expect(toast.error).toHaveBeenCalledWith(
      PASTE_BLOCKED_TITLE,
      expect.objectContaining({ description: PASTE_BLOCKED_BODY }),
    );
    const action = vi.mocked(toast.error).mock.calls[0][1]?.action as Action;
    expect(action.label).toBe(PASTE_BLOCKED_ACTION);
    action.onClick({} as never);
    expect(useAppStore.getState().welcomeVisibility).toBe("open-at-blocked");
  });

  it("keeps a failed AI rewrite on the bubble and toasts only the blocked paste", async () => {
    setSlot("paste");
    vi.mocked(commands.checkAccessibilityPermission).mockResolvedValueOnce({ status: "ok", data: "NotDetermined" });
    providerFetchMock.mockImplementation(async () =>
      jsonResponse(401, { error: { message: "Incorrect API key provided" } }),
    );
    renderHook(() => useDictation());

    await dictate("slot-clean");

    await waitFor(() =>
      expect(emit).toHaveBeenCalledWith(EVENTS.DICTATION_STATE, {
        state: "copied-raw",
        reason: "The API key was rejected.",
      }),
    );
    expect(toast.error).toHaveBeenCalledTimes(1);
    expect(toast.error).toHaveBeenCalledWith(PASTE_BLOCKED_TITLE, expect.anything());
  });

  it("pastes when Accessibility is allowed and System Events hasn't been asked yet", async () => {
    setSlot("paste", "off");
    vi.mocked(commands.checkAutomationPermission).mockResolvedValueOnce({
      status: "ok",
      data: "NotDetermined",
    });
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(commands.clipboardPaste).toHaveBeenCalledWith(POLISHED, true);
    expect(bubbleStates()).not.toContain("paste-blocked");
  });
});

describe("useDictation into a field in our own window", () => {
  afterEach(() => setDictationTarget(null));

  it("types into the focused field without the OS paste or its permission check", async () => {
    setSlot("paste", "off");
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    const field = vi.fn();
    setDictationTarget(field);
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(field).toHaveBeenCalledWith(POLISHED);
    expect(commands.clipboardPaste).not.toHaveBeenCalled();
    expect(commands.checkAccessibilityPermission).not.toHaveBeenCalled();
    expect(toast.error).not.toHaveBeenCalled();
    expect(insertDictationHistoryMock).toHaveBeenCalledWith(expect.objectContaining({ output_text: POLISHED }));
  });

  it("pastes through the OS as usual once our window loses focus", async () => {
    setSlot("paste", "off");
    vi.mocked(commands.checkAutomationPermission).mockResolvedValueOnce({ status: "ok", data: "NotDetermined" });
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    const field = vi.fn();
    setDictationTarget(field);
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(field).not.toHaveBeenCalled();
    expect(commands.clipboardPaste).toHaveBeenCalledWith(POLISHED, true);
  });
});
