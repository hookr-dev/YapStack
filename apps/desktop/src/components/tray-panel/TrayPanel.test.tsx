import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { tauriEventMock, tauriCommandsMock, tauriOpenerMock } from "@/test/tauri-mocks";
import { setupMatchMedia } from "@/test/match-media";
import { emit, listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { exit } from "@tauri-apps/plugin-process";
import { commands } from "@/lib/tauri";
import { EVENTS, type TrayPanelSnapshot } from "@/lib/events";
import { TrayPanel } from "./TrayPanel";
import type { ShellPresence } from "@/lib/tauri";

vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@tauri-apps/plugin-opener", () => tauriOpenerMock());
vi.mock("@tauri-apps/plugin-process", () => ({ exit: vi.fn() }));

const platform = vi.hoisted(() => ({ isMac: false }));
vi.mock("@/lib/utils", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/utils")>()),
  get isMac() {
    return platform.isMac;
  },
}));

let handlers: Record<string, (payload: unknown) => void> = {};
const fire = (event: string, payload?: unknown) =>
  act(() => handlers[event](payload));

const presence = (p: Partial<ShellPresence> = {}): ShellPresence => ({
  seq: 1,
  state: "rewind_on",
  title: "Ready",
  detail: null,
  kept: "Keeping recent sound in memory · nothing saved",
  action: null,
  ...p,
});

const snapshot = (s: Partial<TrayPanelSnapshot> = {}): TrayPanelSnapshot => ({
  theme: "light",
  hideText: false,
  canRecord: true,
  session: null,
  latest: {
    kind: "dictation",
    id: "d1",
    text: "Move the review to Thursday",
    at: Date.now() - 120_000,
    meta: "Clean",
  },
  recent: [
    { kind: "session", id: "s1", text: "Weekly sync", at: Date.now() - 3_600_000, meta: "32 min" },
    { kind: "dictation", id: "d2", text: "Sounds good", at: Date.now() - 7_200_000, meta: "Clean" },
  ],
  update: null,
  rewindError: null,
  ...s,
});

const emitted = (event: string) =>
  vi.mocked(emit).mock.calls.filter(([name]) => name === event).map(([, p]) => p);

async function openPanel(
  s?: Partial<TrayPanelSnapshot>,
  p?: Partial<ShellPresence>,
  kept = 90,
) {
  vi.mocked(commands.getShellPresence).mockResolvedValue(presence(p));
  vi.mocked(commands.getBufferInfo).mockResolvedValue({
    status: "ok",
    data: {
      mic: {
        capacity_samples: 0,
        samples_written: 0,
        available_samples: 0,
        capacity_seconds: Math.max(300, kept),
        available_seconds: kept,
        sample_rate: 16000,
        channels: 1,
      },
      system: null,
    },
  });
  render(<TrayPanel />);
  await screen.findByText(p?.title ?? "Ready");
  fire(EVENTS.TRAY_PANEL_OPENED);
  fire(EVENTS.TRAY_PANEL_SNAPSHOT, snapshot(s));
}

beforeEach(() => {
  vi.clearAllMocks();
  platform.isMac = false;
  setupMatchMedia();
  handlers = {};
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    handlers[event as string] = (payload) =>
      handler({ payload } as Parameters<typeof handler>[0]);
    return () => {};
  });
});

