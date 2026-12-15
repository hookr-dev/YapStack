import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { tauriCommandsMock, tauriEventMock } from "@/test/tauri-mocks";
import { emit, listen } from "@tauri-apps/api/event";
import { commands, type AmbientDisplay, type ShellPresence } from "@/lib/tauri";
import {
  EVENTS,
  type DeliveryFlash,
  type AmbientDictationEvent,
  type DictationIssueFlash,
  type InsightStateEvent,
} from "@/lib/events";
import { Ambient, BLOCKED_CARD_MS, DWELL_MS, GRACE_MS } from "./Ambient";
import { ATTENTION_MS, FLASH_MS, RESUME_MIN_MS } from "./toast";
import { DRAWER_BODY_MAX, GLANCE_HOLD_MS } from "./model";
import { TEAR_DISTANCE } from "./drawer";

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
const delivered = (d: Partial<DeliveryFlash> = {}): DeliveryFlash => ({
  kind: "delivered",
  delivery: "pasted",
  reason: null,
  ...d,
});

describe("Ambient", () => {
  it("asks main for a snapshot once it listens, and rests on the bare notch", async () => {
    await mount(NOTCH);
    expect(emitted(EVENTS.AMBIENT_REQUEST_SNAPSHOT)).toHaveLength(1);
    expect(lastFit()).toEqual([...STAGE, false, atTop(191)]);
    expect(screen.getByRole("status").textContent).toBe("");
  });

  it("grows live wings while recording and streams levels only then", async () => {
    await mount(NOTCH, { state: "capture", title: "Recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() - 65_000 }, insight: null });
    await endFades();
    expect(screen.getByText("1:05")).toBeInTheDocument();
    expect(screen.getAllByTestId("level-bar")).toHaveLength(4);
    // Two 40-pt wings beside the notch, and levels on, in the same window.
    expect(lastFit()).toEqual([...STAGE, true, atTop(191 + 80)]);

    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: null, insight: null });
    await fire(EVENTS.SHELL_PRESENCE, presence({ seq: 2 }));
    await endFades();
    expect(screen.queryAllByTestId("level-bar")).toHaveLength(0);
    expect(lastFit()).toEqual([...STAGE, false, atTop(191)]);
  });

  it("borrows the surface for an event, then gives it back", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_FLASH, { kind: "saved", title: "Standup", seconds: 754 });
    expect(screen.getByText("Saved")).toBeInTheDocument();
    expect(screen.getByText("Standup")).toBeInTheDocument();
    expect(screen.getByText("12:34")).toBeInTheDocument();

    await fire(EVENTS.AMBIENT_FLASH, delivered());
    expect(screen.getByText("Pasted")).toBeInTheDocument();
    await tick(FLASH_MS - 1);
    expect(screen.getByText("Pasted")).toBeInTheDocument();
    await tick(1);
    await endFades();
    expect(screen.queryByText("Pasted")).not.toBeInTheDocument();
  });

  it("toasts a failed AI rewrite for longer, with its reason and Open provider", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_FLASH, delivered({ reason: "The AI rewrite failed." }));
    expect(screen.getByText("Pasted as spoken")).toBeInTheDocument();
    expect(screen.getByText("The AI rewrite failed.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Open provider" })).toBeInTheDocument();
    await tick(FLASH_MS);
    expect(screen.getByText("Pasted as spoken")).toBeInTheDocument();
    await tick(ATTENTION_MS - FLASH_MS);
    await endFades();
    expect(screen.queryByText("Pasted as spoken")).not.toBeInTheDocument();
  });

  it("hands Open provider to main and closes the toast", async () => {
    await mount(NOTCH);
    await fire(EVENTS.AMBIENT_FLASH, delivered({ delivery: "copied", reason: "The AI rewrite failed." }));
    expect(screen.getByText("Copied as spoken")).toBeInTheDocument();
    act(() => screen.getByRole("button", { name: "Open provider" }).click());
    await flush();
    await endFades();
    expect(emitted(EVENTS.DICTATION_OPEN_AI_SETTINGS)).toHaveLength(1);
    // The button press doesn't open the card underneath.
    expect(screen.queryByText("Open YapStack")).not.toBeInTheDocument();
    expect(screen.queryByText("Copied as spoken")).not.toBeInTheDocument();
  });

  it("holds a toast while the pointer rests on it", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_FLASH, delivered());
    await tick(FLASH_MS - 500);
    await fire(EVENTS.AMBIENT_HOVER, true);
    await tick(10_000);
    expect(screen.getByText("Pasted")).toBeInTheDocument();
    // Back on its countdown, with at least the floor left.
    await fire(EVENTS.AMBIENT_HOVER, false);
    await tick(RESUME_MIN_MS - 1);
    expect(screen.getByText("Pasted")).toBeInTheDocument();
    await tick(1);
    await endFades();
    expect(screen.queryByText("Pasted")).not.toBeInTheDocument();
  });

  it("starts a toast held when the pointer is already on the surface", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_HOVER, true);
    await fire(EVENTS.AMBIENT_FLASH, delivered());
    await tick(ATTENTION_MS * 2);
    expect(screen.getByText("Pasted")).toBeInTheDocument();
  });

  it("carries a toast to the display the pointer settled on", async () => {
    await mount(NOTCH);
    await fire(EVENTS.AMBIENT_FLASH, delivered());
    vi.mocked(commands.fitAmbient).mockClear();
    vi.mocked(commands.fitAmbient).mockResolvedValue({ status: "ok", data: MENU_BAR });
    await fire(EVENTS.AMBIENT_DISPLAY_CHANGED);
    expect(vi.mocked(commands.fitAmbient).mock.calls[0]).toEqual([0, 0, false, null]);
    expect(lastFit()?.[0]).toBeGreaterThan(0);
    expect(screen.getByText("Pasted")).toBeInTheDocument();
  });

  it("lets a held toast run on once the pointer moves to another display", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_FLASH, delivered());
    await fire(EVENTS.AMBIENT_HOVER, true);
    vi.mocked(commands.fitAmbient).mockResolvedValue({ status: "ok", data: MENU_BAR });
    await fire(EVENTS.AMBIENT_DISPLAY_CHANGED);
    expect(screen.getByText("Pasted")).toBeInTheDocument();
    await tick(FLASH_MS);
    await endFades();
    expect(screen.queryByText("Pasted")).not.toBeInTheDocument();
  });

  it("toasts on the taskbar pill once the dictation pill closes", async () => {
    platform.isMac = false;
    await mount(TASKBAR);
    await fire(EVENTS.OVERLAY_PANEL_VISIBILITY, { label: "dictation", visible: true });
    await fire(EVENTS.AMBIENT_FLASH, delivered({ delivery: "copied" }));
    expect(lastFit()).toEqual([0, 0, false, null]);
    await fire(EVENTS.OVERLAY_PANEL_VISIBILITY, { label: "dictation", visible: false });
    expect(screen.getByText("Copied")).toBeInTheDocument();
    expect(screen.getByText("Ctrl+V to paste")).toBeInTheDocument();
    expect(lastFit()?.[0]).toBeGreaterThan(0);
  });

  it("drops a delivery toast once the next dictation's pill shows", async () => {
    platform.isMac = false;
    await mount(TASKBAR);
    await fire(EVENTS.AMBIENT_FLASH, delivered({ reason: "The API key was rejected." }));
    expect(screen.getByRole("button", { name: "Open provider" })).toBeInTheDocument();
    await fire(EVENTS.OVERLAY_PANEL_VISIBILITY, { label: "dictation", visible: true });
    await fire(EVENTS.OVERLAY_PANEL_VISIBILITY, { label: "dictation", visible: false });
    await endFades();
    expect(screen.queryByRole("button", { name: "Open provider" })).not.toBeInTheDocument();
  });

  it("restarts into an update from the event's own button", async () => {
    await mount(NOTCH);
    await fire(EVENTS.AMBIENT_FLASH, { kind: "update" });
    expect(screen.getByText("Update ready")).toBeInTheDocument();
    act(() => screen.getByRole("button", { name: "Restart" }).click());
    await flush();
    expect(emitted(EVENTS.SHELL_RUN)).toEqual(["install_update"]);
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
    expect(emitted(EVENTS.SHELL_RUN)).toEqual(["retry_speech"]);
    expect(screen.getByText("Speech didn't load")).toBeInTheDocument();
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
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() }, insight: null });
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
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() }, insight: null });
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
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() }, insight: null });
    const shown = lastFit();
    vi.mocked(commands.fitAmbient).mockClear();
    await fire(EVENTS.AMBIENT_DISPLAY_CHANGED);
    expect(vi.mocked(commands.fitAmbient).mock.calls[0]).toEqual([0, 0, false, null]);
    expect(lastFit()).toEqual(shown);
  });

  it("holds a move while the card is open", async () => {
    await mount(NOTCH, { state: "capture", title: "Recording", kept: "Saving to your recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() }, insight: null });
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
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() }, insight: null });
    expect(lastFit()?.[0]).toBeGreaterThan(0);
    await fire(EVENTS.OVERLAY_PANEL_VISIBILITY, { label: "dictation", visible: true });
    await endFades();
    expect(screen.queryAllByTestId("level-bar")).toHaveLength(0);
    expect(lastFit()).toEqual([0, 0, false, null]);
    await fire(EVENTS.OVERLAY_PANEL_VISIBILITY, { label: "dictation", visible: false });
    expect(screen.getAllByTestId("level-bar")).toHaveLength(4);
  });

  it("lifts the pill when Rust reports the pointer resting on it on Windows", async () => {
    platform.isMac = false;
    await mount(TASKBAR, { state: "capture", title: "Recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() }, insight: null });
    // A 32-pt pill, its 12-pt gap to the taskbar and a 24-pt shadow pad.
    expect(lastFit()?.[1]).toBe(68);
    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_HOVER, true);
    await tick(DWELL_MS);
    expect(lastFit()?.[1]).toBe(72);
    await fire(EVENTS.AMBIENT_HOVER, false);
    await tick(GLANCE_HOLD_MS);
    expect(lastFit()?.[1]).toBe(68);
  });
});

