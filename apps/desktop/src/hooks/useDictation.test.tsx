import { act, renderHook, waitFor } from "@testing-library/react";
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
  toast: { success: vi.fn(), error: vi.fn(), info: vi.fn(), warning: vi.fn() },
}));
const platform = vi.hoisted(() => ({ isMac: false }));
vi.mock("@/lib/utils", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/utils")>()),
  get isMac() {
    return platform.isMac;
  },
}));
vi.mock("@/lib/db", async () => {
  const actual = await vi.importActual<typeof import("@/lib/db")>("@/lib/db");
  return { ...actual, insertDictationHistory: insertDictationHistoryMock };
});

import { listen, emit, emitTo } from "@tauri-apps/api/event";
import { unregister } from "@tauri-apps/plugin-global-shortcut";
import { toast, type Action } from "sonner";
import { commands } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { EVENTS, WINDOWS, type DeliveryFlash } from "@/lib/events";
import { chooseDictationSurface, useDictation } from "./useDictation";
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

/** The deliveries toasted on the ambient surface. */
function flashes() {
  return vi
    .mocked(emitTo)
    .mock.calls.filter(([to, name]) => to === WINDOWS.AMBIENT && name === EVENTS.AMBIENT_FLASH)
    .map(([, , payload]) => payload as DeliveryFlash);
}

const pillShows = () => vi.mocked(commands.showOverlayPanel).mock.calls.length;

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
    speech_outcome: "heard",
  });
}

async function dictate(slotId: string) {
  await speakAndStop(slotId);
  await waitFor(() => expect(insertDictationHistoryMock).toHaveBeenCalled(), { timeout: 3000 });
}

