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
import { makeSession } from "@/test/helpers";
import { personalStats } from "@/test/personal-stats";
import type { CallStats, StatsPeriod } from "@/lib/types";
import type { DbDictationHistory } from "@/lib/db";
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
  calls: [
    { id: "r1", share: 0.1 },
    { id: "r2", share: null },
  ],
};

const openSession = vi.fn();
const filter = () => useAppStore.getState().listFilter;
const figure = (label: string) => screen.getByText(label).nextElementSibling?.textContent;
const dictation = () => {
  const section = within(screen.getByRole("region", { name: "Dictation" }));
  return {
    ...section,
    figure: (label: string) => section.queryByText(label)?.nextElementSibling?.textContent,
  };
};

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({
    openSession,
    listFilter: { type: "stats" },
    personalStats: null,
    personalStatsError: null,
    callStats: null,
    callStatsError: null,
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
    expect(screen.getAllByText("Words")[0].nextElementSibling?.textContent).toBe("1,841");
    expect(dictation().figure("Minutes")).toBe("23");
    expect(figure("Recorded")).toBe("6");
    expect(figure("Hours")).toBe("3.0");

    await userEvent.click(screen.getByRole("button", { name: "This week" }));
    expect(figure("Dictations")).toBe("5");
    expect(dictation().figure("Minutes")).toBe("3");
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

  it("ends each of the four weeks with its words, and not a week on its own", async () => {
    render(<StatsPage />, { wrapper: TooltipProvider });
    const table = await screen.findByRole("table", { name: "Words dictated each day" });
    const totals = within(table)
      .getAllByRole("row")
      .map((row) => row.lastElementChild?.textContent);
    expect(totals).toEqual([
      "Words",
      "Week of Nov 30: 1,200",
      "Week of Dec 7: 0",
      "Week of Dec 14: 0",
      "Week of Dec 21: 641",
    ]);
    await userEvent.click(screen.getByRole("button", { name: "This week" }));
    expect(within(table).queryByRole("columnheader", { name: "Words" })).toBeNull();
  });

  it("says how many dictations the time comes from when some have no length", async () => {
    const show = (timedDictations: number, dictatedSeconds: number) => {
      cleanup();
      useAppStore.setState({ personalStats: null });
      getPersonalStats.mockResolvedValue({
        ...FULL,
        fourWeeks: { ...FULL.fourWeeks, timedDictations, dictatedSeconds },
      });
      render(<StatsPage />, { wrapper: TooltipProvider });
      return screen.findByText("142 words per minute");
    };
    await show(40, 5400);
    expect(dictation().figure("Hours")).toBe("1.5 from 40 dictations");
    await show(45, 20);
    expect(dictation().figure("Minutes")).toBe("<1");
    await show(0, 0);
    expect(dictation().queryByText("Minutes")).toBeNull();
  });

  it("splits the words by device once two kinds have dictated", async () => {
    const devices = (fourWeeks: StatsPeriod["devices"], thisWeek: StatsPeriod["devices"]) => ({
      ...FULL,
      fourWeeks: { ...FULL.fourWeeks, devices: fourWeeks },
      thisWeek: { ...FULL.thisWeek, devices: thisWeek },
    });
    const rows = () =>
      [...screen.getByLabelText("Words by device").children].map((row) => row.textContent);
    getPersonalStats.mockResolvedValue(
      devices(
        [
          { device: "mac", words: 1200 },
          { device: "iphone", words: 600 },
          { device: null, words: 41 },
        ],
        [{ device: "iphone", words: 641 }],
      ),
    );
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("Words by device");
    expect(rows()).toEqual(["Mac1,200", "iPhone600", "Not known41"]);
    screen.getByText(/before YapStack noted the device/);
    // The devices stay when the period changes, so the page doesn't jump.
    await userEvent.click(screen.getByRole("button", { name: "This week" }));
    expect(rows()).toEqual(["Mac0", "iPhone641"]);
    expect(screen.queryByText(/before YapStack noted the device/)).toBeNull();
  });

  it("shows no time and no devices in a week that has just begun", async () => {
    getPersonalStats.mockResolvedValue({
      ...FULL,
      fourWeeks: {
        ...FULL.fourWeeks,
        devices: [
          { device: "mac", words: 1200 },
          { device: "windows", words: 641 },
        ],
      },
      thisWeek: {
        ...FULL.thisWeek,
        dictations: 0,
        words: 0,
        dictatedSeconds: 0,
        timedDictations: 0,
        devices: [],
      },
    });
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("Words by device");
    await userEvent.click(screen.getByRole("button", { name: "This week" }));
    expect(dictation().figure("Minutes")).toBe("0");
    expect(screen.queryByText("Words by device")).toBeNull();
  });

  it("leaves devices out while only one kind is known", async () => {
    getPersonalStats.mockResolvedValue({
      ...FULL,
      fourWeeks: {
        ...FULL.fourWeeks,
        devices: [
          { device: "mac", words: 1800 },
          { device: null, words: 41 },
        ],
      },
    });
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("142 words per minute");
    expect(screen.queryByText("Words by device")).toBeNull();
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
    getCallStats.mockResolvedValue({ ...CALLS, calls: [] });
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
    await screen.findByText(/Very short dictations don't count/);
  });

  it("says whether other devices count", async () => {
    const { syncConfig } = useAppStore.getState();
    const sync = (syncEnabled: boolean) =>
      act(() => useAppStore.setState({ syncConfig: { ...syncConfig, syncEnabled } }));
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("142 words per minute");
    sync(false);
    expect(screen.getByText("Only counts what's on this device.")).toBeTruthy();
    sync(true);
    expect(screen.getByText("Includes what has synced from your other devices.")).toBeTruthy();
    useAppStore.setState({ syncConfig });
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
    ["a recording", () => ({ sessions: [makeSession()] })],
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

describe("how often the Stats page works its numbers out", () => {
  const finished = makeSession({ id: "done" });
  const recorded = makeSession({ id: "live", status: "recording" });
  const reads = () => [getPersonalStats.mock.calls.length, getCallStats.mock.calls.length];
  const change = (state: Partial<ReturnType<typeof useAppStore.getState>>) =>
    act(async () => useAppStore.setState(state));
  const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

  beforeEach(async () => {
    vi.useFakeTimers();
    useAppStore.setState({ sessions: [recorded, finished] });
    render(<StatsPage />, { wrapper: TooltipProvider });
    await wait(0);
    expect(reads()).toEqual([1, 1]);
  });
  afterEach(() => vi.useRealTimers());

  it("ignores new lines in the session being recorded, and reads once when it stops", async () => {
    for (let n = 1; n <= 10; n++) {
      await change({ sessions: [{ ...recorded, shown_segments: n }, finished] });
      await wait(1000);
    }
    expect(reads()).toEqual([1, 1]);
    await change({ sessions: [{ ...recorded, status: "completed" }, finished] });
    expect(reads()).toEqual([2, 2]);
  });

  it("reads at once when a finished session changes or goes", async () => {
    await change({ sessions: [recorded, { ...finished, shown_segments: 9 }] });
    expect(reads()).toEqual([2, 2]);
    await change({ sessions: [recorded] });
    expect(reads()).toEqual([3, 3]);
  });

  it("reads once for sync batches that arrive together, whatever they change", async () => {
    const seq = useAppStore.getState().syncAppliedSeq;
    for (let n = 1; n <= 4; n++) {
      await change({
        sessions: [recorded, { ...finished, shown_segments: n }],
        syncAppliedSeq: seq + n,
      });
      await wait(1000);
    }
    await wait(5000);
    expect(reads()).toEqual([2, 2]);
  });

  it("reads for a sync batch that only changes lines", async () => {
    await change({ syncAppliedSeq: useAppStore.getState().syncAppliedSeq + 1 });
    await wait(5000);
    expect(reads()).toEqual([2, 2]);
  });

  it("reads nothing more once closed", async () => {
    await change({ syncAppliedSeq: useAppStore.getState().syncAppliedSeq + 1 });
    cleanup();
    await wait(5000);
    expect(reads()).toEqual([1, 1]);
  });
});

describe("shares on the Stats page", () => {
  const sessions = async () => {
    render(<StatsPage />, { wrapper: TooltipProvider });
    const section = within(await screen.findByRole("region", { name: "Sessions" }));
    await section.findByText("Your usual share");
    return section;
  };

  it("shows the usual share, and each session's beside its length", async () => {
    const section = await sessions();
    await section.findByText("18–34%");
    section.getByText("How much of the talking was you or anyone near you, across 14 recent calls");
    await userEvent.click(section.getByRole("button", { name: /Recording 1.*30 min ?You 10%/ }));
    expect(openSession).toHaveBeenCalledWith("r1");
  });

  it("names copied lines, which can be hidden, and leaves other sessions blank", async () => {
    const section = await sessions();
    await section.findByRole("button", { name: /Recording 2.*Copied lines/ });
    const blank = section.getByRole("button", { name: /Recording 3.*30 min$/ });
    await userEvent.click(blank);
    expect(openSession).toHaveBeenCalledWith("r3");
  });

  it("holds the usual share back until there are ten calls", async () => {
    getCallStats.mockResolvedValue({ ...CALLS, usual: null, usualCalls: 6 });
    const section = await sessions();
    await section.findByText("Not yet");
    section.getByText(
      "How much of the talking was you or anyone near you. 6 of the 10 calls it needs. Calls from the last 90 days count if they last 10 minutes or more, with 5 minutes of talking between the two sides and no copied lines.",
    );
  });

  it("keeps the usual share in a week without recordings", async () => {
    getPersonalStats.mockResolvedValue({
      ...FULL,
      thisWeek: { ...FULL.thisWeek, recordings: 0 },
    });
    useAppStore.setState({ listFilter: { type: "stats", period: "thisWeek" } });
    const section = await sessions();
    section.getByText("No recordings this week");
    await section.findByText("18–34%");
  });

  it("lists the sessions when their shares can't be read, and tries again", async () => {
    getCallStats.mockRejectedValueOnce("disk I/O error");
    const section = await sessions();
    await section.findByText("Couldn't work it out");
    expect(section.getAllByRole("listitem")).toHaveLength(5);
    await userEvent.click(section.getByRole("button", { name: "Try again" }));
    await section.findByText("18–34%");
  });

  it("has no usual share before the first recording", async () => {
    getPersonalStats.mockResolvedValue(personalStats({ "2026-12-23": [4, 640, 2] }));
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("No recordings yet");
    expect(screen.queryByText("Your usual share")).toBeNull();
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

  it("returns to the session that was opened, once, with the page as it was", async () => {
    openSession.mockImplementation(async (id: string) => {
      useAppStore.setState({ currentView: "note-detail", selectedSessionId: id });
    });
    useAppStore.setState({ currentView: "note-list" });
    // As in the app's layout, which shows one view at a time.
    const Layout = () => useAppStore((s) => s.currentView) === "note-list" && <StatsPage />;
    render(<Layout />, { wrapper: TooltipProvider });
    await userEvent.click(await screen.findByRole("button", { name: "Show all 6" }));
    act(() => screen.getByRole("button", { name: /Recording 6/ }).focus());
    await userEvent.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("button", { name: /Recording 6/ })).toBeNull());
    act(() => useAppStore.getState().navigateTo("note-list"));
    await waitFor(() =>
      expect(document.activeElement).toBe(screen.getByRole("button", { name: /Recording 6/ })),
    );
    expect(filter()).toEqual({ type: "stats", allRecordings: true });
  });

  it("goes back to the session it was opened from, and the list under it", async () => {
    const backTo = { type: "pinned" } as const;
    useAppStore.setState({
      currentView: "note-list",
      sessions: [makeSession({ id: "s" })],
      listFilter: { type: "stats", focus: "usualShare", backTo, backToSession: "s" },
    });
    render(<StatsPage />, { wrapper: TooltipProvider });
    await screen.findByText("18–34%");
    // A failed open says so itself, and leaves this page as it is.
    openSession.mockResolvedValueOnce(undefined);
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(filter().type).toBe("stats");
    openSession.mockImplementation(async (id: string) => {
      useAppStore.setState({ currentView: "note-detail", selectedSessionId: id });
    });
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(openSession).toHaveBeenLastCalledWith("s");
    expect(filter()).toEqual(backTo);
  });

  it("goes back to the list when the session has been deleted", async () => {
    const backTo = { type: "pinned" } as const;
    useAppStore.setState({
      currentView: "note-list",
      sessions: [],
      listFilter: { type: "stats", backTo, backToSession: "s" },
    });
    render(<StatsPage />, { wrapper: TooltipProvider });
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(openSession).not.toHaveBeenCalled();
    expect(filter()).toEqual(backTo);
    expect(useAppStore.getState().currentView).toBe("note-list");
  });

  it("stays put when the session didn't open", async () => {
    openSession.mockResolvedValue(undefined);
    useAppStore.setState({ currentView: "note-list", selectedSessionId: null });
    render(<StatsPage />, { wrapper: TooltipProvider });
    await userEvent.click(await screen.findByRole("button", { name: /Recording 3/ }));
    expect(filter()).toEqual({ type: "stats" });
  });

  it("starts at the usual share when asked to", async () => {
    useAppStore.setState({ listFilter: { type: "stats", focus: "usualShare" } });
    render(<StatsPage />, { wrapper: TooltipProvider });
    await waitFor(() => expect(document.activeElement?.textContent).toBe("Your usual share"));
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