describe("Ambient dictation in the notch", () => {
  const phase = (state: AmbientDictationEvent["state"], slotName = "Email") =>
    fire(EVENTS.AMBIENT_DICTATION, state === "idle" ? { state } : { state, slotName });
  const issue = (d: Partial<DictationIssueFlash> = {}): DictationIssueFlash => ({
    kind: "dictation-issue",
    issue: "no-speech",
    retry: { keys: "⌃⇧D", hold: true },
    ...d,
  });
  const hat = () => screen.queryByText("Email");

  it("records in the wings: dot and levels, the time, and the slot's name in a bottom hat", async () => {
    await mount(NOTCH, { state: "capture", title: "Dictating" });
    vi.useFakeTimers();
    await phase("recording");
    await endFades();
    expect(screen.getByText("Dictating")).toHaveClass("sr-only");
    expect(screen.getAllByTestId("level-bar")).toHaveLength(4);
    expect(screen.getByText("0:00")).toBeInTheDocument();
    // The hat hangs from the band's bottom, below the wings.
    expect(hat()?.parentElement).toHaveStyle({ top: "32px" });
    // Levels stream, in the notch's one window.
    expect(lastFit()?.slice(0, 3)).toEqual([...STAGE, true]);
    await tick(3_000);
    expect(screen.getByText("0:03")).toBeInTheDocument();
  });

  it("keeps the hat on a lifted glance, hung from the taller band", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await phase("recording");
    await fire(EVENTS.AMBIENT_HOVER, true);
    await tick(DWELL_MS);
    expect(hat()?.parentElement).toHaveStyle({ top: "38px" });
  });

  it("spins while the words are transcribed and rewritten, levels off, hat kept", async () => {
    await mount(NOTCH);
    await phase("recording");
    await phase("transcribing");
    await endFades();
    expect(screen.getByText("Transcribing")).toBeInTheDocument();
    expect(screen.queryAllByTestId("level-bar")).toHaveLength(0);
    expect(hat()).toBeInTheDocument();
    expect(lastFit()?.[2]).toBe(false);
    await phase("processing");
    expect(screen.getByText("Processing")).toBeInTheDocument();
  });

  it("toasts no sound from the mic, and hands back to the recording when sound returns", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await phase("recording");
    await tick(3_000);
    await fire(EVENTS.AMBIENT_FLASH, issue({ issue: "no-input", retry: null }));
    await endFades();
    expect(screen.getByText("No sound from the mic")).toBeInTheDocument();
    expect(screen.queryByText(/to try again/)).not.toBeInTheDocument();
    expect(hat()).toBeInTheDocument();

    await phase("recording");
    await endFades();
    expect(screen.queryByText("No sound from the mic")).not.toBeInTheDocument();
    expect(screen.getAllByTestId("level-bar")).toHaveLength(4);
    // The same dictation, so the same clock.
    expect(screen.getByText("0:03")).toBeInTheDocument();
  });

  it("lets a no-sound toast run out while the mic stays quiet", async () => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await phase("recording");
    await fire(EVENTS.AMBIENT_FLASH, issue({ issue: "no-input", retry: null }));
    await tick(FLASH_MS);
    await endFades();
    expect(screen.queryByText("No sound from the mic")).not.toBeInTheDocument();
    expect(screen.getAllByTestId("level-bar")).toHaveLength(4);
  });

  it.each([
    ["no-speech", "Didn't catch that"],
    ["error", "Dictation failed"],
  ] as const)("toasts %s with the way to try again, for longer, without the hat", async (kind, title) => {
    await mount(NOTCH);
    vi.useFakeTimers();
    await phase("recording");
    await phase("transcribing");
    await phase("idle");
    await fire(EVENTS.AMBIENT_FLASH, issue({ issue: kind }));
    await endFades();
    expect(screen.getByText(title)).toBeInTheDocument();
    expect(screen.getByText("hold ⌃⇧D to try again")).toBeInTheDocument();
    expect(hat()).not.toBeInTheDocument();
    await tick(FLASH_MS);
    expect(screen.getByText(title)).toBeInTheDocument();
    await tick(ATTENTION_MS - FLASH_MS);
    await endFades();
    expect(screen.queryByText(title)).not.toBeInTheDocument();
    // Back to the bare notch.
    expect(lastFit()?.[3]).toEqual(atTop(191));
  });

  it("gives the surface to a new dictation at once, over the last one's toast", async () => {
    await mount(NOTCH);
    await fire(EVENTS.AMBIENT_FLASH, issue({ issue: "error" }));
    expect(screen.getByText("Dictation failed")).toBeInTheDocument();
    await phase("recording");
    await endFades();
    expect(screen.queryByText("Dictation failed")).not.toBeInTheDocument();
    expect(hat()).toBeInTheDocument();
  });

  it("shows over a recording that runs on underneath, which comes back after", async () => {
    await mount(NOTCH, { state: "capture", title: "Recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: { title: "Standup", startedAt: Date.now() - 65_000 }, insight: null });
    await phase("recording");
    await endFades();
    expect(hat()).toBeInTheDocument();
    expect(screen.queryByText("1:05")).not.toBeInTheDocument();
    await phase("idle");
    await endFades();
    expect(screen.getByText("1:05")).toBeInTheDocument();
    expect(hat()).not.toBeInTheDocument();
  });

  it("lets go at once when the dictation is cancelled", async () => {
    await mount(NOTCH, { state: "capture", title: "Dictating" });
    await phase("recording");
    await phase("idle");
    await endFades();
    expect(screen.getByRole("status").textContent).toBe("");
    expect(lastFit()).toEqual([...STAGE, false, atTop(191)]);
  });

  it("stays in the notch it started in until the dictation ends", async () => {
    await mount(NOTCH);
    await phase("recording");
    vi.mocked(commands.fitAmbient).mockClear();
    vi.mocked(commands.fitAmbient).mockResolvedValue({ status: "ok", data: MENU_BAR });
    await fire(EVENTS.AMBIENT_DISPLAY_CHANGED);
    expect(vi.mocked(commands.fitAmbient).mock.calls).not.toContainEqual([0, 0, false, null]);
    expect(hat()).toBeInTheDocument();
    await phase("idle");
    expect(vi.mocked(commands.fitAmbient).mock.calls).toContainEqual([0, 0, false, null]);
  });

  it("opens the card on a click while transcribing", async () => {
    await mount(NOTCH);
    await phase("recording");
    await phase("transcribing");
    act(() => screen.getByRole("status").click());
    await flush();
    await endFades();
    expect(screen.getAllByText("Transcribing").length).toBeGreaterThan(0);
    expect(screen.getByText("Esc to cancel")).toBeInTheDocument();
    expect(hat()).not.toBeInTheDocument();
  });

  it.each([
    ["under the menu bar", MENU_BAR, true],
    ["above the Windows taskbar", TASKBAR, false],
  ] as const)("shows nothing for a dictation in the floating pill, %s", async (_, display, mac) => {
    platform.isMac = mac;
    await mount(display, { state: "capture", title: "Dictating" });
    expect(lastFit()).toEqual([0, 0, false, null]);
    expect(screen.queryAllByTestId("level-bar")).toHaveLength(0);
  });

  it("rests as the bare notch while a dictation shows in the pill on another display", async () => {
    await mount(NOTCH, { state: "capture", title: "Dictating" });
    expect(lastFit()).toEqual([...STAGE, false, atTop(191)]);
  });
});