function setSlot(outputAction: "paste" | "clipboard", model: SlotModelChoice = MODEL_A) {
  useAppStore.setState((s) => ({
    enginePhase: "ready",
    captureStatus: { state: "Capturing", mic_active: true } as never,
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

beforeEach(() => {
  vi.clearAllMocks();
  platform.isMac = false;
  vi.mocked(emit).mockResolvedValue(undefined);
  vi.mocked(emitTo).mockResolvedValue(undefined);
  insertDictationHistoryMock.mockResolvedValue(undefined);
  vi.mocked(commands.polishText).mockResolvedValue({ kind: "text", text: POLISHED });
  setSlot("paste");
});

describe("useDictation capture gate", () => {
  it("refuses in plain words when capture runs without the microphone", async () => {
    // Mixed capture that kept system audio after no microphone opened.
    useAppStore.setState({
      captureStatus: {
        state: "Capturing",
        mic_active: false,
        system_audio_active: true,
        error_message: null,
        mic_device_name: null,
      },
    });
    renderHook(() => useDictation());

    window.dispatchEvent(
      new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }),
    );

    await waitFor(() => expect(toast.error).toHaveBeenCalledWith("The mic isn't on yet."));
    expect(commands.startLiveTranscription).not.toHaveBeenCalled();
  });
});

describe("useDictation AI rewrite failure", () => {
  it("pastes the polished words, flashes the reason, and never calls another provider", async () => {
    providerFetchMock.mockImplementation(async () =>
      jsonResponse(401, { error: { message: "Incorrect API key provided" } }),
    );
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(commands.clipboardPaste).toHaveBeenCalledWith(POLISHED, true);
    await waitFor(() => expect(flashes()).toHaveLength(1));
    expect(flashes()[0]).toMatchObject({ delivery: "pasted", reason: "The API key was rejected." });
    // The pill closed on delivery: shown once to record, never for the outcome.
    expect(pillShows()).toBe(1);
    // The flash is the one surface: no toast in the main window.
    expect(toast.error).not.toHaveBeenCalled();
    const urls = providerFetchMock.mock.calls.map(([url]) => String(url));
    expect(urls.length).toBeGreaterThan(0);
    expect(urls.every((u) => u.startsWith(PROVIDER_A))).toBe(true);
    expect(insertDictationHistoryMock).toHaveBeenCalledWith(
      expect.objectContaining({ input_text: SPOKEN, output_text: POLISHED, ai_enabled: 0 }),
    );
  });

  it("names a missing model when the slot copies", async () => {
    setSlot("clipboard");
    providerFetchMock.mockImplementation(async () =>
      jsonResponse(404, { error: { message: "model 'model-a' not found" } }),
    );
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(commands.clipboardPaste).toHaveBeenCalledWith(POLISHED, false);
    await waitFor(() => expect(flashes()).toHaveLength(1));
    expect(flashes()[0]).toMatchObject({ delivery: "copied", reason: "The model wasn't found." });
    expect(toast.error).not.toHaveBeenCalled();
  });

  it("keeps the AI reason on the pill when the paste fails too", async () => {
    providerFetchMock.mockImplementation(async () =>
      jsonResponse(401, { error: { message: "Incorrect API key provided" } }),
    );
    vi.mocked(commands.checkAutomationPermission).mockResolvedValueOnce({ status: "ok", data: "NotDetermined" });
    vi.mocked(commands.clipboardPaste).mockResolvedValueOnce({
      status: "error",
      error: { kind: "Internal", message: "nope" },
    } as never);
    vi.spyOn(console, "error").mockImplementation(() => {});
    renderHook(() => useDictation());

    await dictate("slot-clean");

    await waitFor(() =>
      expect(emit).toHaveBeenCalledWith(
        EVENTS.DICTATION_STATE,
        expect.objectContaining({ state: "error", reason: "The API key was rejected." }),
      ),
    );
    expect(flashes()).toEqual([]);
    expect(toast.error).not.toHaveBeenCalled();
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
    // A clean paste needs no toast: the pasted words say it already.
    expect(flashes()).toEqual([]);
    expect(pillShows()).toBe(1);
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
    await waitFor(() => expect(flashes()).toHaveLength(1));
    expect(flashes()[0]).toMatchObject({
      reason:
        'model-a is unavailable: no OpenAI provider named "Removed account" is set up on this computer. Open Settings → AI to pick a model.',
    });
    expect(toast.error).not.toHaveBeenCalled();
  });

  it("sends nothing to a model when the instructions are blank", async () => {
    useAppStore.setState((s) => {
      const dictation = s.settings.dictation;
      const slots = dictation.slots.map((slot) => ({ ...slot, prompt: " \n" }));
      return { settings: { ...s.settings, dictation: { ...dictation, slots } } };
    });
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(providerFetchMock).not.toHaveBeenCalled();
    expect(commands.clipboardPaste).toHaveBeenCalledWith(POLISHED, true);
    expect(insertDictationHistoryMock).toHaveBeenCalledWith(expect.objectContaining({ ai_enabled: 0 }));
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
    await waitFor(() => expect(flashes()).toHaveLength(1));
    expect(flashes()[0]).toMatchObject({ delivery: "copied", reason: null });
    expect(pillShows()).toBe(1);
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

    expect(commands.clipboardPaste).toHaveBeenCalledWith(POLISHED, true);
    // It pastes, so no copied-instead toast; a clean paste needs no toast at all.
    expect(flashes()).toEqual([]);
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

describe("useDictation delivery outcomes", () => {
  it("opens the AI settings tab when Open provider is pressed", async () => {
    renderHook(() => useDictation());
    await waitFor(() =>
      expect(vi.mocked(listen).mock.calls.some(([n]) => n === EVENTS.DICTATION_OPEN_AI_SETTINGS)).toBe(true),
    );
    backendEmit(EVENTS.DICTATION_OPEN_AI_SETTINGS, undefined);
    expect(useAppStore.getState().currentView).toBe("settings");
    expect(useAppStore.getState().settingsRequest).toBe("ai");
  });

  it("says nothing for a note, which opens in the main window", async () => {
    useAppStore.setState((s) => ({
      settings: {
        ...s.settings,
        dictation: {
          ...s.settings.dictation,
          slots: s.settings.dictation.slots.map((slot) => ({ ...slot, model: "off" as const, outputAction: "new-note" as const })),
        },
      },
    }));
    renderHook(() => useDictation());

    await dictate("slot-clean");

    expect(flashes()).toEqual([]);
  });

  it("keeps a failed paste in the pill with the way to try again", async () => {
    setSlot("paste", "off");
    vi.mocked(commands.checkAutomationPermission).mockResolvedValueOnce({ status: "ok", data: "NotDetermined" });
    vi.mocked(commands.clipboardPaste).mockResolvedValueOnce({
      status: "error",
      error: { kind: "Internal", message: "nope" },
    } as never);
    vi.spyOn(console, "error").mockImplementation(() => {});
    renderHook(() => useDictation());

    await dictate("slot-clean");

    await waitFor(() => expect(bubbleStates()).toContain("error"));
    expect(flashes()).toEqual([]);
    expect(pillShows()).toBe(2);
  });
});

const NOTCH = { kind: "notch", width: 191, height: 32 } as const;
const MENU_BAR = { kind: "pill", anchor: "top" } as const;
/** Puts the pointer on a display: what Rust reports as under it. */
const pointerOn = (display: typeof NOTCH | typeof MENU_BAR) =>
  vi.mocked(commands.activeAmbientDisplay).mockResolvedValue({ status: "ok", data: display });
/** What main sent the notch, in order. */
const toNotch = () =>
  vi
    .mocked(emitTo)
    .mock.calls.filter(([to]) => to === WINDOWS.AMBIENT)
    .map(([, name, p]) =>
      name === EVENTS.AMBIENT_DICTATION
        ? `phase:${(p as { state: string }).state}`
        : `flash:${(p as { kind: string }).kind}`,
    );

/** Dictates with the surface already chosen, wherever it shows. */
async function dictateAnywhere(slotId: string) {
  window.dispatchEvent(new CustomEvent("yapstack:dictation-start", { detail: { slotId } }));
  await waitFor(() => expect(commands.startLiveTranscription).toHaveBeenCalled());
  const sessionId = vi.mocked(commands.startLiveTranscription).mock.calls[0][0].session_id;
  await waitFor(() =>
    expect(bubbleStates().includes("recording") || toNotch().includes("phase:recording")).toBe(true),
  );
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
    speech_outcome: "heard",
  });
}

describe("where a dictation shows", () => {
  it.each([
    ["a Mac's notched display", true, NOTCH, "notch"],
    ["a Mac display without a notch", true, MENU_BAR, "pill"],
    ["an external display on a notched Mac", true, MENU_BAR, "pill"],
    ["Windows", false, MENU_BAR, "pill"],
  ] as const)("on %s: %s", async (_, mac, display, surface) => {
    platform.isMac = mac;
    pointerOn(display);
    expect(await chooseDictationSurface()).toBe(surface);
  });

  it("never asks on Windows, and falls back to the pill if the screens can't be read", async () => {
    expect(await chooseDictationSurface()).toBe("pill");
    expect(commands.activeAmbientDisplay).not.toHaveBeenCalled();
    platform.isMac = true;
    vi.spyOn(console, "debug").mockImplementation(() => {});
    vi.mocked(commands.activeAmbientDisplay).mockResolvedValue({
      status: "error",
      error: { kind: "Internal", message: "the screens are missing" },
    } as never);
    expect(await chooseDictationSurface()).toBe("pill");
  });

  it("dictates in the notch on a notched display: no pill, live phases, then the copy toast", async () => {
    platform.isMac = true;
    pointerOn(NOTCH);
    setSlot("clipboard", "off");
    renderHook(() => useDictation());
    await dictateAnywhere("slot-clean");
    await waitFor(() => expect(flashes()).toHaveLength(1));
    expect(flashes()[0]).toMatchObject({ kind: "delivered", delivery: "copied" });
    expect(pillShows()).toBe(0);
    expect(bubbleStates()).toEqual([]);
    // The first words send recording again, which only clears a no-sound toast.
    expect([...new Set(toNotch())]).toEqual(["phase:recording", "phase:transcribing", "phase:idle", "flash:delivered"]);
  });

  it("toasts a dictation that caught nothing in the notch, with the slot's shortcut", async () => {
    platform.isMac = true;
    pointerOn(NOTCH);
    vi.mocked(commands.polishText).mockResolvedValue({ kind: "nonActionable" } as never);
    renderHook(() => useDictation());
    await dictateAnywhere("slot-clean");
    await waitFor(() => expect(flashes()).toHaveLength(1));
    expect(flashes()[0]).toMatchObject({ kind: "dictation-issue", issue: "no-speech", retry: { hold: expect.any(Boolean) } });
    const sent = toNotch();
    expect(sent.indexOf("phase:idle")).toBeLessThan(sent.indexOf("flash:dictation-issue"));
    expect(pillShows()).toBe(0);
  });

  it.each([
    ["a Mac display without a notch", true],
    ["an external display on a notched Mac", true],
    ["Windows", false],
  ] as const)("keeps the pill as today on %s, with nothing for the notch", async (_, mac) => {
    platform.isMac = mac;
    pointerOn(MENU_BAR);
    vi.mocked(commands.polishText).mockResolvedValue({ kind: "nonActionable" } as never);
    renderHook(() => useDictation());
    await dictateAnywhere("slot-clean");
    await waitFor(() => expect(bubbleStates()).toContain("no-speech"));
    expect(pillShows()).toBe(1);
    expect(toNotch()).toEqual([]);
  });
  /** Starts a dictation and waits until it is recording on its surface. */
  async function startRecording() {
    setSlot("paste", "off");
    renderHook(() => useDictation());
    window.dispatchEvent(new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }));
    await waitFor(() => expect(pillShows() === 1 || toNotch().includes("phase:recording")).toBe(true));
  }
  const screensChanged = (notch: boolean) => backendEmit(EVENTS.SCREENS_CHANGED, { notch });

  it("moves a notch dictation to the pill when the lid closes", async () => {
    platform.isMac = true;
    pointerOn(NOTCH);
    await startRecording();
    expect(pillShows()).toBe(0);
    screensChanged(false);
    await waitFor(() => expect(pillShows()).toBe(1));
    expect(toNotch()).toEqual(["phase:recording", "phase:idle"]);
    expect(bubbleStates()).toEqual(["recording"]);
  });

  it("leaves the notch idle when the lid closes as recording turns to transcribing", async () => {
    platform.isMac = true;
    pointerOn(NOTCH);
    await startRecording();
    // Hold the notch's idle in flight, so the stop lands mid-handover.
    let release = () => {};
    vi.mocked(emitTo).mockImplementation(async (_to, name, payload) => {
      if (name === EVENTS.AMBIENT_DICTATION && (payload as { state: string }).state === "idle") {
        await new Promise<void>((resolve) => (release = resolve));
      }
    });
    await act(async () => {
      screensChanged(false);
    });
    act(() => {
      window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    });
    await act(async () => release());
    await waitFor(() => expect(bubbleStates()).toContain("transcribing"));
    const sent = toNotch();
    expect(sent[sent.length - 1]).toBe("phase:idle");
    expect(sent).not.toContain("phase:transcribing");
  });

  it("keeps a notch dictation in the notch while a notch is left", async () => {
    platform.isMac = true;
    pointerOn(NOTCH);
    await startRecording();
    screensChanged(true);
    expect(pillShows()).toBe(0);
    expect(toNotch()).toEqual(["phase:recording"]);
  });

  it("places a live pill again when a display goes", async () => {
    platform.isMac = true;
    pointerOn(MENU_BAR);
    await startRecording();
    screensChanged(false);
    await waitFor(() => expect(pillShows()).toBe(2));
    expect(toNotch()).toEqual([]);
  });

  it("leaves the surfaces alone when no dictation is live", async () => {
    platform.isMac = true;
    setSlot("paste", "off");
    renderHook(() => useDictation());
    screensChanged(false);
    expect(pillShows()).toBe(0);
    expect(toNotch()).toEqual([]);
  });
});

describe("cancelling a dictation's audio", () => {
  const PATH = "/audio/d.0.wav";
  /** The file is still there, or its disk isn't connected. */
  const LEFT = { status: "ok" as const, data: [PATH] };
  const deletions = () => vi.mocked(commands.deleteAudioFiles).mock.calls;

  async function cancelOnceRecorded() {
    renderHook(() => useDictation());
    window.dispatchEvent(
      new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }),
    );
    await waitFor(() => expect(bubbleStates()).toContain("recording"));
    const id = vi.mocked(commands.startLiveTranscription).mock.calls[0][0].session_id;
    backendEmit(EVENTS.SESSION_PART_READY, {
      session_id: id,
      file_path: PATH,
      duration_seconds: 2,
    });
    window.dispatchEvent(new CustomEvent("yapstack:dictation-cancel"));
    await waitFor(() => expect(deletions()).toHaveLength(1));
    expect(deletions()[0][0]).toEqual([{ owner_id: id, path: PATH }]);
  }

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("deletes it once when that works", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    await cancelOnceRecorded();
    await new Promise((r) => setTimeout(r, 2300));
    expect(deletions()).toHaveLength(1);
    expect(warn).not.toHaveBeenCalled();
  });

  it("tries again when the file was left behind", async () => {
    vi.mocked(commands.deleteAudioFiles).mockResolvedValueOnce(LEFT);
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    await cancelOnceRecorded();
    await waitFor(() => expect(deletions()).toHaveLength(2), { timeout: 4000 });
    expect(deletions()[1]).toEqual(deletions()[0]);
    expect(warn).not.toHaveBeenCalled();
  });

  it("logs the file when it can't be deleted", async () => {
    vi.mocked(commands.deleteAudioFiles).mockResolvedValueOnce(LEFT).mockResolvedValueOnce(LEFT);
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    await cancelOnceRecorded();
    await waitFor(
      () => expect(warn).toHaveBeenCalledWith(expect.stringContaining("not deleted"), PATH),
      { timeout: 4000 },
    );
    expect(deletions()).toHaveLength(2);
  });
});

