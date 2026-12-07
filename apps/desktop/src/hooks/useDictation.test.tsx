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

async function dictate(slotId: string) {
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

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(emit).mockResolvedValue(undefined);
  insertDictationHistoryMock.mockResolvedValue(undefined);
  setSlot("paste");
});

describe("useDictation AI rewrite failure", () => {
  it("pastes the raw words, shows the failed bubble and toast, and never calls another provider", async () => {
    providerFetchMock.mockImplementation(async () =>
      jsonResponse(401, { error: { message: "Incorrect API key provided" } }),
    );
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(commands.clipboardPaste).toHaveBeenCalledWith(SPOKEN, true);
    await waitFor(() => expect(bubbleStates()).toContain("pasted-raw"));
    expect(toast.error).toHaveBeenCalledWith(
      "AI rewrite didn't run",
      expect.objectContaining({
        description:
          "Clean & Focus: The API key was rejected. Your words were pasted as spoken.",
        action: expect.objectContaining({ label: "Open AI settings" }),
      }),
    );
    const urls = providerFetchMock.mock.calls.map(([url]) => String(url));
    expect(urls.length).toBeGreaterThan(0);
    expect(urls.every((u) => u.startsWith(PROVIDER_A))).toBe(true);
    expect(insertDictationHistoryMock).toHaveBeenCalledWith(
      expect.objectContaining({ input_text: SPOKEN, output_text: SPOKEN, ai_enabled: 0 }),
    );
  });

  it("names a missing model and says the words were copied when the slot copies", async () => {
    setSlot("clipboard");
    providerFetchMock.mockImplementation(async () =>
      jsonResponse(404, { error: { message: "model 'model-a' not found" } }),
    );
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(commands.clipboardPaste).toHaveBeenCalledWith(SPOKEN, false);
    await waitFor(() => expect(bubbleStates()).toContain("copied-raw"));
    expect(toast.error).toHaveBeenCalledWith(
      "AI rewrite didn't run",
      expect.objectContaining({
        description:
          "Clean & Focus: The model wasn't found. Your words were copied as spoken.",
      }),
    );
  });

  it("opens the AI settings tab from the toast action", async () => {
    providerFetchMock.mockImplementation(async () =>
      jsonResponse(401, { error: { message: "Incorrect API key provided" } }),
    );
    renderHook(() => useDictation());

    await dictate("slot-clean");
    await waitFor(() => expect(toast.error).toHaveBeenCalled());
    const action = vi.mocked(toast.error).mock.calls[0][1]?.action as Action;
    action.onClick({} as never);

    expect(useAppStore.getState().currentView).toBe("settings");
    expect(useAppStore.getState().settingsRequest).toBe("ai");
  });

  it("pastes the rewrite with no failure surface when the provider answers", async () => {
    providerFetchMock.mockImplementation(async () => completion("Send the report by Friday."));
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(commands.clipboardPaste).toHaveBeenCalledWith("Send the report by Friday.", true);
    expect(toast.error).not.toHaveBeenCalled();
    expect(bubbleStates()).not.toContain("pasted-raw");
    expect(insertDictationHistoryMock).toHaveBeenCalledWith(
      expect.objectContaining({ ai_enabled: 1 }),
    );
  });

  it("surfaces an unavailable model and never falls back to the chat default", async () => {
    setSlot("paste", { kind: "openai", label: "Removed account", model: "model-a" });
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(providerFetchMock).not.toHaveBeenCalled();
    expect(commands.clipboardPaste).toHaveBeenCalledWith(SPOKEN, true);
    await waitFor(() => expect(bubbleStates()).toContain("pasted-raw"));
    expect(toast.error).toHaveBeenCalledWith(
      "AI rewrite didn't run",
      expect.objectContaining({
        description:
          'Clean & Focus: model-a is unavailable: no OpenAI provider named "Removed account" is set up on this computer. Open Settings → AI to pick a model. Your words were pasted as spoken.',
      }),
    );
  });

  it("sends nothing to a model when the slot's AI is off", async () => {
    setSlot("paste", "off");
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(providerFetchMock).not.toHaveBeenCalled();
    expect(commands.clipboardPaste).toHaveBeenCalledWith(SPOKEN, true);
    expect(bubbleStates()).not.toContain("processing");
    expect(toast.error).not.toHaveBeenCalled();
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
    expect(commands.clipboardPaste).toHaveBeenCalledWith(SPOKEN, false);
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

  it("pastes when Accessibility is allowed and System Events hasn't been asked yet", async () => {
    setSlot("paste", "off");
    vi.mocked(commands.checkAutomationPermission).mockResolvedValueOnce({
      status: "ok",
      data: "NotDetermined",
    });
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(commands.clipboardPaste).toHaveBeenCalledWith(SPOKEN, true);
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

    expect(field).toHaveBeenCalledWith(SPOKEN);
    expect(commands.clipboardPaste).not.toHaveBeenCalled();
    expect(commands.checkAccessibilityPermission).not.toHaveBeenCalled();
    expect(toast.error).not.toHaveBeenCalled();
    expect(insertDictationHistoryMock).toHaveBeenCalledWith(expect.objectContaining({ output_text: SPOKEN }));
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
    expect(commands.clipboardPaste).toHaveBeenCalledWith(SPOKEN, true);
  });
});
