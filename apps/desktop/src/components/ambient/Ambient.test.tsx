import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { tauriCommandsMock, tauriEventMock } from "@/test/tauri-mocks";
import { emit, listen } from "@tauri-apps/api/event";
import { commands, type AmbientDisplay, type ShellPresence } from "@/lib/tauri";
import { EVENTS } from "@/lib/events";
import { Ambient, BLOCKED_CARD_MS, DWELL_MS, FLASH_MS, GRACE_MS } from "./Ambient";
import { GLANCE_HOLD_MS } from "./model";

vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const platform = vi.hoisted(() => ({ isMac: true }));
vi.mock("@/lib/utils", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/utils")>()),
  get isMac() {
    return platform.isMac;
  },
}));

let handlers: Record<string, (payload: unknown) => void> = {};
/** Lets the fit replies and the spring's settle land. */
const flush = async () => {
  for (let i = 0; i < 4; i++) await act(async () => {});
};
const fire = async (event: string, payload?: unknown) => {
  act(() => handlers[event](payload));
  await flush();
};
const tick = async (ms: number) => {
  act(() => vi.advanceTimersByTime(ms));
  await flush();
};
const emitted = (event: string) =>
  vi.mocked(emit).mock.calls.filter(([name]) => name === event).map(([, p]) => p);
const lastFit = () => vi.mocked(commands.fitAmbient).mock.lastCall;
/** Ends the outgoing layers' fades, which jsdom never runs. */
const endFades = async () => {
  act(() => {
    for (const el of document.querySelectorAll("[data-outgoing]")) fireEvent.animationEnd(el);
  });
  await flush();
};

const presence = (p: Partial<ShellPresence> = {}): ShellPresence => ({
  seq: 1,
  state: "rewind_on",
  title: "Ready",
  detail: null,
  kept: "Keeping recent sound in memory · nothing saved",
  action: null,
  ...p,
});

async function mount(display: AmbientDisplay, p?: Partial<ShellPresence>) {
  vi.mocked(commands.getShellPresence).mockResolvedValue(presence(p));
  vi.mocked(commands.fitAmbient).mockResolvedValue({ status: "ok", data: display });
  render(<Ambient />);
  await flush();
}

beforeEach(() => {
  vi.clearAllMocks();
  platform.isMac = true;
  handlers = {};
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    handlers[event as string] = (payload) => handler({ payload } as Parameters<typeof handler>[0]);
    return () => {};
  });
  // Springs snap under reduced motion, so each face lands in one step.
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      matches: query.includes("reduce"),
      media: query,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })),
  });
});

afterEach(() => {
  vi.useRealTimers();
});

const NOTCH: AmbientDisplay = { kind: "notch", width: 191, height: 32 };
/** The notch's one window: the 460-pt card, its shadow and overshoot, and
 *  room below the notch for the card's body. */
const STAGE = [524, 184] as const;
/** The shape's rect, centred at the top of the notch's window. */
const atTop = (width: number, height = 32) => ({ x: (524 - width) / 2, y: 0, width, height });
const TASKBAR: AmbientDisplay = { kind: "pill", anchor: "bottom" };
const MENU_BAR: AmbientDisplay = { kind: "pill", anchor: "top" };