describe("a dictation that ends with no words", () => {
  const PATH = "/audio/d.0.wav";
  const deletions = () => vi.mocked(commands.deleteAudioFiles).mock.calls;

  beforeEach(() => {
    vi.mocked(commands.polishText).mockImplementation(async (text) =>
      text.trim() && text !== "Um." ? { kind: "text", text } : { kind: "nonActionable" },
    );
  });

  async function stopWith(
    status: Record<string, unknown>,
    { text = "", textFrom = "", warning = false } = {},
  ) {
    setSlot("paste", "off");
    renderHook(() => useDictation());
    window.dispatchEvent(
      new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }),
    );
    await waitFor(() => expect(pillShows() === 1 || notchPhases().includes("recording")).toBe(true));
    const session_id = vi.mocked(commands.startLiveTranscription).mock.calls[0][0].session_id;
    const from = { source_kind: "dictation", session_id };
    if (text) {
      backendEmit(EVENTS.LIVE_TRANSCRIPTION_SEGMENT, {
        ...from,
        session_id: textFrom || session_id,
        segments: [{ text }],
      });
    }
    window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    await waitFor(() => expect(commands.stopLiveTranscription).toHaveBeenCalled());
    if (warning) backendEmit(EVENTS.LIVE_TRANSCRIPTION_WARNING, { ...from, message: "2.0s missed" });
    backendEmit(EVENTS.SESSION_PART_READY, { session_id, file_path: PATH, duration_seconds: 2 });
    backendEmit(EVENTS.LIVE_TRANSCRIPTION_STATUS, { ...from, ...status });
    return session_id;
  }

  const notchPhases = () =>
    vi
      .mocked(emitTo)
      .mock.calls.filter(([, name]) => name === EVENTS.AMBIENT_DICTATION)
      .map(([, , payload]) => (payload as { state: string }).state);

  it("deletes the audio when no speech was heard", async () => {
    const id = await stopWith({ phase: "Stopped", speech_outcome: "no_speech" });
    await waitFor(() => expect(bubbleStates()).toContain("no-speech"));
    await waitFor(() => expect(deletions()).toEqual([[[{ owner_id: id, path: PATH }]]]));
    expect(bubbleStates()).not.toContain("error");
  });

  it.each([
    ["a part wasn't transcribed", { phase: "Stopped", speech_outcome: "incomplete" }],
    ["the status doesn't say", { phase: "Stopped", speech_outcome: null }],
    ["the value is missing", { phase: "Stopped" }],
    ["recognition stopped", { phase: "Error", speech_outcome: null }],
  ])("keeps the audio and says it failed when %s", async (_, status) => {
    await stopWith(status);
    await waitFor(() => expect(bubbleStates()).toContain("error"));
    await new Promise((r) => setTimeout(r, 50));
    expect(bubbleStates()).not.toContain("no-speech");
    expect(emit).toHaveBeenCalledWith(
      EVENTS.DICTATION_STATE,
      expect.objectContaining({ state: "error", audioKept: true }),
    );
    expect(deletions()).toEqual([]);
    expect(insertDictationHistoryMock).not.toHaveBeenCalled();
  });

  it("keeps the audio when speech was heard but no words came back", async () => {
    await stopWith({ phase: "Stopped", speech_outcome: "heard" });
    await waitFor(() => expect(bubbleStates()).toContain("no-speech"));
    await new Promise((r) => setTimeout(r, 50));
    expect(bubbleStates()).not.toContain("error");
    expect(deletions()).toEqual([]);
  });

  it.each(["heard", "no_speech"])(
    "keeps the audio when there were words, even if only a hesitation and the status says %s",
    async (speech_outcome) => {
      await stopWith({ phase: "Stopped", speech_outcome }, { text: "Um." });
      await waitFor(() => expect(bubbleStates()).toContain("no-speech"));
      await new Promise((r) => setTimeout(r, 50));
      expect(deletions()).toEqual([]);
    },
  );

  it("ignores words from another run", async () => {
    await stopWith(
      { phase: "Stopped", speech_outcome: "heard" },
      { text: "send the report", textFrom: "another" },
    );
    await waitFor(() => expect(commands.polishText).toHaveBeenCalledWith("", "standard"));
    await waitFor(() => expect(bubbleStates()).toContain("no-speech"));
    expect(commands.clipboardPaste).not.toHaveBeenCalled();
  });

  it("says it failed in the notch too", async () => {
    platform.isMac = true;
    vi.mocked(commands.activeAmbientDisplay).mockResolvedValue({
      status: "ok",
      data: { kind: "notch" },
    } as never);
    await stopWith({ phase: "Stopped", speech_outcome: "incomplete" });
    await waitFor(() => expect(flashes()).toHaveLength(1));
    expect(flashes()[0]).toMatchObject({ kind: "dictation-issue", issue: "error", audioKept: true });
    expect(deletions()).toEqual([]);
  });

  it("says a failure once, with no warning beside it", async () => {
    await stopWith({ phase: "Stopped", speech_outcome: "incomplete" }, { warning: true });
    await waitFor(() => expect(bubbleStates()).toContain("error"));
    expect(toast.warning).not.toHaveBeenCalled();
  });

  /** Recognition stops on the last chunk: the error comes before the file. */
  async function stopWithErrorFirst(partAfterMs?: number) {
    renderHook(() => useDictation());
    window.dispatchEvent(
      new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }),
    );
    await waitFor(() => expect(bubbleStates()).toContain("recording"));
    const { session_id } = vi.mocked(commands.startLiveTranscription).mock.calls[0][0];
    window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    await waitFor(() => expect(commands.stopLiveTranscription).toHaveBeenCalled());
    backendEmit(EVENTS.LIVE_TRANSCRIPTION_STATUS, {
      source_kind: "dictation",
      session_id,
      phase: "Error",
      speech_outcome: null,
    });
    if (partAfterMs === undefined) return;
    await new Promise((r) => setTimeout(r, partAfterMs));
    backendEmit(EVENTS.SESSION_PART_READY, { session_id, file_path: PATH, duration_seconds: 2 });
  }
  const errors = () =>
    vi
      .mocked(emit)
      .mock.calls.map(([, payload]) => payload as { state?: string; audioKept?: boolean })
      .filter((payload) => payload?.state === "error");

  it("waits for the file before saying the audio was kept, and says it once", async () => {
    await stopWithErrorFirst(150);
    await waitFor(() => expect(errors()).toHaveLength(1));
    expect(errors()[0].audioKept).toBe(true);
    await new Promise((r) => setTimeout(r, 200));
    expect(errors()).toHaveLength(1);
    expect(deletions()).toEqual([]);
  });

  it("doesn't say the audio was kept when no file comes", async () => {
    await stopWithErrorFirst();
    await waitFor(() => expect(errors()).toHaveLength(1), { timeout: 3000 });
    expect(errors()[0].audioKept).toBe(false);
  });

  it("warns that a part is missing when the rest was delivered", async () => {
    await stopWith(
      { phase: "Stopped", speech_outcome: "incomplete" },
      { text: "send the report", warning: true },
    );
    await waitFor(() => expect(insertDictationHistoryMock).toHaveBeenCalled());
    expect(toast.warning).toHaveBeenCalledTimes(1);
    expect(toast.warning).toHaveBeenCalledWith("2.0s missed", { id: "transcription-warning" });
    expect(deletions()).toEqual([]);
  });
});