describe("Ambient live insights drawer", () => {
  const recording = { title: "Standup", startedAt: Date.now() };
  const view = (p: Partial<InsightStateEvent> = {}): InsightStateEvent => ({
    insightName: "Action items",
    status: "idle",
    content: "- Maya owns the copy pass",
    html: "<ul><li>Maya owns the copy pass</li></ul>",
    generatedAt: new Date(Date.now() - 20_000).toISOString(),
    error: null,
    currentInsightId: "i1",
    slots: [
      { id: "i1", name: "Action items" },
      { id: "i2", name: "Summary" },
    ],
    hideText: false,
    ...p,
  });
  /** The notch's window once a drawer can hang: the card's width, and room
   *  for the tallest drawer, its shadow and overshoot. */
  const ROOM = [524, 32 + DRAWER_BODY_MAX + 24 + 8] as const;

  async function docked(display: AmbientDisplay = NOTCH, insight = view()) {
    await mount(display, { state: "capture", title: "Recording" });
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: recording, insight });
    await endFades();
  }

  it("hangs open under the notch, in a window grown once and never shrunk", async () => {
    await docked();
    expect(screen.getByRole("button", { name: /Action items/ })).toBeInTheDocument();
    expect(screen.getByText("Maya owns the copy pass")).toBeInTheDocument();
    expect(screen.getByText("Just now")).toBeInTheDocument();
    // The drawer's rect is all that takes the pointer: 440 wide, top-centre.
    expect(lastFit()).toEqual([...ROOM, true, atTop(440, 32)]);

    // Insights end: the wings stay in the same, grown window.
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: recording, insight: null });
    await endFades();
    expect(screen.queryByText("Maya owns the copy pass")).not.toBeInTheDocument();
    expect(lastFit()).toEqual([...ROOM, true, atTop(191 + 80)]);
    const sizes = vi
      .mocked(commands.fitAmbient)
      .mock.calls.filter(([width]) => width > 0)
      .map(([width, height]) => String([width, height]));
    expect(new Set(sizes)).toEqual(new Set([String(STAGE), String(ROOM)]));
  });

  it("keeps clicks on the drawer to itself, so they don't open the card", async () => {
    await docked();
    act(() => screen.getByText("Maya owns the copy pass").click());
    await flush();
    expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument();
  });

  it("folds into the wings, marks a new result, peeks on hover and pins on click", async () => {
    await docked();
    act(() => screen.getByRole("button", { name: "Collapse" }).click());
    await flush();
    await endFades();
    expect(screen.queryByText("Maya owns the copy pass")).not.toBeInTheDocument();
    expect(lastFit()?.[3]).toEqual(atTop(191 + 80));
    expect(screen.queryByLabelText("New insight")).not.toBeInTheDocument();

    await fire(EVENTS.AMBIENT_SNAPSHOT, {
      session: recording,
      insight: view({
        content: "- Ship Thursday",
        html: "<ul><li>Ship Thursday</li></ul>",
        generatedAt: new Date().toISOString(),
      }),
    });
    expect(screen.getByLabelText("New insight")).toBeInTheDocument();

    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_HOVER, true);
    await tick(DWELL_MS);
    expect(screen.getByText("Ship Thursday")).toBeInTheDocument();
    expect(screen.queryByLabelText("New insight")).not.toBeInTheDocument();
    act(() => screen.getByRole("status").click());
    await flush();
    await fire(EVENTS.AMBIENT_HOVER, false);
    await tick(GLANCE_HOLD_MS);
    await endFades();
    expect(screen.getByText("Ship Thursday")).toBeInTheDocument();
  });

  it("a peek closes when the pointer leaves", async () => {
    await docked();
    act(() => screen.getByRole("button", { name: "Collapse" }).click());
    await flush();
    vi.useFakeTimers();
    await fire(EVENTS.AMBIENT_HOVER, true);
    await tick(DWELL_MS);
    expect(screen.getByText("Maya owns the copy pass")).toBeInTheDocument();
    await fire(EVENTS.AMBIENT_HOVER, false);
    await tick(GLANCE_HOLD_MS);
    await endFades();
    expect(screen.queryByText("Maya owns the copy pass")).not.toBeInTheDocument();
  });

  it("breaks away from its button, or from a pull on the header", async () => {
    await docked();
    act(() => screen.getByRole("button", { name: "Break away" }).click());
    await flush();
    expect(emitted(EVENTS.INSIGHT_PLACE)).toEqual(["torn"]);

    const header = screen.getByText("Just now").parentElement!;
    fireEvent.pointerDown(header, { clientY: 40 });
    fireEvent.pointerMove(header, { clientY: 40 + TEAR_DISTANCE - 1 });
    expect(emitted(EVENTS.INSIGHT_PLACE)).toHaveLength(1);
    fireEvent.pointerMove(header, { clientY: 40 + TEAR_DISTANCE });
    expect(emitted(EVENTS.INSIGHT_PLACE)).toEqual(["torn", "torn"]);
    // The click that ends the pull does nothing more.
    fireEvent.pointerUp(header);
    fireEvent.click(header);
    await flush();
    expect(emitted(EVENTS.INSIGHT_PLACE)).toHaveLength(2);
  });

  it("switches the insight or turns it off for this recording, from its header", async () => {
    await docked();
    act(() => screen.getByRole("button", { name: /Action items/ }).click());
    await flush();
    expect(screen.getByRole("option", { name: "Action items" })).toHaveAttribute("aria-selected", "true");
    act(() => screen.getByRole("option", { name: "Summary" }).click());
    await flush();
    expect(emitted(EVENTS.INSIGHT_CHANGE_ACTIVE)).toEqual([{ insightId: "i2" }]);
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();

    act(() => screen.getByRole("button", { name: /Action items/ }).click());
    await flush();
    act(() => screen.getByRole("button", { name: "Off for this recording" }).click());
    await flush();
    expect(emitted(EVENTS.INSIGHT_HIDE_REQUEST)).toHaveLength(1);
  });

  it("says what failed in red, with one way to fix it", async () => {
    await docked(NOTCH, view({ status: "error", error: "The provider turned down the key." }));
    expect(screen.getByText("Couldn't update the insight.")).toHaveClass("text-hud-destructive");
    act(() => screen.getByRole("button", { name: "Open provider" }).click());
    await flush();
    expect(emitted(EVENTS.DICTATION_OPEN_AI_SETTINGS)).toHaveLength(1);
  });

  it("dims the last result while the next is written, and hides text on request", async () => {
    await docked(NOTCH, view({ status: "running" }));
    expect(screen.getByText("Updating…")).toBeInTheDocument();
    expect(screen.getByText("Maya owns the copy pass").closest(".ai-chat-markdown")).toHaveClass("opacity-50");
    await fire(EVENTS.AMBIENT_SNAPSHOT, { session: recording, insight: view({ hideText: true }) });
    expect(screen.queryByText("Maya owns the copy pass")).not.toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Text hidden" })).toBeInTheDocument();
  });

  it("hangs upward above the taskbar, header next to the wings", async () => {
    platform.isMac = false;
    await docked(TASKBAR);
    const drawer = document.querySelector("[data-drawer]")!;
    expect(drawer).toHaveClass("flex-col-reverse");
    expect(drawer.parentElement?.parentElement).toHaveClass("flex-col-reverse");
    expect(screen.getByRole("button", { name: "Collapse" })).toBeInTheDocument();
    // 440 wide, plus the shadow pads.
    expect(lastFit()?.[0]).toBeGreaterThanOrEqual(440 + 48);
  });

  it("follows the pointer to another display with the drawer open", async () => {
    await docked();
    vi.mocked(commands.fitAmbient).mockClear();
    vi.mocked(commands.fitAmbient).mockResolvedValue({ status: "ok", data: MENU_BAR });
    await fire(EVENTS.AMBIENT_DISPLAY_CHANGED);
    expect(vi.mocked(commands.fitAmbient).mock.calls[0]).toEqual([0, 0, false, null]);
    await endFades();
    // Reappears as a pill under the menu bar, drawer and all.
    expect(screen.getByText("Maya owns the copy pass")).toBeInTheDocument();
    expect(lastFit()?.[3]?.width).toBe(440);
  });
});