describe("TrayPanel", () => {
  it("shows presence before main answers, then the snapshot", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(presence());
    render(<TrayPanel />);
    expect(await screen.findByText("Starting…")).toBeInTheDocument();
    fire(EVENTS.TRAY_PANEL_SNAPSHOT, snapshot());
    expect(screen.queryByText("Starting…")).not.toBeInTheDocument();
    expect(screen.getByText("Move the review to Thursday")).toBeInTheDocument();
    expect(screen.getByText("Weekly sync")).toBeInTheDocument();
  });

  it("shows Ready as a green dot that says what Rewind is keeping", async () => {
    await openPanel();
    const status = screen.getByRole("region", { name: "Status" });
    const dot = status.querySelector("span[data-state]");
    expect(dot).toHaveClass("bg-ready");
    await waitFor(() =>
      expect(dot?.parentElement).toHaveAttribute(
        "title",
        "Rewind is keeping the last 5 minutes",
      ),
    );
  });

  it("says in the panel why Rewind didn't start", async () => {
    await openPanel({ rewindError: "Couldn't start Rewind: no microphone" });
    expect(screen.getByRole("alert")).toHaveTextContent("Couldn't start Rewind: no microphone");
  });

  it("records in the background without opening the main window", async () => {
    const user = userEvent.setup();
    await openPanel();
    await user.click(screen.getByRole("button", { name: /Record/ }));
    expect(emitted(EVENTS.TRAY_NEW_SESSION)).toEqual([0]);
    expect(emitted(EVENTS.SHELL_OPEN_MAIN)).toEqual([]);
    expect(commands.hideTrayPanel).not.toHaveBeenCalled();
  });

  it("starts from the picked point only when Start is pressed", async () => {
    const user = userEvent.setup();
    await openPanel();
    expect(await screen.findByText("1:30 kept")).toBeInTheDocument();
    const strip = screen.getByRole("slider", { name: "Start point" });
    expect(strip).toHaveAttribute("aria-valuetext", "0:30 ago");
    await user.click(screen.getByRole("button", { name: "Start point 1 min" }));
    expect(strip).toHaveAttribute("aria-valuenow", "60");
    expect(emitted(EVENTS.TRAY_NEW_SESSION)).toEqual([]);
    await user.click(screen.getByRole("button", { name: "Start from 1:00 ago" }));
    expect(emitted(EVENTS.TRAY_NEW_SESSION)).toEqual([60]);
    await user.click(screen.getByRole("button", { name: "Start point All 1:30" }));
    await user.click(screen.getByRole("button", { name: "Start with all 1:30" }));
    expect(emitted(EVENTS.TRAY_NEW_SESSION_ALL)).toHaveLength(1);
  });

  it("offers only the presets Rewind holds", async () => {
    const presets = () =>
      screen.getAllByRole("button", { name: /^Start point / }).map((b) => b.textContent);
    await openPanel(undefined, undefined, 600);
    await screen.findByText("10:00 kept");
    expect(presets()).toEqual(["All 10:00", "5 min", "2 min", "1 min", "30 s"]);
    cleanup();
    await openPanel();
    await screen.findByText("1:30 kept");
    expect(presets()).toEqual(["All 1:30", "1 min", "30 s"]);
  });

  it("previews the span a preset keeps while it is hovered, and marks All when picked", async () => {
    const user = userEvent.setup();
    await openPanel();
    await screen.findByText("1:30 kept");
    const lit = () => document.querySelectorAll("[data-lit]").length;
    const atDefault = lit();
    await user.hover(screen.getByRole("button", { name: "Start point 1 min" }));
    expect(lit()).toBeGreaterThan(atDefault);
    await user.unhover(screen.getByRole("button", { name: "Start point 1 min" }));
    expect(lit()).toBe(atDefault);
    expect(emitted(EVENTS.TRAY_NEW_SESSION)).toEqual([]);
    await user.click(screen.getByRole("button", { name: "Start point All 1:30" }));
    expect(screen.getByRole("button", { name: "Start point All 1:30" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("group", { name: "Start from" })).toBeInTheDocument();
  });

  it("steps the start point with the arrow keys, Home and End", async () => {
    const user = userEvent.setup();
    await openPanel();
    await screen.findByText("1:30 kept");
    const strip = screen.getByRole("slider", { name: "Start point" });
    act(() => strip.focus());
    await user.keyboard("{ArrowLeft}");
    expect(strip).toHaveAttribute("aria-valuetext", "0:35 ago");
    await user.keyboard("{Shift>}{ArrowLeft}{/Shift}");
    expect(strip).toHaveAttribute("aria-valuetext", "1:05 ago");
    await user.keyboard("{ArrowRight}");
    expect(strip).toHaveAttribute("aria-valuetext", "1:00 ago");
    await user.keyboard("{Home}");
    expect(strip).toHaveAttribute("aria-valuetext", "all 1:30");
    await user.keyboard("{End}{ArrowRight}");
    expect(strip).toHaveAttribute("aria-valuetext", "0:05 ago");
    expect(emitted(EVENTS.TRAY_NEW_SESSION)).toEqual([]);
    await user.click(screen.getByRole("button", { name: "Start from 0:05 ago" }));
    expect(emitted(EVENTS.TRAY_NEW_SESSION)).toEqual([5]);
  });

  it("drags the start point anywhere on the strip; a press near a preset snaps to it", async () => {
    await openPanel();
    await screen.findByText("1:30 kept");
    const strip = screen.getByRole("slider", { name: "Start point" });
    let captured = false;
    strip.setPointerCapture = () => (captured = true);
    strip.hasPointerCapture = () => captured;
    strip.getBoundingClientRect = () => ({ left: 0, width: 300 }) as DOMRect;

    // 90 s kept across 300 px: the middle is 45 s back, 30 s sits at 200 px.
    fireEvent.pointerDown(strip, { clientX: 150, pointerId: 1 });
    expect(strip).toHaveAttribute("aria-valuetext", "0:45 ago");
    const oneMin = screen.getByRole("button", { name: "Start point 1 min" });
    expect(oneMin).toHaveAttribute("aria-pressed", "false");
    fireEvent.pointerMove(strip, { clientX: 100, pointerId: 1 });
    expect(strip).toHaveAttribute("aria-valuetext", "1:00 ago");
    expect(oneMin).toHaveAttribute("aria-pressed", "true");
    fireEvent.pointerMove(strip, { clientX: 120, pointerId: 1 });
    expect(strip).toHaveAttribute("aria-valuetext", "0:54 ago");
    expect(oneMin).toHaveAttribute("aria-pressed", "false");
    fireEvent.pointerMove(strip, { clientX: 196, pointerId: 1 });
    expect(strip).toHaveAttribute("aria-valuetext", "0:31 ago");
    captured = false;
    fireEvent.pointerDown(strip, { clientX: 196, pointerId: 2 });
    expect(strip).toHaveAttribute("aria-valuetext", "0:30 ago");
    // Only the primary button picks.
    fireEvent.pointerDown(strip, { clientX: 150, pointerId: 3, button: 2 });
    expect(strip).toHaveAttribute("aria-valuetext", "0:30 ago");
    expect(emitted(EVENTS.TRAY_NEW_SESSION)).toEqual([]);
  });

  it("copies the latest dictation and says so", async () => {
    const user = userEvent.setup();
    await openPanel();
    await user.click(screen.getByRole("button", { name: "Copy" }));
    expect(commands.clipboardPaste).toHaveBeenCalledWith("Move the review to Thursday", false);
    expect(await screen.findByText("Copied")).toBeInTheDocument();
  });

  it("stops a recording and offers no Record while one runs", async () => {
    const user = userEvent.setup();
    await openPanel(
      {
        canRecord: false,
        session: { id: "s9", title: "Standup", startedAt: Date.now() - 5000, saving: false },
      },
      { state: "capture", title: "Recording" },
    );
    expect(screen.getByText("Standup")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Record/ })).not.toBeInTheDocument();
    await user.keyboard("r");
    expect(emitted(EVENTS.TRAY_STOP_SESSION)).toHaveLength(1);
  });

  it("moves through rows with the arrow keys and opens a session with Return", async () => {
    const user = userEvent.setup();
    await openPanel();
    await user.keyboard("{ArrowDown}{ArrowDown}{Enter}");
    expect(emitted(EVENTS.SHELL_OPEN_MAIN)).toEqual([{ session: "s1" }]);
    expect(commands.hideTrayPanel).toHaveBeenCalled();
  });

  it("lets a focused Start button answer Return without also opening the row", async () => {
    const user = userEvent.setup();
    await openPanel();
    await user.keyboard("{ArrowDown}{ArrowDown}");
    screen.getByRole("button", { name: "Start from 0:30 ago" }).focus();
    await user.keyboard("{Enter}");
    expect(emitted(EVENTS.TRAY_NEW_SESSION)).toEqual([30]);
    expect(emitted(EVENTS.TRAY_PANEL_OPEN_MAIN)).toEqual([]);
  });

  it("closes on Escape", async () => {
    const user = userEvent.setup();
    await openPanel();
    await user.keyboard("{Escape}");
    expect(commands.hideTrayPanel).toHaveBeenCalledTimes(1);
  });

  it("shows live levels and Esc while dictating, with no Record", async () => {
    await openPanel({ canRecord: false }, { state: "capture", title: "Dictating" });
    expect(screen.getAllByTestId("level-bar")).toHaveLength(7);
    expect(screen.getByText("Esc to cancel")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Record/ })).not.toBeInTheDocument();
  });

  it("hides dictation text and session titles but keeps the controls", async () => {
    const user = userEvent.setup();
    await openPanel({ hideText: true });
    expect(screen.queryByText("Move the review to Thursday")).not.toBeInTheDocument();
    expect(screen.queryByText("Sounds good")).not.toBeInTheDocument();
    expect(screen.queryByText("Weekly sync")).not.toBeInTheDocument();
    expect(screen.getAllByLabelText("Text hidden")).toHaveLength(3);
    await user.click(screen.getByRole("button", { name: "Show text" }));
    expect(emitted(EVENTS.TRAY_PANEL_SET_HIDE_TEXT)).toEqual([false]);
  });

  it("hides the title of the session being recorded", async () => {
    const session = { id: "live", title: "Exit interview", startedAt: Date.now(), saving: false };
    await openPanel(
      { hideText: true, session, latest: null, recent: [] },
      { state: "capture", title: "Recording" },
    );
    expect(screen.queryByText("Exit interview")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Text hidden")).toBeInTheDocument();

    fire(EVENTS.TRAY_PANEL_SNAPSHOT, snapshot({ hideText: false, session, latest: null, recent: [] }));
    expect(screen.getByText("Exit interview")).toBeInTheDocument();
  });

  it("offers the action a needs-you presence carries", async () => {
    const user = userEvent.setup();
    await openPanel(
      { canRecord: false },
      {
        state: "needs_you",
        title: "Microphone unavailable",
        action: { kind: "open_audio_settings", label: "Open settings" },
      },
    );
    expect(screen.queryByRole("button", { name: /Record/ })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Open settings" }));
    expect(emitted(EVENTS.SHELL_RUN)).toEqual(["open_audio_settings"]);
  });

  it("offers Copy only off macOS", async () => {
    await openPanel();
    expect(screen.getByRole("button", { name: "Copy" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Paste/ })).not.toBeInTheDocument();
  });

  it("pastes the latest dictation into the previous app on macOS", async () => {
    platform.isMac = true;
    const user = userEvent.setup();
    await openPanel();
    await user.click(screen.getByRole("button", { name: /Paste/ }));
    expect(commands.pasteFromPanel).toHaveBeenCalledWith("Move the review to Thursday");
  });

  it("says so in the panel when a paste fails", async () => {
    platform.isMac = true;
    vi.mocked(commands.pasteFromPanel).mockResolvedValueOnce({
      status: "error",
      error: { kind: "Internal", message: "osascript failed" },
    });
    const user = userEvent.setup();
    await openPanel();
    await user.click(screen.getByRole("button", { name: /Paste/ }));
    expect(await screen.findByText("Couldn't paste")).toBeInTheDocument();
  });

  it("pastes the selected dictation with Command-Return", async () => {
    platform.isMac = true;
    const user = userEvent.setup();
    await openPanel();
    await user.keyboard("{ArrowDown}{ArrowDown}{ArrowDown}{Meta>}{Enter}{/Meta}");
    expect(commands.pasteFromPanel).toHaveBeenCalledWith("Sounds good");
  });

  it("copies and points to Accessibility when macOS blocks the paste", async () => {
    platform.isMac = true;
    vi.mocked(commands.pasteFromPanel).mockResolvedValueOnce({
      status: "ok",
      data: "needs_accessibility",
    });
    const user = userEvent.setup();
    await openPanel();
    await user.click(screen.getByRole("button", { name: /Paste/ }));
    expect(
      await screen.findByText(/Copied\. To paste into apps, allow YapStack in Accessibility\./),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Open Accessibility Settings" }));
    expect(openUrl).toHaveBeenCalledWith(
      "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
    );
    expect(commands.hideTrayPanel).toHaveBeenCalled();
  });

  it("quits from the footer through the app's quit path", async () => {
    const user = userEvent.setup();
    await openPanel();
    await user.click(screen.getByRole("button", { name: "Quit" }));
    expect(exit).toHaveBeenCalledWith(0);
    expect(commands.hideTrayPanel).toHaveBeenCalled();
  });
});