describe("a tap released before the dictation has started", () => {
  const PATH = "/audio/d.0.wav";

  beforeEach(() => {
    vi.mocked(commands.polishText).mockResolvedValue({ kind: "nonActionable" });
  });

  afterEach(() => {
    vi.mocked(commands.startLiveTranscription).mockReset().mockResolvedValue({
      status: "ok",
      data: { effective_start_epoch_ms: 0 },
    } as never);
    vi.mocked(commands.stopLiveTranscription).mockReset().mockResolvedValue({
      status: "ok",
      data: null,
    } as never);
  });

  /** The backend as it is: a stop is refused until the start is through, and
   *  only listeners still on hear what the stop sends. */
  async function tap(outcome: string) {
    let started = false;
    let finishStart!: (result: unknown) => void;
    const live = new Map<string, Set<Handler>>();
    vi.mocked(listen).mockImplementation(async (name, handler) => {
      const on = live.get(name) ?? new Set();
      live.set(name, on.add(handler as Handler));
      return () => void on.delete(handler as Handler);
    });
    vi.mocked(commands.startLiveTranscription).mockImplementation(
      () => new Promise((resolve) => (finishStart = resolve as never)),
    );
    vi.mocked(commands.stopLiveTranscription).mockImplementation(async () => {
      if (!started) return { status: "error", error: { message: "still starting" } } as never;
      const { session_id } = vi.mocked(commands.startLiveTranscription).mock.calls[0][0];
      setTimeout(() => {
        const send = (name: string, payload: unknown) =>
          live.get(name)?.forEach((handler) => handler({ payload }));
        send(EVENTS.SESSION_PART_READY, { session_id, file_path: PATH, duration_seconds: 0.3 });
        send(EVENTS.LIVE_TRANSCRIPTION_STATUS, {
          source_kind: "dictation",
          session_id,
          phase: "Stopped",
          speech_outcome: outcome,
        });
      }, 20);
      return { status: "ok", data: null } as never;
    });
    renderHook(() => useDictation());
    window.dispatchEvent(
      new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }),
    );
    await waitFor(() => expect(commands.startLiveTranscription).toHaveBeenCalled());
    window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    await new Promise((r) => setTimeout(r, 30));
    return (result: unknown) => {
      started = true;
      finishStart(result);
    };
  }
  const OK = { status: "ok", data: { effective_start_epoch_ms: 0 } };

  it("says it caught nothing, at once and on the pill, and deletes the audio", async () => {
    (await tap("no_speech"))(OK);
    await waitFor(() => expect(bubbleStates()).toContain("no-speech"));
    expect(bubbleStates()).not.toContain("error");
    expect(pillShows()).toBe(1);
    await waitFor(() => expect(commands.deleteAudioFiles).toHaveBeenCalledTimes(1));
    expect(commands.stopLiveTranscription).toHaveBeenCalledTimes(1);
  });

  it("keeps the audio when speech was heard", async () => {
    (await tap("heard"))(OK);
    await waitFor(() => expect(bubbleStates()).toContain("no-speech"));
    await new Promise((r) => setTimeout(r, 50));
    expect(commands.deleteAudioFiles).not.toHaveBeenCalled();
  });

  it("says why once when the start fails", async () => {
    (await tap("no_speech"))({ status: "error", error: { message: "No microphone" } });
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith("Dictation failed: No microphone"));
    await waitFor(() => expect(commands.hideOverlayPanel).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 50));
    expect(bubbleStates()).toEqual(["transcribing"]);
    expect(commands.stopLiveTranscription).not.toHaveBeenCalled();
  });
});

