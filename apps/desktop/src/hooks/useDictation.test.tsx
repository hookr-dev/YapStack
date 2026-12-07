import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  tauriCommandsMock,
  tauriCoreMock,
  tauriDpiMock,
  tauriEventMock,
  tauriGlobalShortcutMock,
  tauriWebviewWindowMock,
  tauriWindowMock,
} from "@/test/tauri-mocks";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-global-shortcut", () => tauriGlobalShortcutMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@/lib/db", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/db")>()),
  createManualSession: vi.fn().mockResolvedValue(undefined),
  saveNote: vi.fn().mockResolvedValue(undefined),
  insertDictationHistory: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@/lib/ai", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/ai")>()),
  resolveAndCreateClient: vi.fn(),
}));
vi.mock("@/lib/analytics", () => ({
  trackDictationStarted: vi.fn(),
  trackDictationCompleted: vi.fn(),
  trackDictationFailed: vi.fn(),
  trackDictationCancelled: vi.fn(),
}));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), info: vi.fn() } }));
const platform = vi.hoisted(() => ({ isMac: false }));
vi.mock("@/lib/utils", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/utils")>()),
  get isMac() {
    return platform.isMac;
  },
}));

import { emit, emitTo, listen } from "@tauri-apps/api/event";
import { commands } from "@/lib/tauri";
import { resolveAndCreateClient } from "@/lib/ai";
import { EVENTS, WINDOWS } from "@/lib/events";
import { useAppStore, type DictationSlot } from "@/stores/appStore";
import OpenAI from "openai";
import { chooseDictationSurface, rewriteFailureReason, useDictation } from "./useDictation";

let handlers: Record<string, (payload: unknown) => void> = {};

const SLOT: DictationSlot = {
  id: "s1",
  name: "Email",
  enabled: true,
  profileId: null,
  prompt: "",
  outputAction: "paste",
};

function setup(slot: Partial<DictationSlot> = {}) {
  const state = useAppStore.getState();
  useAppStore.setState({
    enginePhase: "ready",
    captureStatus: { state: "Capturing" } as never,
    settings: {
      ...state.settings,
      dictationDuckEnabled: false,
      dictation: { enabled: true, activationMode: "hold", slots: [{ ...SLOT, ...slot }] },
    },
  });
  renderHook(() => useDictation());
}

const pillStates = () =>
  vi
    .mocked(emit)
    .mock.calls.filter(([name]) => name === EVENTS.DICTATION_STATE)
    .map(([, p]) => (p as { state: string }).state);
const flashes = () =>
  vi
    .mocked(emitTo)
    .mock.calls.filter(([to, name]) => to === WINDOWS.AMBIENT && name === EVENTS.AMBIENT_FLASH)
    .map(([, , p]) => p);
const pill = (verb: "show" | "hide") =>
  vi.mocked(verb === "show" ? commands.showOverlayPanel : commands.hideOverlayPanel).mock.calls.length;

/** Dictates `text` from start to stop, with the transcription stopping and
 *  the audio part ready at once. */
