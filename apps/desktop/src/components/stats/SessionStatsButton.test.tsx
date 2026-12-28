import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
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
import { TooltipProvider } from "@/components/ui/tooltip";
import { openSessionStats } from "./openSessionStats";
import { SessionStatsButton } from "./SessionStatsButton";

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

const onReview = vi.fn();

const button = () => screen.getByRole("button", { name: /^Session stats: ?43m 12s/ });
const popover = () => screen.queryByRole("dialog", { name: "Session stats" });

const element = (over: Partial<Parameters<typeof SessionStatsButton>[0]> = {}) => (
  <>
    <SessionStatsButton sessionId="s" segments={[]} summary="43m 12s" {...over} />
    <p>Elsewhere</p>
  </>
);

async function open(over?: Parameters<typeof element>[0]) {
  const view = render(element(over), { wrapper: TooltipProvider });
  await userEvent.click(button());
  return view;
}

beforeEach(() => {
  vi.clearAllMocks();
  getSessionStats.mockResolvedValue(SHARE);
});
afterEach(cleanup);

describe("SessionStatsButton", () => {
  it("shows the user's share, and what counts as theirs", async () => {
    await open();
    await screen.findByText("You 8%");
    expect(popover()!.textContent).toContain("Everyone else");
    expect(popover()!.textContent).toContain("Your side includes anyone near your microphone.");
  });

  it("never rounds a share to nothing or everything", async () => {
    getSessionStats.mockResolvedValue({ ...SHARE, share: 0.002 });
    await open();
    await screen.findByText("You <1%");
    cleanup();
    getSessionStats.mockResolvedValue({ ...SHARE, share: 0.998 });
    await open();
    await screen.findByText("You >99%");
  });

  it("leads from the usual share to its row in Stats, which leads back", async () => {
    useAppStore.setState({ listFilter: { type: "pinned" } });
    await open();
    await userEvent.click(
      await screen.findByRole("button", { name: "Your usual in other calls is 18–34%" }),
    );
    expect(useAppStore.getState().listFilter).toEqual({
      type: "stats",
      focus: "usualShare",
      backTo: { type: "pinned" },
      backToSession: "s",
    });
    expect(useAppStore.getState().currentView).toBe("note-list");
  });

  it("leaves the usual share out until there is one", async () => {
    getSessionStats.mockResolvedValue({ ...SHARE, usual: null });
    await open();
    await screen.findByText("You 8%");
    expect(screen.queryByText(/Your usual/)).toBeNull();
  });

  it.each<[WithoutStats, string]>([
    ["oneTrack", "An iPhone records everyone in one track, so your share can't be worked out."],
    ["onlyYou", "Only the microphone was recorded, so there's nothing to compare it with."],
    ["onlyOthers", "Only the computer's sound was recorded, so there's no share to show."],
    ["short", "Your share needs a call of 10 minutes or more."],
    ["littleSpeech", "Your share needs 5 minutes of speech or more."],
    ["nothingSaid", "The transcript shows no speech."],
    ["noneFromYou", "The transcript shows no speech from the microphone."],
    ["noneFromOthers", "The transcript shows no speech from the computer."],
  ])("says why there are none: %s", async (reason, line) => {
    getSessionStats.mockResolvedValue(without(reason));
    await open();
    await screen.findByText(line);
    expect(screen.queryByText(/You \d/)).toBeNull();
    expect(screen.queryByRole("button", { name: /Review/ })).toBeNull();
  });

  it("shows no share over copied lines, and leads to their review", async () => {
    getSessionStats.mockResolvedValue(without("copiedLines"));
    await open({ onReview });
    await screen.findByText(
      "The microphone picked up the speakers, so your share isn't shown until you hide those lines.",
    );
    await userEvent.click(screen.getByRole("button", { name: "Review copied lines" }));
    expect(onReview).toHaveBeenCalledOnce();
    expect(popover()).toBeNull();
  });

  it("says when hiding lines wouldn't bring the share back", async () => {
    getSessionStats.mockResolvedValue(without("copiesWithoutShare"));
    await open({ onReview });
    await screen.findByText(
      "The microphone picked up the speakers, so your share can't be worked out.",
    );
    expect(screen.queryByRole("button", { name: "Review copied lines" })).toBeNull();
  });

  it("works the stats out again when the lines change", async () => {
    getSessionStats.mockResolvedValueOnce(without("copiedLines"));
    const { rerender } = await open();
    await screen.findByText(/until you hide those lines/);
    rerender(element());
    await screen.findByText("You 8%");
  });

  it("says when it failed, and tries again", async () => {
    getSessionStats.mockRejectedValueOnce("disk I/O error");
    await open();
    expect((await screen.findByRole("alert")).textContent).toBe("Couldn't load these stats");
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    await screen.findByText("You 8%");
  });

  it("opens from elsewhere in the app", async () => {
    render(element(), { wrapper: TooltipProvider });
    act(openSessionStats);
    await screen.findByText("You 8%");
  });

  it("says whether it's open, and Escape gives the keyboard back to it", async () => {
    render(element(), { wrapper: TooltipProvider });
    expect(button().getAttribute("aria-expanded")).toBe("false");
    act(() => button().focus());
    await userEvent.keyboard("{Enter}");
    await screen.findByText("You 8%");
    expect(button().getAttribute("aria-expanded")).toBe("true");
    expect(button().getAttribute("aria-controls")).toBe(popover()!.id);
    expect(popover()!.contains(document.activeElement)).toBe(true);
    await userEvent.keyboard("{Escape}");
    expect(popover()).toBeNull();
    expect(button().getAttribute("aria-expanded")).toBe("false");
    await waitFor(() => expect(document.activeElement).toBe(button()));
  });

  it("closes on a click outside", async () => {
    await open();
    await screen.findByText("You 8%");
    await userEvent.click(screen.getByText("Elsewhere"));
    await waitFor(() => expect(popover()).toBeNull());
  });
});