describe("a start that doesn't answer", () => {
  afterEach(() => {
    vi.mocked(commands.startLiveTranscription).mockReset().mockResolvedValue({
      status: "ok",
      data: { effective_start_epoch_ms: 0 },
    } as never);
  });
  const press = () =>
    window.dispatchEvent(
      new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }),
    );

  it("says it failed after a while when the key was released", async () => {
    vi.mocked(commands.startLiveTranscription).mockReturnValue(new Promise(() => {}));
    renderHook(() => useDictation());
    press();
    await waitFor(() => expect(commands.startLiveTranscription).toHaveBeenCalled());
    window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    await waitFor(() => expect(bubbleStates()).toContain("error"), { timeout: 7000 });
    expect(pillShows()).toBe(1);
  }, 10_000);

  const OK = { status: "ok", data: { effective_start_epoch_ms: 0 } };

  /** Starts wait for an answer from the test. */
  function holdStarts() {
    const answers: ((result: unknown) => void)[] = [];
    vi.mocked(commands.startLiveTranscription).mockImplementation(
      () => new Promise((resolve) => void answers.push(resolve as never)),
    );
    return answers;
  }

  /** A first run that is cancelled before its start answers, and a second. */
  async function cancelAndPressAgain() {
    const answers = holdStarts();
    renderHook(() => useDictation());
    press();
    await waitFor(() => expect(answers).toHaveLength(1));
    window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    window.dispatchEvent(new CustomEvent("yapstack:dictation-cancel"));
    await waitFor(() => expect(commands.hideOverlayPanel).toHaveBeenCalled(), { timeout: 4000 });
    await new Promise((r) => setTimeout(r, 20));
    press();
    await new Promise((r) => setTimeout(r, 50));
    vi.mocked(commands.stopLiveTranscription).mockClear();
    return answers;
  }

  /** The second run records, and hears its words and its end. */
  async function secondRunDelivers() {
    await waitFor(() => expect(bubbleStates()).toContain("recording"));
    const { session_id } = vi.mocked(commands.startLiveTranscription).mock.calls[1][0];
    const from = { source_kind: "dictation", session_id };
    vi.mocked(commands.stopLiveTranscription).mockClear();
    backendEmit(EVENTS.LIVE_TRANSCRIPTION_SEGMENT, { ...from, segments: [{ text: SPOKEN }] });
    window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    await waitFor(() => expect(commands.stopLiveTranscription).toHaveBeenCalledTimes(1));
    backendEmit(EVENTS.LIVE_TRANSCRIPTION_STATUS, {
      ...from,
      phase: "Stopped",
      speech_outcome: "heard",
    });
    await waitFor(
      () =>
        expect(insertDictationHistoryMock).toHaveBeenCalledWith(
          expect.objectContaining({ id: session_id }),
        ),
      { timeout: 3000 },
    );
  }

  it("stops an old run that starts late before it starts the next one", async () => {
    setSlot("paste", "off");
    const answers = await cancelAndPressAgain();
    let finishStop!: (result: unknown) => void;
    vi.mocked(commands.stopLiveTranscription).mockImplementationOnce(
      () => new Promise((resolve) => (finishStop = resolve as never)),
    );
    // The backend's stop names no run, so the next one can't be there yet.
    expect(answers).toHaveLength(1);
    answers[0](OK);
    await waitFor(() => expect(commands.stopLiveTranscription).toHaveBeenCalledTimes(1));
    await new Promise((r) => setTimeout(r, 50));
    expect(answers).toHaveLength(1);
    expect(bubbleStates()).not.toContain("recording");

    finishStop({ status: "ok", data: null });
    await waitFor(() => expect(answers).toHaveLength(2));
    answers[1](OK);
    await secondRunDelivers();
  }, 10_000);

  it("leaves the next run alone when an old start fails late", async () => {
    setSlot("paste", "off");
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const answers = await cancelAndPressAgain();
    answers[0]({ status: "error", error: { message: "No microphone" } });
    await waitFor(() => expect(answers).toHaveLength(2));
    answers[1](OK);
    await secondRunDelivers();
    expect(toast.error).not.toHaveBeenCalled();
    expect(warn).toHaveBeenCalledWith(expect.stringContaining("late"), "No microphone");
    warn.mockRestore();
  }, 10_000);

  it("never starts a run that was cancelled while it waited for the old one", async () => {
    const answers = await cancelAndPressAgain();
    vi.mocked(commands.hideOverlayPanel).mockClear();
    window.dispatchEvent(new CustomEvent("yapstack:dictation-cancel"));
    await waitFor(() => expect(commands.hideOverlayPanel).toHaveBeenCalled(), { timeout: 4000 });
    answers[0]({ status: "error", error: { message: "No microphone" } });
    await new Promise((r) => setTimeout(r, 50));
    expect(answers).toHaveLength(1);
  }, 10_000);

  it("says nothing more when the start fails after it gave up", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const answers = holdStarts();
    renderHook(() => useDictation());
    press();
    await waitFor(() => expect(answers).toHaveLength(1));
    window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    await waitFor(() => expect(bubbleStates()).toContain("error"), { timeout: 7000 });
    answers[0]({ status: "error", error: { message: "No microphone" } });
    await new Promise((r) => setTimeout(r, 50));
    expect(toast.error).not.toHaveBeenCalled();
    warn.mockRestore();
  }, 10_000);
});

