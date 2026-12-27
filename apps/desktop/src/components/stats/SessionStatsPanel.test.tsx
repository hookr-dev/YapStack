import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import type { CallStats, SessionStats, WithoutStats } from "@/lib/types";
import { useAppStore } from "@/stores/appStore";
import { SessionStatsPanel } from "./SessionStatsPanel";

const { getSessionStats, getCallStats } = vi.hoisted(() => ({
  getSessionStats: vi.fn(),
  getCallStats: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@/lib/db", async (original) => ({
  ...(await original<typeof import("@/lib/db")>()),
  getSessionStats,
  getCallStats,
}));

const TALK: SessionStats = {
  kind: "talk",
  share: 0.081,
  timesSpoken: 11,
  parts: [false, true, false, true, true, false, false, true, false],
  lastPart: 0.64,
  longest: { start: 1104.2, seconds: 48.4 },
};
const without = (reason: WithoutStats): SessionStats => ({ kind: "without", reason });
const calls = (over: Partial<CallStats> = {}): CallStats => ({
  usual: { low: 0.178, high: 0.341 },
  usualCalls: 14,
  calls: [],
  ...over,
});

const onPlay = vi.fn();
const onPause = vi.fn();
const onClose = vi.fn();
const onReview = vi.fn();

function open(over: Partial<Parameters<typeof SessionStatsPanel>[0]> = {}) {
  return render(
    <SessionStatsPanel
      id="stats"
      sessionId="s"
      segments={[]}
      onPlay={onPlay}
      onPause={onPause}
      onClose={onClose}
      {...over}
    />,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({ callStats: null, callStatsError: null, isPlaying: false, playbackTime: 0 });
  getSessionStats.mockResolvedValue(TALK);
  getCallStats.mockResolvedValue(calls());
});
afterEach(cleanup);

describe("SessionStatsPanel", () => {
  it("shows the user's share, where they spoke, how often and their longest stretch", async () => {
    open();
    await screen.findByText("You 8%");
    const panel = screen.getByRole("complementary", { name: "Session stats" });
    expect(panel.textContent).toContain("Everyone else");
    expect(panel.textContent).toContain("You spoke in 4 of 9 five-minute parts");
    expect(screen.getByText("Times you spoke").nextElementSibling?.textContent).toBe("11");
    expect(screen.getByText("Longest stretch").nextElementSibling?.textContent).toContain(
      "48 s at 18:24",
    );
  });

  it("never rounds a share to nothing or everything", async () => {
    getSessionStats.mockResolvedValue({ ...TALK, share: 0.002 });
    open();
    await screen.findByText("You <1%");
    cleanup();
    getSessionStats.mockResolvedValue({ ...TALK, share: 0.998 });
    open();
    await screen.findByText("You >99%");
  });

  it("leads from the usual share to its row in Stats", async () => {
    open();
    await userEvent.click(await screen.findByRole("button", { name: "Your usual is 18–34%" }));
    expect(useAppStore.getState().listFilter).toEqual({ type: "stats", focus: "usualShare" });
    expect(useAppStore.getState().currentView).toBe("note-list");
  });

  it("leaves the usual share out until there is one, or when it can't be read", async () => {
    getCallStats.mockResolvedValue(calls({ usual: null, usualCalls: 3 }));
    open();
    await screen.findByText("You 8%");
    expect(screen.queryByText(/Your usual/)).toBeNull();
    cleanup();
    getCallStats.mockRejectedValue("disk I/O error");
    open();
    await screen.findByText("You 8%");
    expect(screen.queryByText(/Your usual/)).toBeNull();
  });

  it("plays the longest stretch, and pauses while it plays", async () => {
    open();
    await userEvent.click(await screen.findByRole("button", { name: "Play longest stretch" }));
    expect(onPlay).toHaveBeenCalledWith(1104.2);
    useAppStore.setState({ isPlaying: true, playbackTime: 1120 });
    await userEvent.click(await screen.findByRole("button", { name: "Pause longest stretch" }));
    expect(onPause).toHaveBeenCalledOnce();
    // Playing something else.
    useAppStore.setState({ playbackTime: 5 });
    await screen.findByRole("button", { name: "Play longest stretch" });
  });

  it("offers nothing to play when the audio isn't here", async () => {
    open({ onPlay: undefined });
    await screen.findByText("at 18:24");
    expect(screen.queryByRole("button", { name: /longest stretch/ })).toBeNull();
  });

  it.each<[WithoutStats, string]>([
    ["oneTrack", "This was recorded on an iPhone, which keeps everyone's voice in one track."],
    ["onlyYou", "Only your side was recorded."],
    ["onlyOthers", "Only the other side was recorded."],
    ["short", "Stats need a call of 10 minutes or more."],
    ["littleSpeech", "Stats need 5 minutes of speech or more."],
    ["nothingSaid", "Nothing was said in this recording."],
  ])("says why there are none: %s", async (reason, line) => {
    getSessionStats.mockResolvedValue(without(reason));
    open();
    await screen.findByText(line);
    expect(screen.queryByText(/You \d/)).toBeNull();
    expect(screen.queryByRole("button", { name: /Review/ })).toBeNull();
  });

  it("shows no share over copied lines, and leads to their review", async () => {
    getSessionStats.mockResolvedValue(without("copiedLines"));
    open({ onReview });
    await screen.findByText("Some lines marked as yours came from the speakers.");
    screen.getByText("Your share isn't shown until they're hidden.");
    await userEvent.click(screen.getByRole("button", { name: "Review copied lines" }));
    expect(onReview).toHaveBeenCalledOnce();
  });

  it("says when hiding lines wouldn't bring the share back", async () => {
    getSessionStats.mockResolvedValue(without("partlyCopied"));
    open({ onReview });
    await screen.findByText("Your share can't be worked out.");
    expect(screen.queryByRole("button", { name: "Review copied lines" })).toBeNull();
  });

  it("works the stats out again when the lines change", async () => {
    getSessionStats.mockResolvedValueOnce(without("copiedLines"));
    const { rerender } = open();
    await screen.findByText(/came from the speakers/);
    rerender(<SessionStatsPanel id="stats" sessionId="s" segments={[]} onClose={onClose} />);
    await screen.findByText("You 8%");
  });

  it("says when it failed, and tries again", async () => {
    getSessionStats.mockRejectedValueOnce("disk I/O error");
    open();
    expect((await screen.findByRole("alert")).textContent).toBe("Couldn't load these stats");
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    await screen.findByText("You 8%");
  });

  it("closes, and takes the keyboard's place when nothing else has it", async () => {
    open();
    await waitFor(() => expect(document.activeElement?.textContent).toBe("Session stats"));
    await userEvent.click(screen.getByRole("button", { name: "Close session stats" }));
    expect(onClose).toHaveBeenCalledOnce();
  });
});
