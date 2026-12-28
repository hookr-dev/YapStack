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
import type { SessionStats, WithoutStats } from "@/lib/types";
import { useAppStore } from "@/stores/appStore";
import { SessionStatsPanel } from "./SessionStatsPanel";

const { getSessionStats } = vi.hoisted(() => ({
  getSessionStats: vi.fn(),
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
}));

const SHARE: SessionStats = {
  kind: "share",
  share: 0.081,
  usual: { low: 0.178, high: 0.341 },
};
const without = (reason: WithoutStats): SessionStats => ({ kind: "without", reason });

const onClose = vi.fn();
const onReview = vi.fn();

function open(over: Partial<Parameters<typeof SessionStatsPanel>[0]> = {}) {
  return render(
    <SessionStatsPanel
      id="stats"
      sessionId="s"
      segments={[]}
      onClose={onClose}
      {...over}
    />,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  getSessionStats.mockResolvedValue(SHARE);
});
afterEach(cleanup);

describe("SessionStatsPanel", () => {
  it("shows the user's share, and what counts as theirs", async () => {
    open();
    await screen.findByText("You 8%");
    const panel = screen.getByRole("complementary", { name: "Session stats" });
    expect(panel.textContent).toContain("Everyone else");
    expect(panel.textContent).toContain("Your side includes anyone near your microphone.");
  });

  it("never rounds a share to nothing or everything", async () => {
    getSessionStats.mockResolvedValue({ ...SHARE, share: 0.002 });
    open();
    await screen.findByText("You <1%");
    cleanup();
    getSessionStats.mockResolvedValue({ ...SHARE, share: 0.998 });
    open();
    await screen.findByText("You >99%");
  });

  it("leads from the usual share to its row in Stats", async () => {
    open();
    await userEvent.click(
      await screen.findByRole("button", { name: "Your usual in other calls is 18–34%" }),
    );
    expect(useAppStore.getState().listFilter).toEqual({ type: "stats", focus: "usualShare" });
    expect(useAppStore.getState().currentView).toBe("note-list");
  });

  it("leaves the usual share out until there is one", async () => {
    getSessionStats.mockResolvedValue({ ...SHARE, usual: null });
    open();
    await screen.findByText("You 8%");
    expect(screen.queryByText(/Your usual/)).toBeNull();
  });

  it.each<[WithoutStats, string]>([
    ["oneTrack", "This was recorded on an iPhone, which keeps everyone's voice in one track."],
    ["onlyYou", "Only your side was recorded."],
    ["onlyOthers", "Only the other side was recorded."],
    ["short", "Stats need a call of 10 minutes or more."],
    ["littleSpeech", "Stats need 5 minutes of speech or more."],
    ["nothingSaid", "The transcript shows no speech."],
    ["noneFromYou", "The transcript shows no speech from you."],
    ["noneFromOthers", "The transcript shows no speech from anyone else."],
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
    getSessionStats.mockResolvedValue(without("copiesWithoutShare"));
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