describe("Escape once the words are on their way out", () => {
  it("keeps the audio and the history entry", async () => {
    let finishPaste!: (result: unknown) => void;
    vi.mocked(commands.clipboardPaste).mockImplementationOnce(
      () => new Promise((resolve) => (finishPaste = resolve as never)),
    );
    setSlot("paste", "off");
    renderHook(() => useDictation());
    await speakAndStop("slot-clean");
    const { session_id } = vi.mocked(commands.startLiveTranscription).mock.calls[0][0];
    backendEmit(EVENTS.SESSION_PART_READY, {
      session_id,
      file_path: "/audio/d.0.wav",
      duration_seconds: 2,
    });
    await waitFor(() => expect(commands.clipboardPaste).toHaveBeenCalled());
    window.dispatchEvent(new CustomEvent("yapstack:dictation-cancel"));
    finishPaste({ status: "ok", data: null });
    await waitFor(() =>
      expect(insertDictationHistoryMock).toHaveBeenCalledWith(
        expect.objectContaining({ id: session_id, wav_file_path: "/audio/d.0.wav" }),
      ),
    );
    await new Promise((r) => setTimeout(r, 600));
    expect(commands.deleteAudioFiles).not.toHaveBeenCalled();
    expect(bubbleStates()).not.toContain("cancelled");
  });
});

