import { DndContext } from "@dnd-kit/core";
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
import { TooltipProvider } from "@/components/ui/tooltip";
import { personalStats } from "@/test/personal-stats";
import type { DbDictationHistory } from "@/lib/db";
import { useAppStore } from "@/stores/appStore";
import { AppSidebar } from "./AppSidebar";
import { DictationHistoryList } from "./DictationHistoryList";

const { getPersonalStats, listDictationHistoryFromDay } = vi.hoisted(() => ({
  getPersonalStats: vi.fn(),
  listDictationHistoryFromDay: vi.fn(),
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
  listDictationHistoryFromDay,
}));

const entry = (id: string, created_at: string, text: string): DbDictationHistory => ({
  id,
  slot_id: "slot",
  slot_name: "Mail",
  input_text: text,
  output_text: text,
  ai_enabled: 0,
  ai_prompt: null,
  output_action: "paste",
  wav_file_path: null,
  wav_duration_seconds: 5,
  session_id: null,
  created_at,
});

const STATS = personalStats({ "2026-12-01": [2, 9, 1], "2026-12-22": [25, 4270, 3] });
const DAY = STATS.days[1];
const filter = () => useAppStore.getState().listFilter;

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({
    listFilter: { type: "dictation" },
    personalStats: null,
    personalStatsError: null,
    dictationHistory: [entry("new", "2026-12-22 18:00:00", "The newest one")],
    loadDictationHistory: async () => {},
  });
  getPersonalStats.mockResolvedValue(STATS);
  listDictationHistoryFromDay.mockResolvedValue([entry("old", "2026-12-01 18:00:00", "An old one")]);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("Dictation History's week line", () => {
  it("sums up the week and leads to Stats", async () => {
    render(<DictationHistoryList />, { wrapper: TooltipProvider });
    await screen.findByText("This week: 25 dictations, 4,270 words");
    await userEvent.click(screen.getByRole("button", { name: /See stats/ }));
    expect(filter()).toEqual({ type: "stats" });
  });

  it("says so in a week without dictations, or when it can't be worked out", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    getPersonalStats.mockResolvedValue(personalStats({ "2026-12-01": [2, 9, 3] }));
    render(<DictationHistoryList />, { wrapper: TooltipProvider });
    await screen.findByText("This week: no dictations");
    getPersonalStats.mockRejectedValue("disk I/O error");
    act(() => useAppStore.setState((s) => ({ dictationHistory: [...s.dictationHistory] })));
    await screen.findByText("Couldn't load this week's stats");
  });

  it("says that clearing the history clears its stats", async () => {
    render(<DictationHistoryList />, { wrapper: TooltipProvider });
    await userEvent.click(screen.getByRole("button", { name: "Clear All" }));
    await screen.findByText("This clears your dictation stats too, and can't be undone.");
  });
});

describe("Dictation History at a day", () => {
  it("starts at that day, beyond the loaded entries, and goes back to Stats", async () => {
    const backTo = { type: "stats", period: "thisWeek" } as const;
    useAppStore.setState({ listFilter: { type: "dictation", day: DAY, backTo } });
    render(<DictationHistoryList />, { wrapper: TooltipProvider });
    await screen.findByText("An old one");
    expect(listDictationHistoryFromDay).toHaveBeenCalledWith(DAY);
    expect(screen.queryByText("The newest one")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(filter()).toEqual(backTo);
  });

  it("moves the focus to the day, once, and never from elsewhere", async () => {
    useAppStore.setState({ listFilter: { type: "dictation", day: DAY } });
    render(<DictationHistoryList />, { wrapper: TooltipProvider });
    const heading = await screen.findByRole("heading", { name: /Dec 1/ });
    expect(document.activeElement).toBe(heading);
    const back = screen.getByRole("button", { name: "Back" });
    back.focus();
    useAppStore.setState({ syncAppliedSeq: useAppStore.getState().syncAppliedSeq + 1 });
    await waitFor(() => expect(listDictationHistoryFromDay).toHaveBeenCalledTimes(2));
    expect(document.activeElement).toBe(back);
  });

  it("returns to the newest, still with Back to Stats", async () => {
    useAppStore.setState({
      listFilter: { type: "dictation", day: DAY, backTo: { type: "stats" } },
    });
    render(<DictationHistoryList />, { wrapper: TooltipProvider });
    await userEvent.click(await screen.findByRole("button", { name: "Newest dictations" }));
    await screen.findByText("The newest one");
    expect(filter().backTo).toEqual({ type: "stats" });
  });

  it("says when the day can't be read", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    listDictationHistoryFromDay.mockRejectedValue("disk I/O error");
    useAppStore.setState({ listFilter: { type: "dictation", day: DAY } });
    render(<DictationHistoryList />, { wrapper: TooltipProvider });
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/Couldn't load/));
  });

  it("goes back to All Sessions when it wasn't opened from Stats", async () => {
    render(<DictationHistoryList />, { wrapper: TooltipProvider });
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(filter()).toEqual({ type: "all" });
  });
});

describe("the sidebar's Stats row", () => {
  it("sits under Pinned and opens Stats", async () => {
    render(
      <TooltipProvider>
        <DndContext>
          <AppSidebar />
        </DndContext>
      </TooltipProvider>,
    );
    const names = screen.getAllByRole("button").map((b) => b.textContent?.trim());
    expect(names.indexOf("Stats")).toBe(names.indexOf("Pinned") + 1);
    await userEvent.click(screen.getByRole("button", { name: "Stats" }));
    expect(filter()).toEqual({ type: "stats" });
  });
});