async function dictate(text: string) {
  act(() => {
    window.dispatchEvent(new CustomEvent("yapstack:dictation-start", { detail: { slotId: "s1" } }));
  });
  // Up in the pill or in the notch, wherever the dictation shows.
  await waitFor(() => expect(pill("show") === 1 || toNotch().includes("phase:recording")).toBe(true));
  const id = vi.mocked(commands.startLiveTranscription).mock.lastCall![0].session_id;
  act(() => {
    handlers[EVENTS.LIVE_TRANSCRIPTION_SEGMENT]({
      source_kind: "dictation",
      session_id: id,
      segments: [{ text }],
    });
    handlers[EVENTS.SESSION_PART_READY]({ session_id: id, file_path: "/a.wav", duration_seconds: 2 });
  });
  act(() => {
    window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    handlers[EVENTS.LIVE_TRANSCRIPTION_STATUS]({
      source_kind: "dictation",
      session_id: id,
      phase: "Stopped",
    });
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  platform.isMac = false;
  handlers = {};
  vi.mocked(emit).mockResolvedValue();
  vi.mocked(emitTo).mockResolvedValue();
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    handlers[event as string] = (payload) => handler({ payload } as Parameters<typeof handler>[0]);
    return () => {};
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("useDictation delivery", () => {
  it("closes the pill on a paste, and leaves the pasted words to say so", async () => {
    setup();
    await dictate("hello there");
    await waitFor(() => expect(commands.clipboardPaste).toHaveBeenCalledWith("hello there", true));
    await waitFor(() => expect(pill("hide")).toBeGreaterThan(0));
    expect(flashes()).toEqual([]);
    // Shown once to record, never again for the outcome; hidden for good.
    expect(pill("show")).toBe(1);
    expect(pill("hide")).toBeGreaterThan(0);
    expect(new Set(pillStates())).toEqual(new Set(["recording", "transcribing"]));
  });

  it("closes the pill on a copy", async () => {
    setup({ outputAction: "clipboard" });
    await dictate("hello there");
    await waitFor(() => expect(flashes()).toHaveLength(1));
    expect(flashes()[0]).toMatchObject({ delivery: "copied", reason: null });
    expect(pill("show")).toBe(1);
    expect(pill("hide")).toBeGreaterThan(0);
  });

  it("says when the AI rewrite failed and the words went out as spoken", async () => {
    vi.mocked(resolveAndCreateClient).mockImplementation(() => {
      throw new Error("no connection");
    });
    vi.spyOn(console, "error").mockImplementation(() => {});
    setup({ profileId: "p1", prompt: "Tidy this" });
    await dictate("hello there");
    await waitFor(() => expect(flashes()).toHaveLength(1));
    expect(flashes()[0]).toMatchObject({ delivery: "pasted", reason: "no connection" });
    expect(commands.clipboardPaste).toHaveBeenCalledWith("hello there", true);
    expect(pill("show")).toBe(1);
  });

  it("says nothing for a note, which opens in the main window", async () => {
    setup({ outputAction: "new-note" });
    await dictate("hello there");
    await waitFor(() => expect(pill("hide")).toBeGreaterThan(0));
    expect(flashes()).toEqual([]);
  });

  it("keeps the AI reason on the pill when the paste fails too", async () => {
    vi.mocked(resolveAndCreateClient).mockImplementation(() => {
      throw new Error("no connection");
    });
    vi.mocked(commands.clipboardPaste).mockResolvedValueOnce({
      status: "error",
      error: { kind: "Internal", message: "nope" },
    } as never);
    vi.spyOn(console, "error").mockImplementation(() => {});
    setup({ profileId: "p1", prompt: "Tidy this" });
    await dictate("hello there");
    await waitFor(() =>
      expect(emit).toHaveBeenCalledWith(
        EVENTS.DICTATION_STATE,
        expect.objectContaining({ state: "error", reason: "no connection" }),
      ),
    );
    expect(flashes()).toEqual([]);
  });

  it("keeps a failed paste in the pill with the way to try again", async () => {
    vi.mocked(commands.clipboardPaste).mockResolvedValueOnce({
      status: "error",
      error: { kind: "Internal", message: "nope" },
    } as never);
    vi.spyOn(console, "error").mockImplementation(() => {});
    setup();
    await dictate("hello there");
    await waitFor(() => expect(pillStates()).toContain("error"));
    expect(flashes()).toEqual([]);
    expect(pill("show")).toBe(2);
  });

  it("opens the AI settings when Open provider is pressed", async () => {
    const navigateTo = vi.fn();
    useAppStore.setState({ navigateTo });
    setup();
    await waitFor(() => expect(handlers[EVENTS.DICTATION_OPEN_AI_SETTINGS]).toBeDefined());
    act(() => handlers[EVENTS.DICTATION_OPEN_AI_SETTINGS](undefined));
    expect(navigateTo).toHaveBeenCalledWith("settings");
    expect(useAppStore.getState().settingsRequest).toBe("ai");
  });
});

describe("rewriteFailureReason", () => {
  const apiError = (status: number) =>
    Object.assign(Object.create(OpenAI.APIError.prototype), { status, message: `${status} sk-secret` });

  it("names the common failures in plain words", () => {
    expect(rewriteFailureReason(apiError(401))).toBe("The API key was rejected.");
    expect(rewriteFailureReason(apiError(403))).toBe("The API key was rejected.");
    expect(rewriteFailureReason(apiError(404))).toBe("The model wasn't found.");
    expect(rewriteFailureReason(apiError(429))).toBe("The provider is rate limiting.");
    expect(
      rewriteFailureReason(Object.create(OpenAI.APIConnectionError.prototype)),
    ).toBe("Couldn't reach the provider.");
  });

  it("cuts anything else to a wing's length", () => {
    const reason = rewriteFailureReason(new Error("x".repeat(200)));
    expect(reason).toHaveLength(60);
    expect(reason.endsWith("…")).toBe(true);
    expect(rewriteFailureReason(new Error(""))).toBe("The AI rewrite failed.");
  });
});

const NOTCH = { kind: "notch", width: 191, height: 32 } as const;
const MENU_BAR = { kind: "pill", anchor: "top" } as const;
/** Puts the pointer on a display: what Rust reports as under it. */
const pointerOn = (display: typeof NOTCH | typeof MENU_BAR) =>
  vi.mocked(commands.ambientDisplayUnderPointer).mockResolvedValue({ status: "ok", data: display });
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
    expect(commands.ambientDisplayUnderPointer).not.toHaveBeenCalled();
    platform.isMac = true;
    vi.mocked(commands.ambientDisplayUnderPointer).mockResolvedValue({
      status: "error",
      error: { kind: "Internal", message: "the screens are missing" },
    } as never);
    expect(await chooseDictationSurface()).toBe("pill");
  });

  it("dictates in the notch on a notched display: no pill, live phases, then the copy toast", async () => {
    platform.isMac = true;
    pointerOn(NOTCH);
    setup({ outputAction: "clipboard" });
    act(() => {
      window.dispatchEvent(new CustomEvent("yapstack:dictation-start", { detail: { slotId: "s1" } }));
    });
    await waitFor(() => expect(toNotch()).toContain("phase:recording"));
    const id = vi.mocked(commands.startLiveTranscription).mock.lastCall![0].session_id;
    act(() => {
      handlers[EVENTS.LIVE_TRANSCRIPTION_SEGMENT]({ source_kind: "dictation", session_id: id, segments: [{ text: "hello there" }] });
      handlers[EVENTS.SESSION_PART_READY]({ session_id: id, file_path: "/a.wav", duration_seconds: 2 });
      window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
      handlers[EVENTS.LIVE_TRANSCRIPTION_STATUS]({ source_kind: "dictation", session_id: id, phase: "Stopped" });
    });
    await waitFor(() => expect(flashes()).toHaveLength(1));
    expect(flashes()[0]).toMatchObject({ kind: "delivered", delivery: "copied" });
    expect(commands.showOverlayPanel).not.toHaveBeenCalled();
    expect(pillStates()).toEqual([]);
    expect(toNotch().filter((e) => e !== "phase:recording")).toEqual([
      "phase:transcribing",
      "phase:idle",
      "flash:delivered",
    ]);
    expect(vi.mocked(emitTo).mock.calls.find(([, name]) => name === EVENTS.AMBIENT_DICTATION)?.[2]).toEqual({
      state: "recording",
      slotName: "Email",
    });
  });

  it("toasts a dictation that caught nothing in the notch, with the slot's shortcut", async () => {
    platform.isMac = true;
    pointerOn(NOTCH);
    setup({ defaultBinding: "Control+Shift+D" });
    await dictate("thanks for watching");
    await waitFor(() => expect(flashes()).toHaveLength(1));
    expect(flashes()[0]).toMatchObject({ kind: "dictation-issue", issue: "no-speech", retry: { hold: true } });
    // The live wings end before the toast shows.
    const sent = toNotch();
    expect(sent.indexOf("phase:idle")).toBeLessThan(sent.indexOf("flash:dictation-issue"));
    expect(commands.showOverlayPanel).not.toHaveBeenCalled();
    expect(pillStates()).toEqual([]);
  });

  it.each([
    ["a Mac display without a notch", true],
    ["an external display on a notched Mac", true],
    ["Windows", false],
  ] as const)("keeps the pill as today on %s, with nothing for the notch", async (_, mac) => {
    platform.isMac = mac;
    pointerOn(MENU_BAR);
    setup();
    await dictate("thanks for watching");
    await waitFor(() => expect(pillStates()).toContain("no-speech"));
    expect(pill("show")).toBe(1);
    expect(toNotch()).toEqual([]);
  });
  /** Starts a dictation and waits until it is recording on its surface. */
  async function startRecording() {
    act(() => {
      window.dispatchEvent(new CustomEvent("yapstack:dictation-start", { detail: { slotId: "s1" } }));
    });
    await waitFor(() => expect(pill("show") === 1 || toNotch().includes("phase:recording")).toBe(true));
  }

  it("moves a notch dictation to the pill when the lid closes", async () => {
    platform.isMac = true;
    pointerOn(NOTCH);
    setup();
    await startRecording();
    expect(pill("show")).toBe(0);
    await act(async () => handlers[EVENTS.SCREENS_CHANGED]({ notch: false }));
    await waitFor(() => expect(pill("show")).toBe(1));
    expect(toNotch()).toEqual(["phase:recording", "phase:idle"]);
    expect(pillStates()).toEqual(["recording"]);
  });

  it("leaves the notch idle when the lid closes as recording turns to transcribing", async () => {
    platform.isMac = true;
    pointerOn(NOTCH);
    setup();
    await startRecording();
    // Hold the notch's idle in flight, so the stop lands mid-handover.
    let release = () => {};
    vi.mocked(emitTo).mockImplementation(async (_to, name, payload) => {
      if (name === EVENTS.AMBIENT_DICTATION && (payload as { state: string }).state === "idle") {
        await new Promise<void>((resolve) => (release = resolve));
      }
    });
    await act(async () => {
      void handlers[EVENTS.SCREENS_CHANGED]({ notch: false });
    });
    act(() => {
      window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
    });
    await act(async () => release());
    await waitFor(() => expect(pillStates()).toContain("transcribing"));
    const sent = toNotch();
    expect(sent[sent.length - 1]).toBe("phase:idle");
    expect(sent).not.toContain("phase:transcribing");
  });

  it("keeps a notch dictation in the notch while a notch is left", async () => {
    platform.isMac = true;
    pointerOn(NOTCH);
    setup();
    await startRecording();
    await act(async () => handlers[EVENTS.SCREENS_CHANGED]({ notch: true }));
    expect(pill("show")).toBe(0);
    expect(toNotch()).toEqual(["phase:recording"]);
  });

  it("places a live pill again when a display goes", async () => {
    platform.isMac = true;
    pointerOn(MENU_BAR);
    setup();
    await startRecording();
    await act(async () => handlers[EVENTS.SCREENS_CHANGED]({ notch: false }));
    await waitFor(() => expect(pill("show")).toBe(2));
    expect(toNotch()).toEqual([]);
  });

  it("leaves the surfaces alone when no dictation is live", async () => {
    platform.isMac = true;
    setup();
    await act(async () => handlers[EVENTS.SCREENS_CHANGED]({ notch: false }));
    expect(pill("show")).toBe(0);
    expect(toNotch()).toEqual([]);
  });
});
