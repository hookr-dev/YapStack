import { act, render, screen, waitFor } from "@testing-library/react";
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
  ...s,
});

const emitted = (event: string) =>
  vi.mocked(emit).mock.calls.filter(([name]) => name === event).map(([, p]) => p);

async function openPanel(s?: Partial<TrayPanelSnapshot>, p?: Partial<ShellPresence>) {
  vi.mocked(commands.getShellPresence).mockResolvedValue(presence(p));
  vi.mocked(commands.getBufferInfo).mockResolvedValue({
    status: "ok",
    data: {
      mic: {
        capacity_samples: 0,
        samples_written: 0,
        available_samples: 0,
        capacity_seconds: 300,
        available_seconds: 90,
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

  it("records in the background without opening the main window", async () => {
    const user = userEvent.setup();
    await openPanel();
    await user.click(screen.getByRole("button", { name: /Record/ }));
    expect(emitted(EVENTS.TRAY_NEW_SESSION)).toEqual([0]);
    expect(emitted(EVENTS.TRAY_PANEL_OPEN_MAIN)).toEqual([]);
    expect(commands.hideTrayPanel).not.toHaveBeenCalled();
  });

  it("starts from a Rewind mark in one click, offering only the lengths it holds", async () => {
    const user = userEvent.setup();
    await openPanel();
    expect(await screen.findByText("1:30 kept")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Start from 2 min ago" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Start from 1 min ago" }));
    expect(emitted(EVENTS.TRAY_NEW_SESSION)).toEqual([60]);
    await user.click(screen.getByRole("button", { name: "Start from 30 s ago" }));
    expect(emitted(EVENTS.TRAY_NEW_SESSION)).toEqual([60, 30]);
    await user.click(screen.getByRole("button", { name: "Start from as far back as possible" }));
    expect(emitted(EVENTS.TRAY_NEW_SESSION_ALL)).toHaveLength(1);
  });

  it("says what a mark keeps while it is pointed at", async () => {
    const user = userEvent.setup();
    await openPanel();
    await user.hover(await screen.findByRole("button", { name: "Start from 1 min ago" }));
    expect(screen.getByText("Start from 1 min ago")).toBeInTheDocument();
    await user.unhover(screen.getByRole("button", { name: "Start from 1 min ago" }));
    expect(screen.getByText("Start from earlier")).toBeInTheDocument();
  });

  it("draws the Rewind waveform it reads while open", async () => {
    vi.mocked(commands.getRewindWaveform).mockResolvedValue({
      status: "ok",
      data: { bins: [0.5, 1], seconds: 90 },
    });
    await openPanel();
    expect(commands.getRewindWaveform).toHaveBeenCalledWith(72);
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
    expect(emitted(EVENTS.TRAY_PANEL_OPEN_MAIN)).toEqual([{ session: "s1" }]);
    expect(commands.hideTrayPanel).toHaveBeenCalled();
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

  it("hides dictation text but keeps session titles and controls", async () => {
    const user = userEvent.setup();
    await openPanel({ hideText: true });
    expect(screen.queryByText("Move the review to Thursday")).not.toBeInTheDocument();
    expect(screen.queryByText("Sounds good")).not.toBeInTheDocument();
    expect(screen.getAllByLabelText("Text hidden")).toHaveLength(2);
    expect(screen.getByText("Weekly sync")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Show text" }));
    expect(emitted(EVENTS.TRAY_PANEL_SET_HIDE_TEXT)).toEqual([false]);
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
    expect(emitted(EVENTS.TRAY_PANEL_RUN)).toEqual(["open_audio_settings"]);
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
      await screen.findByText(/Copied\. To paste straight into apps, allow YapStack in Accessibility\./),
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