describe("a cancelled dictation whose audio is finished late", () => {
  it("deletes it too when the cancel came after the stop", async () => {
    const listening = new Set<Handler>();
    vi.mocked(listen).mockImplementation(async (name, handler) => {
      if (name === EVENTS.SESSION_PART_READY) listening.add(handler as Handler);
      return () => void listening.delete(handler as Handler);
    });
    renderHook(() => useDictation());
    window.dispatchEvent(
      new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }),
    );
    await waitFor(() => expect(bubbleStates()).toContain("recording"));
    const { session_id } = vi.mocked(commands.startLiveTranscription).mock.calls[0][0];
    window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    await waitFor(() => expect(commands.stopLiveTranscription).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 20));
    window.dispatchEvent(new CustomEvent("yapstack:dictation-cancel"));
    await waitFor(() => expect(commands.hideOverlayPanel).toHaveBeenCalled(), { timeout: 4000 });
    const payload = { session_id, file_path: "/audio/late.wav", duration_seconds: 2 };
    listening.forEach((handler) => handler({ payload }));
    expect(commands.deleteAudioFiles).toHaveBeenCalledWith([
      { owner_id: session_id, path: "/audio/late.wav" },
    ]);
  });

  it("deletes it when it arrives, once", async () => {
    const unlisten = vi.fn();
    vi.mocked(listen).mockResolvedValue(unlisten);
    renderHook(() => useDictation());
    window.dispatchEvent(
      new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }),
    );
    await waitFor(() => expect(bubbleStates()).toContain("recording"));
    const session_id = vi.mocked(commands.startLiveTranscription).mock.calls[0][0].session_id;
    window.dispatchEvent(new CustomEvent("yapstack:dictation-cancel"));
    await waitFor(() => expect(commands.hideOverlayPanel).toHaveBeenCalled(), { timeout: 4000 });
    expect(commands.deleteAudioFiles).not.toHaveBeenCalled();
    // The segment and status listeners are gone; the audio one stays.
    expect(unlisten).toHaveBeenCalledTimes(3);

    const part = { session_id, file_path: "/audio/late.wav", duration_seconds: 2 };
    backendEmit(EVENTS.SESSION_PART_READY, { ...part, session_id: "another" });
    expect(commands.deleteAudioFiles).not.toHaveBeenCalled();
    backendEmit(EVENTS.SESSION_PART_READY, part);
    expect(commands.deleteAudioFiles).toHaveBeenCalledWith([
      { owner_id: session_id, path: "/audio/late.wav" },
    ]);
    expect(unlisten).toHaveBeenCalledTimes(4);
  });
});