describe("Ambient", () => {
  it("asks main for a snapshot once it listens, and rests on the bare notch", async () => {
    await mount(NOTCH);
    expect(emitted(EVENTS.AMBIENT_REQUEST_SNAPSHOT)).toHaveLength(1);
    expect(lastFit()).toEqual([...STAGE, false, atTop(191)]);
    expect(screen.getByRole("status").textContent).toBe("");
  });

  it("grows live wings while recording and streams levels only then", async () => {
    await mount(NOTCH, { state: "capture", title: "Recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() - 65_000 } });
    await endFades();
    expect(screen.getByText("1:05")).toBeInTheDocument();
    expect(screen.getAllByTestId("level-bar")).toHaveLength(4);
    // Two 40-pt wings beside the notch, and levels on, in the same window.
    expect(lastFit()).toEqual([...STAGE, true, atTop(191 + 80)]);

    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: null });
    await fire(EVENTS.SHELL_PRESENCE, presence({ seq: 2 }));
    await endFades();
    expect(screen.queryAllByTestId("level-bar")).toHaveLength(0);
    expect(lastFit()).toEqual([...STAGE, false, atTop(191)]);
  });

  it("shows Dictating wings without a recording", async () => {
    await mount(NOTCH, { state: "capture", title: "Dictating" });
    expect(screen.getByLabelText("Dictating")).toBeInTheDocument();
    expect(screen.getAllByTestId("level-bar")).toHaveLength(7);
  });

  it("borrows the surface for an event, then gives it back", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_FLASH, { kind: "saved", title: "Standup", seconds: 754 });
    expect(screen.getByText("Saved")).toBeInTheDocument();
    expect(screen.getByText("Standup")).toBeInTheDocument();
    expect(screen.getByText("12:34")).toBeInTheDocument();

    await fire(EVENTS.DICTATION_STATE, { state: "pasted" });
    expect(screen.getByText("Pasted")).toBeInTheDocument();
    await tick(FLASH_MS - 1);
    expect(screen.getByText("Pasted")).toBeInTheDocument();
    await tick(1);
    await endFades();
    expect(screen.queryByText("Pasted")).not.toBeInTheDocument();
  });

  it("restarts into an update from the event's own button", async () => {
    await mount(NOTCH);
    await fire(EVENTS.AMBIENT_FLASH, { kind: "update" });
    expect(screen.getByText("Update ready")).toBeInTheDocument();
    act(() => screen.getByRole("button", { name: "Restart" }).click());
    await flush();
    expect(emitted(EVENTS.TRAY_PANEL_RUN)).toEqual(["install_update"]);
    expect(screen.getByText("Update ready")).toBeInTheDocument();
  });

  it("opens the fix card once for a blocked mic, then holds a red wing", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    await mount(NOTCH, {
      state: "needs_you",
      title: "Microphone unavailable",
      action: { kind: "open_audio_settings", label: "Open settings" },
    });
    expect(screen.getByText("Microphone unavailable")).toBeInTheDocument();
    const fix = screen.getByRole("button", { name: "Open settings" });
    await tick(BLOCKED_CARD_MS);
    await endFades();
    expect(fix).not.toBeInTheDocument();
    expect(screen.getByText("Mic unavailable")).toBeInTheDocument();

    // The same blocked state doesn't reopen the card.
    await fire(EVENTS.SHELL_PRESENCE, presence({ seq: 2, state: "needs_you", title: "Microphone unavailable" }));
    expect(screen.queryByRole("button", { name: "Open settings" })).not.toBeInTheDocument();
  });

  it("runs the blocked fix through main", async () => {
    await mount(NOTCH, {
      state: "needs_you",
      title: "Speech recognition didn't load",
      action: { kind: "retry_speech", label: "Retry" },
    });
    act(() => screen.getByRole("button", { name: "Retry" }).click());
    await flush();
    expect(emitted(EVENTS.TRAY_PANEL_RUN)).toEqual(["retry_speech"]);
    expect(screen.getByText("Speech failed")).toBeInTheDocument();
  });

  it("glances after a dwell and closes after the grace", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_HOVER, true);
    await tick(DWELL_MS - 1);
    expect(screen.queryByLabelText("Rewind")).not.toBeInTheDocument();
    await tick(1);
    expect(screen.getByLabelText("Rewind")).toBeInTheDocument();
    // Ready: the glyph takes the status dot's green on the hud.
    expect(screen.getByLabelText("Rewind")).toHaveClass("text-hud-ready");

    // Past the glance's minimum hold, a leave closes after the grace.
    await tick(GLANCE_HOLD_MS);
    await fire(EVENTS.AMBIENT_HOVER, false);
    await tick(GRACE_MS - 1);
    await fire(EVENTS.AMBIENT_HOVER, true);
    await tick(GRACE_MS);
    expect(screen.getByLabelText("Rewind")).toBeInTheDocument();
    await fire(EVENTS.AMBIENT_HOVER, false);
    await tick(GRACE_MS);
    await endFades();
    expect(screen.queryByLabelText("Rewind")).not.toBeInTheDocument();
  });

  it("holds a glance open a moment even if the pointer leaves at once", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_HOVER, true);
    await tick(DWELL_MS);
    await fire(EVENTS.AMBIENT_HOVER, false);
    await tick(GRACE_MS);
    expect(screen.getByLabelText("Rewind").closest("[data-outgoing]")).toBeNull();
    await tick(GLANCE_HOLD_MS - GRACE_MS);
    // Closed: the glance's content fades out instead of vanishing.
    const leaving = screen.getByLabelText("Rewind").closest("[data-outgoing]");
    expect(leaving).toHaveAttribute("inert");
    expect(leaving).toHaveAttribute("aria-hidden", "true");
    await endFades();
    expect(screen.queryByLabelText("Rewind")).not.toBeInTheDocument();
  });

  it("draws every notch face in one window, and reports where the shape is", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_HOVER, true);
    await tick(DWELL_MS);
    // Lifted: 191 + two 40-pt wings + 16, and at least 38 tall.
    expect(lastFit()).toEqual([...STAGE, false, atTop(287, 38)]);
    act(() => screen.getByRole("status").click());
    await flush();
    expect(lastFit()?.[3]).toEqual(atTop(460, 32));
    act(() => screen.getByRole("status").click());
    await flush();
    const sizes = vi
      .mocked(commands.fitAmbient)
      .mock.calls.filter(([width]) => width > 0)
      .map(([width, height]) => [width, height]);
    expect(new Set(sizes.map(String))).toEqual(new Set([String(STAGE)]));
  });

  it("opens the live card on click and stops the recording from it", async () => {
    await mount(NOTCH, { state: "capture", title: "Recording", kept: "Saving to your recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() } });
    act(() => screen.getByRole("status").click());
    await flush();
    expect(screen.getByText("Standup")).toBeInTheDocument();
    expect(lastFit()?.slice(0, 2)).toEqual([...STAGE]);
    expect(lastFit()?.[3]?.width).toBe(460);
    act(() => screen.getByRole("button", { name: "Stop" }).click());
    await flush();
    expect(emitted(EVENTS.TRAY_STOP_SESSION)).toHaveLength(1);
    expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument();
  });

  it("hides and reappears on the display the pointer settled on", async () => {
    await mount(NOTCH, { state: "capture", title: "Recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() } });
    vi.mocked(commands.fitAmbient).mockClear();
    vi.mocked(commands.fitAmbient).mockResolvedValue({ status: "ok", data: MENU_BAR });
    await fire(EVENTS.AMBIENT_DISPLAY_CHANGED);
    const fits = vi.mocked(commands.fitAmbient).mock.calls;
    expect(fits[0]).toEqual([0, 0, false, null]);
    // A fresh pill under the external display's menu bar, levels on.
    expect(lastFit()?.[0]).toBeGreaterThan(0);
    expect(lastFit()?.[2]).toBe(true);
    expect(screen.getAllByTestId("level-bar")).toHaveLength(4);
  });

  it("refits after a move between two alike displays", async () => {
    platform.isMac = false;
    await mount(TASKBAR, { state: "capture", title: "Recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() } });
    const shown = lastFit();
    vi.mocked(commands.fitAmbient).mockClear();
    await fire(EVENTS.AMBIENT_DISPLAY_CHANGED);
    expect(vi.mocked(commands.fitAmbient).mock.calls[0]).toEqual([0, 0, false, null]);
    expect(lastFit()).toEqual(shown);
  });

  it("holds a move while the card is open", async () => {
    await mount(NOTCH, { state: "capture", title: "Recording", kept: "Saving to your recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() } });
    act(() => screen.getByRole("status").click());
    await flush();
    vi.mocked(commands.fitAmbient).mockClear();
    await fire(EVENTS.AMBIENT_DISPLAY_CHANGED);
    expect(vi.mocked(commands.fitAmbient).mock.calls).not.toContainEqual([0, 0, false, null]);
    act(() => screen.getByRole("button", { name: "Stop" }).click());
    await flush();
    expect(vi.mocked(commands.fitAmbient).mock.calls).toContainEqual([0, 0, false, null]);
  });

  it("stays hidden while idle on a pill display", async () => {
    platform.isMac = false;
    await mount(TASKBAR);
    expect(lastFit()).toEqual([0, 0, false, null]);
    expect(screen.getByRole("status").textContent).toBe("");
  });

  it("makes way for the dictation pill above the taskbar", async () => {
    platform.isMac = false;
    await mount(TASKBAR, { state: "capture", title: "Recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() } });
    expect(lastFit()?.[0]).toBeGreaterThan(0);
    await fire(EVENTS.OVERLAY_PANEL_VISIBILITY, { label: "dictation", visible: true });
    await endFades();
    expect(screen.queryAllByTestId("level-bar")).toHaveLength(0);
    expect(lastFit()).toEqual([0, 0, false, null]);
    await fire(EVENTS.OVERLAY_PANEL_VISIBILITY, { label: "dictation", visible: false });
    expect(screen.getAllByTestId("level-bar")).toHaveLength(4);
  });

  it("lifts the pill when the pointer rests on it on Windows", async () => {
    platform.isMac = false;
    await mount(TASKBAR, { state: "capture", title: "Recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() } });
    // A 32-pt pill, its 12-pt gap to the taskbar and a 24-pt shadow pad.
    expect(lastFit()?.[1]).toBe(68);
    vi.useFakeTimers();
    fireEvent.pointerEnter(screen.getByRole("status"));
    await tick(DWELL_MS);
    expect(lastFit()?.[1]).toBe(72);
    fireEvent.pointerLeave(screen.getByRole("status"));
    await tick(GLANCE_HOLD_MS);
    expect(lastFit()?.[1]).toBe(68);
  });
});
