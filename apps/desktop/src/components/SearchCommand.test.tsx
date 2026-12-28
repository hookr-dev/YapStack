import { render, screen, cleanup, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import type { LibraryHit, LibraryResults } from "@/lib/types";
import { useAppStore } from "@/stores/appStore";
import type { DbSession } from "@/lib/db";
import { SearchCommand } from "./SearchCommand";

const { searchLibrary } = vi.hoisted(() => ({ searchLibrary: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@/lib/db", async (original) => ({
  ...(await original<typeof import("@/lib/db")>()),
  searchLibrary,
  searchFolders: vi.fn().mockResolvedValue([]),
}));

function hit(h: Partial<LibraryHit> & Pick<LibraryHit, "kind">): LibraryHit {
  return {
    sessionId: null,
    title: null,
    dictationId: null,
    slotName: null,
    source: null,
    speakerId: null,
    snippet: [],
    allWords: true,
    ...h,
  };
}

const HITS = [
  hit({
    kind: "transcript",
    sessionId: "s1",
    title: "Monday sync",
    snippet: [
      { text: "the ", matched: false },
      { text: "budget", matched: true },
      { text: " is agreed", matched: false },
    ],
  }),
  hit({ kind: "title", sessionId: "s2", title: "Budget draft", allWords: false }),
  hit({ kind: "dictation", dictationId: "d1", slotName: "Mail", allWords: false }),
];

const openSession = vi.fn();
const onOpenChange = vi.fn();

beforeEach(() => {
  vi.clearAllMocks();
  window.HTMLElement.prototype.scrollIntoView = vi.fn();
  useAppStore.setState({ openSession, sessions: [], folders: [] });
  searchLibrary.mockResolvedValue({ hits: HITS, allWordsFirst: true });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

async function type(query: string) {
  render(<SearchCommand open onOpenChange={onOpenChange} />);
  await userEvent.type(screen.getByRole("combobox"), query);
}

describe("SearchCommand results", () => {
  it("keeps the ranked order and puts partial matches under their own heading", async () => {
    await type("budget sync");
    await screen.findByText("Monday sync");
    expect(searchLibrary).toHaveBeenCalledWith("budget sync");
    expect(
      screen.getAllByRole("option").map((o) => o.getAttribute("data-value")),
    ).toEqual(["transcript-s1", "title-s2", "dictation-d1"]);
    const partial = screen.getByRole("group", { name: "Some words match" });
    expect(partial.textContent).toContain("Budget draft");
    expect(partial.textContent).not.toContain("Monday sync");
  });

  it("keeps a longer query's results in one list", async () => {
    const hits = [...HITS].reverse();
    searchLibrary.mockResolvedValue({ hits, allWordsFirst: false });
    await type("when is the budget for may");
    await screen.findByText("Monday sync");
    expect(screen.getAllByRole("group")).toHaveLength(1);
    expect(
      screen.getAllByRole("option").map((o) => o.getAttribute("data-value")),
    ).toEqual(["dictation-d1", "title-s2", "transcript-s1"]);
  });

  it("says so when a search fails, instead of showing earlier results", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    await type("budget");
    await screen.findByText("Monday sync");
    searchLibrary.mockRejectedValue("disk I/O error");
    await userEvent.type(screen.getByRole("combobox"), "s");
    await screen.findByText("Search didn't work");
    expect(screen.queryByText("Monday sync")).toBeNull();
    expect(screen.queryByText(/No results/)).toBeNull();
  });

  it("clears the failure message once a search works again", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    searchLibrary.mockRejectedValueOnce("disk I/O error");
    await type("budget");
    await screen.findByText("Search didn't work");
    // An empty result keeps the empty state on screen, so only `failed`
    // decides which message it shows.
    searchLibrary.mockResolvedValue({ hits: [], allWordsFirst: true });
    await userEvent.type(screen.getByRole("combobox"), "s");
    await screen.findByText(/No results for/);
    expect(screen.queryByText("Search didn't work")).toBeNull();
  });

  it("ignores a failure from a search the person has typed past", async () => {
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
    let fail: (reason: unknown) => void = () => {};
    searchLibrary.mockImplementationOnce(
      () => new Promise((_, reject) => (fail = reject)),
    );
    await type("old");
    await waitFor(() => expect(searchLibrary).toHaveBeenCalledWith("old"));
    await userEvent.type(screen.getByRole("combobox"), "er");
    await screen.findByText("Monday sync");
    fail("disk I/O error");
    await waitFor(() => expect(consoleError).toHaveBeenCalled());
    expect(screen.queryByText("Search didn't work")).toBeNull();
    expect(screen.getByText("Monday sync")).toBeTruthy();
  });

  it("marks the words that matched", async () => {
    await type("budget");
    await screen.findByText("Monday sync");
    expect(Array.from(document.querySelectorAll("mark"), (m) => m.textContent)).toEqual([
      "budget",
    ]);
  });

  it("opens the session of a result", async () => {
    await type("budget");
    await userEvent.click(await screen.findByText("Monday sync"));
    expect(openSession).toHaveBeenCalledWith("s1");
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("drops results that arrive after the query changed", async () => {
    let finish: (found: LibraryResults) => void = () => {};
    searchLibrary.mockImplementationOnce(
      () => new Promise((resolve) => (finish = resolve)),
    );
    await type("old");
    await waitFor(() => expect(searchLibrary).toHaveBeenCalledWith("old"));
    searchLibrary.mockResolvedValue({ hits: [], allWordsFirst: true });
    await userEvent.type(screen.getByRole("combobox"), "er");
    finish({ hits: HITS, allWordsFirst: true });
    await screen.findByText(/No results for/);
    expect(screen.queryByText("Monday sync")).toBeNull();
  });
});

describe("SearchCommand's Stats entry", () => {
  const stats = () => screen.queryByRole("option", { name: "Stats" });

  it("is under Pinned before anything is typed, and opens Stats", async () => {
    render(<SearchCommand open onOpenChange={onOpenChange} />);
    const names = screen.getAllByRole("option").map((o) => o.textContent);
    expect(names.indexOf("Stats")).toBe(names.findIndex((n) => n?.startsWith("Pinned")) + 1);
    await userEvent.click(stats()!);
    expect(useAppStore.getState()).toMatchObject({
      currentView: "note-list",
      listFilter: { type: "stats" },
    });
  });

  it.each(["stats", "Statistics"])("leads the results for %s", async (query) => {
    await type(query);
    await screen.findByText("Monday sync");
    expect(screen.getAllByRole("option")[0]).toBe(stats());
  });

  it.each(["sta", "standup"])("stays out of the results for %s", async (query) => {
    await type(query);
    await screen.findByText("Monday sync");
    expect(stats()).toBeNull();
  });
});

describe("SearchCommand's Session stats entry", () => {
  const entry = () => screen.queryByRole("option", { name: "Session stats" });
  const viewing = (over: object) =>
    useAppStore.setState({
      currentView: "note-detail",
      selectedSessionId: "s1",
      activeSessionId: null,
      viewSession: {
        id: "s1",
        session_type: "transcription",
        status: "completed",
        ...over,
      } as DbSession,
    });

  it("is the first action in an open recording, and opens them", async () => {
    viewing({});
    render(<SearchCommand open onOpenChange={onOpenChange} />);
    const names = screen.getAllByRole("option").map((o) => o.textContent);
    expect(names.indexOf("Session stats")).toBe(names.indexOf("Record") - 1);
    const opened = vi.fn();
    window.addEventListener("yapstack:open-session-stats", opened, { once: true });
    await userEvent.click(entry()!);
    expect(opened).toHaveBeenCalledOnce();
  });

  it.each(["stats", "session st"])("is found by typing %s", async (query) => {
    viewing({});
    await type(query);
    expect(screen.getAllByRole("option")[0]).toBe(entry());
  });

  it.each([{ session_type: "manual" }, { status: "recording" }, { id: "another" }])(
    "is absent for %o",
    (over) => {
      viewing(over);
      render(<SearchCommand open onOpenChange={onOpenChange} />);
      expect(entry()).toBeNull();
    },
  );
});