describe("a cancel while the stop hasn't answered", () => {
  it("delivers nothing when the stop answers after the cancel is done", async () => {
    setSlot("paste", "off");
    let finishStop!: (result: unknown) => void;
    vi.mocked(commands.stopLiveTranscription).mockImplementationOnce(
      () => new Promise((resolve) => (finishStop = resolve as never)),
    );
    renderHook(() => useDictation());
    window.dispatchEvent(
      new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }),
    );
    await waitFor(() => expect(bubbleStates()).toContain("recording"));
    const { session_id } = vi.mocked(commands.startLiveTranscription).mock.calls[0][0];
    backendEmit(EVENTS.LIVE_TRANSCRIPTION_SEGMENT, {
      source_kind: "dictation",
      session_id,
      segments: [{ text: SPOKEN }],
    });
    window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    await waitFor(() => expect(commands.stopLiveTranscription).toHaveBeenCalledTimes(1));
    window.dispatchEvent(new CustomEvent("yapstack:dictation-cancel"));
    await waitFor(() => expect(commands.hideOverlayPanel).toHaveBeenCalled(), { timeout: 4000 });
    await new Promise((r) => setTimeout(r, 20));
    finishStop({ status: "ok", data: null });
    await new Promise((r) => setTimeout(r, 700));
    expect(commands.clipboardPaste).not.toHaveBeenCalled();
    expect(insertDictationHistoryMock).not.toHaveBeenCalled();
  });
});

describe("once a dictation has ended", () => {
  it.each([
    ["a delivery", () => dictate("slot-clean")],
    [
      "a cancel",
      async () => {
        window.dispatchEvent(
          new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-clean" } }),
        );
        await waitFor(() => expect(bubbleStates()).toContain("recording"));
        expect(commands.restoreVolume).not.toHaveBeenCalled();
        expect(unregister).not.toHaveBeenCalled();
        window.dispatchEvent(new CustomEvent("yapstack:dictation-cancel"));
      },
    ],
  ])("restores the volume and releases Escape after %s", async (_, end) => {
    setSlot("paste", "off");
    useAppStore.setState((s) => ({ settings: { ...s.settings, dictationDuckEnabled: true } }));
    renderHook(() => useDictation());
    await end();
    await waitFor(() => expect(unregister).toHaveBeenCalledWith("Escape"), { timeout: 4000 });
    expect(commands.applyVolumeDuck).toHaveBeenCalledTimes(1);
    expect(commands.restoreVolume).toHaveBeenCalledTimes(1);
  });
});
