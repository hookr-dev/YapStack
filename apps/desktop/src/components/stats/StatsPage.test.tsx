import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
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
import { TooltipProvider } from "@/components/ui/tooltip";
import { personalStats } from "@/test/personal-stats";
import type { DbDictationHistory, DbSession } from "@/lib/db";
import { useAppStore } from "@/stores/appStore";
import { StatsPage } from "./StatsPage";

const { getPersonalStats } = vi.hoisted(() => ({ getPersonalStats: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@/lib/db", async (original) => ({
  ...(await original<typeof import("@/lib/db")>()),
  getPersonalStats,
}));

const recording = (n: number, date = "2026-12-22") => ({
  id: `r${n}`,
  title: `Recording ${n}`,
  date,
  seconds: 1800,
});

const FULL = personalStats(
  { "2026-12-01": [40, 1200, 3], "2026-12-21": [1, 1, 1], "2026-12-23": [4, 640, 2] },
  {
    pace: { wordsPerMinute: 142, dictations: 45 },
    recordings: [1, 2, 3, 4, 5].map((n) => recording(n)).concat(recording(6, "2026-12-02")),
  },
);

const openSession = vi.fn();
const filter = () => useAppStore.getState().listFilter;
const figure = (label: string) => screen.getByText(label).nextElementSibling?.textContent;

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({
    openSession,
    listFilter: { type: "stats" },
    personalStats: null,
    personalStatsError: null,
  });
  getPersonalStats.mockResolvedValue(FULL);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("StatsPage", () => {
  it("opens on the last four weeks and switches to this week", async () => {
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("142 words per minute");
    expect(screen.getByText("From 45 recent dictations of 3 seconds or more")).toBeTruthy();
    expect(figure("Dictations")).toBe("45");
    expect(figure("Words")).toBe("1,841");
    expect(figure("Active days")).toBe("3 of 24");
    expect(figure("Recorded")).toBe("6");
    expect(figure("Hours")).toBe("3.0");

    await userEvent.click(screen.getByRole("button", { name: "This week" }));
    expect(figure("Dictations")).toBe("5");
    expect(figure("Active days")).toBe("2 of 3");
    expect(figure("Recorded")).toBe("5");
    expect(figure("Hours")).toBe("2.5");
  });

  it("gives each day its count and shade, and only days with dictations open", async () => {
    render(<StatsPage />, { wrapper: TooltipProvider });
    const table = await screen.findByRole("table", { name: "Words dictated each day" });
    const busy = within(table).getByRole("button", {
      name: "Tuesday, December 1: 40 dictations, 1,200 words",
    });
    expect(busy.querySelector("[data-level]")?.getAttribute("data-level")).toBe("3");
    expect(
      within(table).getByRole("button", { name: "Monday, December 21: 1 dictation, 1 word" }),
    ).toBeTruthy();
    expect(within(table).getByText("Wednesday, December 2: no dictations")).toBeTruthy();
    expect(within(table).getAllByRole("button")).toHaveLength(3);
  });

  it("shows a day's count on keyboard focus", async () => {
    render(<StatsPage />, { wrapper: TooltipProvider });
    const day = await screen.findByRole("button", { name: /December 1:/ });
    act(() => day.focus());
    await waitFor(() =>
      expect(document.querySelector("[data-slot='tooltip-content']")?.textContent).toContain(
        "40 dictations, 1,200 words",
      ),
    );
  });

  it("opens Dictation History at a day, and Back keeps the period", async () => {
    useAppStore.setState({ listFilter: { type: "stats", period: "thisWeek" } });
    render(<StatsPage />, { wrapper: TooltipProvider });
    await userEvent.click(await screen.findByRole("button", { name: /December 23:/ }));
    expect(filter()).toMatchObject({
      type: "dictation",
      day: { date: "2026-12-23" },
      backTo: { type: "stats", period: "thisWeek" },
    });
  });

  it("lists five recordings, then all, and opens one", async () => {
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("Recording 5");
    expect(screen.queryByText("Recording 6")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Show all 6" }));
    await userEvent.click(screen.getByText("Recording 6"));
    expect(openSession).toHaveBeenCalledWith("r6");
    // The session's own Back shows the list, which is still Stats.
    expect(filter()).toEqual({ type: "stats", allRecordings: true });
  });

  it("gives short recordings in minutes, and leaves an unknown length blank", async () => {
    getPersonalStats.mockResolvedValue(
      personalStats(
        {},
        {
          recordings: [
            { ...recording(1), seconds: 1500 },
            { ...recording(2), seconds: 40 },
            { ...recording(3), title: "", seconds: 0 },
          ],
        },
      ),
    );
    render(<StatsPage />, { wrapper: TooltipProvider });
    const rows = await screen.findAllByRole("listitem");
    expect(rows.map((r) => r.textContent)).toEqual([
      "Recording 1Dec 2225 min",
      "Recording 2Dec 22<1 min",
      "UntitledDec 22",
    ]);
    expect(figure("Minutes")).toBe("26");
    expect(screen.getByText("No dictations yet")).toBeTruthy();
  });

  it("holds the pace back until there is enough to go on", async () => {
    getPersonalStats.mockResolvedValue(personalStats({ "2026-12-23": [3, 90, 3] }));
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("Not yet");
    expect(screen.getByText("Shown after 10 dictations and 200 words")).toBeTruthy();
    expect(screen.getByText("No recordings yet")).toBeTruthy();
  });

  it("says why there is no pace when enough was dictated", async () => {
    getPersonalStats.mockResolvedValue(personalStats({ "2026-12-23": [30, 900, 3] }));
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText(/Very short dictations and older iPhone ones don't count/);
  });

  it("says when there is nothing yet", async () => {
    getPersonalStats.mockResolvedValue(personalStats());
    render(<StatsPage />, { wrapper: TooltipProvider });
    expect(screen.getByRole("status").textContent).toBe("Loading your stats");
    await screen.findByText("Nothing to show yet");
    expect(screen.queryByRole("group", { name: "Period" })).toBeNull();
  });

  it("shows why it failed, and tries again", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    getPersonalStats.mockRejectedValue("disk I/O error");
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByRole("alert");
    expect(screen.getByText("disk I/O error")).toBeTruthy();
    getPersonalStats.mockResolvedValue(FULL);
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    await screen.findByText("142 words per minute");
  });

  it.each([
    ["a dictation", () => ({ dictationHistory: [] as DbDictationHistory[] })],
    ["a recording", () => ({ sessions: [] as DbSession[] })],
    ["a sync batch", () => ({ syncAppliedSeq: useAppStore.getState().syncAppliedSeq + 1 })],
  ])("reloads after %s changes, and otherwise stays quiet", async (_, change) => {
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("142 words per minute");
    expect(getPersonalStats).toHaveBeenCalledTimes(1);
    act(() => useAppStore.setState({ folders: [] }));
    expect(getPersonalStats).toHaveBeenCalledTimes(1);
    act(() => useAppStore.setState(change()));
    await waitFor(() => expect(getPersonalStats).toHaveBeenCalledTimes(2));
  });
});

describe("a new day or time zone", () => {
  afterEach(() => vi.useRealTimers());

  it.each([
    ["midnight", () => vi.setSystemTime(new Date(2026, 11, 24, 0, 1))],
    [
      "a time-zone change on the same date",
      () => vi.spyOn(Date.prototype, "getTimezoneOffset").mockReturnValue(-777),
    ],
  ])("reloads within a minute of %s", async (_, change) => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 11, 23, 12));
    render(<StatsPage />, { wrapper: TooltipProvider });
    await act(() => vi.advanceTimersByTimeAsync(180_000));
    expect(getPersonalStats).toHaveBeenCalledTimes(1);
    change();
    await act(() => vi.advanceTimersByTimeAsync(60_000));
    expect(getPersonalStats).toHaveBeenCalledTimes(2);
  });
});

describe("loadPersonalStats", () => {
  it("runs one load at a time and once more for changes during it", async () => {
    const finish: ((s: typeof FULL) => void)[] = [];
    getPersonalStats.mockImplementation(() => new Promise((resolve) => finish.push(resolve)));
    const { loadPersonalStats } = useAppStore.getState();
    const first = loadPersonalStats();
    void loadPersonalStats();
    void loadPersonalStats();
    expect(getPersonalStats).toHaveBeenCalledTimes(1);
    finish[0](personalStats());
    await waitFor(() => expect(getPersonalStats).toHaveBeenCalledTimes(2));
    finish[1](FULL);
    await first;
    expect(getPersonalStats).toHaveBeenCalledTimes(2);
    expect(useAppStore.getState().personalStats).toBe(FULL);
  });
});
