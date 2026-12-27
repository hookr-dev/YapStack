import { renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  tauriCommandsMock,
  tauriCoreMock,
  tauriDpiMock,
  tauriEventMock,
  tauriGlobalShortcutMock,
  tauriSqlMock,
  tauriWebviewWindowMock,
  tauriWindowMock,
} from "@/test/tauri-mocks";

const { insertDictationHistoryMock } = vi.hoisted(() => ({
  insertDictationHistoryMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-global-shortcut", () => tauriGlobalShortcutMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@aptabase/tauri", () => ({ trackEvent: vi.fn().mockResolvedValue(undefined) }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));
vi.mock("@/lib/db", async () => {
  const actual = await vi.importActual<typeof import("@/lib/db")>("@/lib/db");
  return { ...actual, insertDictationHistory: insertDictationHistoryMock };
});

import { emit, listen } from "@tauri-apps/api/event";
import { commands } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { EVENTS } from "@/lib/events";
import { useDictation } from "./useDictation";

type Handler = (e: { payload: unknown }) => void;

function backendEmit(event: string, payload: unknown) {
  for (const [name, handler] of vi.mocked(listen).mock.calls) {
    if (name === event) (handler as Handler)({ payload });
  }
}

function pillStates() {
  return vi
    .mocked(emit)
    .mock.calls.filter(([name]) => name === EVENTS.DICTATION_STATE)
    .map(([, payload]) => (payload as { state: string }).state);
}

function start() {
  window.dispatchEvent(new CustomEvent("yapstack:dictation-start", { detail: { slotId: "slot-plain" } }));
}

async function dictate() {
  start();
  await waitFor(() => expect(commands.startLiveTranscription).toHaveBeenCalled());
  const sessionId = vi.mocked(commands.startLiveTranscription).mock.calls[0][0].session_id;
  await waitFor(() => expect(pillStates()).toContain("recording"));
  backendEmit(EVENTS.LIVE_TRANSCRIPTION_SEGMENT, {
    source_kind: "dictation",
    session_id: sessionId,
    segments: [{ text: "send the report by friday" }],
  });
  window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
  await waitFor(() => expect(commands.stopLiveTranscription).toHaveBeenCalled());
  backendEmit(EVENTS.LIVE_TRANSCRIPTION_STATUS, {
    source_kind: "dictation",
    session_id: sessionId,
    phase: "Stopped",
    transcription_complete: true,
  });
  await waitFor(() => expect(insertDictationHistoryMock).toHaveBeenCalled(), { timeout: 3000 });
}

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(emit).mockResolvedValue(undefined);
  insertDictationHistoryMock.mockResolvedValue(undefined);
  useAppStore.setState((s) => ({
    enginePhase: "ready",
    captureStatus: { state: "Capturing", mic_active: true } as never,
    settings: {
      ...s.settings,
      dictationDuckEnabled: false,
      dictation: {
        ...s.settings.dictation,
        enabled: true,
        slots: [
          {
            id: "slot-plain",
            name: "Plain",
            enabled: true,
            style: "standard",
            model: "off",
            prompt: "",
            outputAction: "paste",
            defaultBinding: "Control+Shift+D",
          },
        ],
      },
    },
  }));
});

afterEach(() => {
  vi.useRealTimers();
});

describe("useDictation outcome hold", () => {
  it("does not let the last dictation's outcome timer hide the next dictation's pill", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(commands.clipboardPaste).mockResolvedValueOnce({
      status: "error",
      error: { kind: "Internal", message: "nope" },
    });
    vi.spyOn(console, "error").mockImplementation(() => {});
    renderHook(() => useDictation());
    await dictate();
    await vi.advanceTimersByTimeAsync(0);
    expect(pillStates()[pillStates().length - 1]).toBe("error");

    start();
    await waitFor(() => expect(commands.startLiveTranscription).toHaveBeenCalledTimes(2));
    vi.mocked(commands.hideOverlayPanel).mockClear();
    vi.advanceTimersByTime(10_000);

    expect(commands.hideOverlayPanel).not.toHaveBeenCalled();
  });
});
