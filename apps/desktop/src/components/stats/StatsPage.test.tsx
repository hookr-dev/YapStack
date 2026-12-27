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
import type { CallStats } from "@/lib/types";
import type { DbDictationHistory, DbSession } from "@/lib/db";
import { useAppStore } from "@/stores/appStore";
import { StatsPage } from "./StatsPage";

const { getPersonalStats, getCallStats } = vi.hoisted(() => ({
  getPersonalStats: vi.fn(),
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
  getPersonalStats,
  getCallStats,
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

const CALLS: CallStats = {
  usual: { low: 0.18, high: 0.34 },
  usualCalls: 14,
  calls: [1, 2, 3, 4, 5]
    .map((n) => ({ id: `c${n}`, title: `Call ${n}`, date: "2026-12-22", share: n / 10 }))
    .concat({ id: "c6", title: "Call 6", date: "2026-12-02", share: 0.6 }),
};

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
    callStats: null,
    callStatsError: null,
    sessionStatsFor: null,
  });
  getPersonalStats.mockResolvedValue(FULL);
  getCallStats.mockResolvedValue(CALLS);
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
    await screen.findByText(/iPhone and very short dictations don't count/);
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

describe("Calls on the Stats page", () => {
  const section = async () => {
    render(<StatsPage />, { wrapper: TooltipProvider });
    const calls = within(await screen.findByRole("region", { name: "Calls" }));
    await calls.findByText("Your usual share");
    return calls;
  };

  it("shows the usual share and each call's, and opens a call with its stats", async () => {
    const calls = await section();
    calls.getByText("Your last 14 calls");
    calls.getByText("18–34%");
    expect(calls.getAllByRole("listitem")).toHaveLength(5);
    await userEvent.click(calls.getByRole("button", { name: /Call 1.*You spoke ?10%/ }));
    expect(openSession).toHaveBeenCalledWith("c1");
    expect(useAppStore.getState().sessionStatsFor).toBe("c1");
    await userEvent.click(calls.getByRole("button", { name: /Show all 6 ?calls/ }));
    expect(calls.getAllByRole("listitem")).toHaveLength(6);
  });

  it("lists this week's calls, with the same usual share", async () => {
    useAppStore.setState({ listFilter: { type: "stats", period: "thisWeek" } });
    const calls = await section();
    expect(calls.getAllByRole("listitem")).toHaveLength(5);
    expect(calls.queryByRole("button", { name: /Show all/ })).toBeNull();
    calls.getByText("18–34%");
  });

  it("holds the usual share back until there are ten calls", async () => {
    getCallStats.mockResolvedValue({ ...CALLS, usual: null, usualCalls: 6 });
    const calls = await section();
    calls.getByText("Shown after 10 calls");
    calls.getByText("Not yet");
  });

  it("names a call with copied lines instead of giving it a share", async () => {
    getCallStats.mockResolvedValue({ ...CALLS, calls: [{ ...CALLS.calls[0], share: null }] });
    const calls = await section();
    calls.getByRole("button", { name: /Call 1.*Copied lines/ });
    expect(calls.queryByText(/You spoke/)).toBeNull();
  });

  it("says when there are no calls, and when they can't be read", async () => {
    getCallStats.mockResolvedValue({ usual: null, usualCalls: 0, calls: [] });
    (await section()).getByText("No calls in the last 4 weeks");
    cleanup();
    useAppStore.setState({ callStats: null });
    getCallStats.mockRejectedValue("disk I/O error");
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("Couldn't load your calls");
    // The rest of the page is there.
    screen.getByText("142 words per minute");
  });

  it("is left out before the first recording", async () => {
    getPersonalStats.mockResolvedValue(personalStats({ "2026-12-23": [4, 640, 2] }));
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("No recordings yet");
    expect(screen.queryByRole("region", { name: "Calls" })).toBeNull();
  });
});

describe("where the keyboard lands on the Stats page", () => {
  it("returns to the day that Back came from, once", async () => {
    render(<StatsPage />, { wrapper: TooltipProvider });
    await userEvent.click(await screen.findByRole("button", { name: /December 21/ }));
    const back = filter().backTo;
    cleanup();
    useAppStore.setState({ listFilter: back });
    render(<StatsPage />, { wrapper: TooltipProvider });
    await waitFor(() =>
      expect(document.activeElement).toBe(screen.getByRole("button", { name: /December 21/ })),
    );
    expect(filter()).toEqual({ type: "stats" });
  });

  it("starts at Calls when asked to", async () => {
    useAppStore.setState({ listFilter: { type: "stats", focus: "calls" } });
    render(<StatsPage />, { wrapper: TooltipProvider });
    await waitFor(() => expect(document.activeElement?.textContent).toBe("Calls"));
    expect(filter()).toEqual({ type: "stats" });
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
