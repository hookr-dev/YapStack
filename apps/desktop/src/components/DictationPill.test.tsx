import { act, render, screen, cleanup } from "@testing-library/react";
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
import { listen } from "@tauri-apps/api/event";
import { EVENTS, type AudioLevelEvent, type DictationStateEvent } from "@/lib/events";
import { DictationPill } from "./DictationPill";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

let emitDictation: (payload: DictationStateEvent) => void;
let emitLevel: (payload: AudioLevelEvent) => void;

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    const send = (payload: unknown) =>
      handler({ payload } as Parameters<typeof handler>[0]);
    if (event === EVENTS.DICTATION_STATE) emitDictation = send;
    if (event === EVENTS.AUDIO_LEVEL) emitLevel = send;
    return () => {};
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const SHORTCUT = { keys: "⌃⇧D", hold: true };

async function renderPill() {
  render(<DictationPill />);
  // Let both listeners register.
  await act(async () => {});
}

function barHeights() {
  return screen.getAllByTestId("level-bar").map((bar) => parseFloat(bar.style.height));
}

describe("DictationPill", () => {
  it("names the slot in the tab above the capsule", async () => {
    await renderPill();
    act(() => emitDictation({ state: "recording", slotName: "Email" }));
    expect(screen.getByText("Email")).toBeInTheDocument();
  });

  it("counts up while dictating", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
    await renderPill();
    act(() => emitDictation({ state: "recording", slotName: "Email" }));
    expect(screen.getByText("0:00")).toBeInTheDocument();
    act(() => vi.advanceTimersByTime(3_100));
    expect(screen.getByText("0:03")).toBeInTheDocument();
  });

  it("drives the bars from the mic level, newest in the middle", async () => {
    await renderPill();
    act(() => emitDictation({ state: "recording" }));
    // Silent bars rest as 3px dots.
    expect(new Set(barHeights())).toEqual(new Set([3]));

    act(() => emitLevel({ source: "mic", level: 0.9, seq: 1 }));
    const heights = barHeights();
    expect(heights[3]).toBeCloseTo(0.9 * 18);
    expect(heights[0]).toBe(3);

    act(() => emitLevel({ source: "system", level: 0.1, seq: 1 }));
    expect(barHeights()).toEqual(heights);
  });

  it("says when the mic hears nothing, still capturing", async () => {
    await renderPill();
    act(() => emitDictation({ state: "no-input" }));
    expect(screen.getByText("No sound from the mic")).toBeInTheDocument();
    expect(screen.getAllByTestId("level-bar")).toHaveLength(7);
  });

  it.each([
    ["transcribing", "Transcribing"],
    ["processing", "Processing"],
  ] as const)("shows %s as %s", async (state, text) => {
    await renderPill();
    act(() => emitDictation({ state, shortcut: SHORTCUT }));
    expect(screen.getByRole("status")).toHaveTextContent(text);
    expect(screen.queryByTestId("level-bar")).not.toBeInTheDocument();
  });

  it.each([
    ["no-speech", "Didn't catch that", "· hold ⌃⇧D to try again"],
    ["error", "Dictation failed", "· hold ⌃⇧D to try again"],
  ] as const)("names the failure and the way to retry: %s", async (state, text, hint) => {
    await renderPill();
    act(() => emitDictation({ state, shortcut: SHORTCUT }));
    expect(screen.getByText(text)).toBeInTheDocument();
    expect(screen.getByText(hint)).toBeInTheDocument();
  });

  it("says when a failed dictation's audio was kept", async () => {
    await renderPill();
    act(() => emitDictation({ state: "error", audioKept: true, shortcut: SHORTCUT }));
    expect(screen.getByRole("status")).toHaveTextContent(
      /^Dictation failed, audio kept · hold ⌃⇧D to try again$/,
    );
  });

  it("says press for a toggle shortcut and drops the hint without one", async () => {
    await renderPill();
    act(() => emitDictation({ state: "error", shortcut: { keys: "⌃⇧D", hold: false } }));
    expect(screen.getByText("· press ⌃⇧D to try again")).toBeInTheDocument();
    act(() => emitDictation({ state: "error" }));
    expect(screen.getByRole("status")).toHaveTextContent(/^Dictation failed$/);
  });

  it("leads with an AI failure's reason over a failed paste", async () => {
    await renderPill();
    act(() =>
      emitDictation({
        state: "error",
        reason: "The API key was rejected.",
        shortcut: { keys: "⌃⇧D", hold: true },
      }),
    );
    expect(screen.getByRole("status")).toHaveTextContent(
      /^The API key was rejected\. · hold ⌃⇧D to try again$/,
    );
  });

  it("never grows wider than its window allows", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ width: 500 } as DOMRect);
    await renderPill();
    act(() => emitDictation({ state: "error", shortcut: SHORTCUT }));
    expect(screen.getByRole("status").parentElement).toHaveStyle({ width: "336px" });
  });
});
