import { act, cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DbSegment } from "@/lib/db";
import type { DuplicateLines } from "@/lib/types";

const { find, stats } = vi.hoisted(() => ({ find: vi.fn(), stats: vi.fn() }));
vi.mock("@/lib/db", async (original) => ({
  ...(await original<typeof import("@/lib/db")>()),
  findDuplicateLines: find,
  getSessionStats: stats,
}));
vi.mock("@/components/ChatView", () => ({
  ChatView: ({
    segments,
    isEditable,
    focusSegmentId,
  }: {
    segments: DbSegment[];
    isEditable: boolean;
    focusSegmentId?: string | null;
  }) => (
    <ul data-testid="lines" data-editable={isEditable} data-focus={focusSegmentId ?? ""}>
      {segments.map((s) => (
        <li key={s.id}>
          {s.id}
          <CopyMark segmentId={s.id} text={s.text} />
        </li>
      ))}
    </ul>
  ),
}));

import { useAppStore } from "@/stores/appStore";
import { SessionHeader } from "@/components/SessionHeader";
import { TooltipProvider } from "@/components/ui/tooltip";
import { makeSession } from "@/test/helpers";
import { CompletedTranscript } from "./CompletedTranscript";
import { CopyMark } from "./CopyMark";
import { useCopiedLines } from "./useCopiedLines";

/** The session page's wiring: its menu opens the same review. */
function Page({ sessionId = "s1", segments = SEGMENTS }: { sessionId?: string; segments?: DbSegment[] }) {
  const copied = useCopiedLines(sessionId, segments);
  return (
    <>
      {copied.copies.length > 0 && <button onClick={copied.startReview}>Menu</button>}
      <CompletedTranscript sessionId={sessionId} segments={segments} copied={copied} isEditable />
    </>
  );
}

function seg(id: string, source: DbSegment["source"], at: number): DbSegment {
  return {
    id,
    session_id: "s1",
    source,
    text: id,
    audio_offset_seconds: at,
    chunk_duration_seconds: 4,
    confidence: 1,
    created_at: "",
    chunk_index: 0,
    original_text: null,
    edited_at: null,
    deleted_at: null,
    hidden: 0,
  };
}

const SEGMENTS = [
  seg("them-1", "System", 0),
  seg("copy-1", "Mic", 0.1),
  seg("own", "Mic", 20),
  seg("them-2", "System", 40),
  seg("copy-2", "Mic", 40.1),
  seg("them-3", "System", 60),
];

const NONE: DuplicateLines = { copies: [], offered: false, partlyCopied: 0 };
const OFFER: DuplicateLines = { ...NONE, copies: ["copy-1", "copy-2"], offered: true };
const autoHidden = (...ids: string[]) =>
  SEGMENTS.map((s) => (ids.includes(s.id) ? { ...s, auto_hidden_by: "duplicate:x" } : s));

const hide = vi.fn();
const show = vi.fn();

async function open(result: DuplicateLines, segments = SEGMENTS, sessionId = "s1") {
  find.mockResolvedValue(result);
  const view = render(<Page sessionId={sessionId} segments={segments} />);
  await act(async () => {});
  return view;
}

const bar = () => screen.queryByRole("group", { name: "Copied lines" });
const shown = () => screen.getAllByRole("listitem").map((li) => li.firstChild?.textContent);
const line = (id: string) => screen.getByText(id, { selector: "li" });
const focused = () => screen.getByTestId("lines").getAttribute("data-focus");
const click = (name: string) => userEvent.click(screen.getByRole("button", { name }));

beforeEach(() => {
  vi.clearAllMocks();
  hide.mockResolvedValue(undefined);
  show.mockResolvedValue(undefined);
  useAppStore.setState((state) => ({
    hideDuplicateLines: hide,
    showDuplicateLines: show,
    selectedSegmentIds: new Set<string>(),
    settings: { ...state.settings, dismissedCopiedLines: [] },
  }));
});
afterEach(cleanup);

describe("CompletedTranscript keyboard focus", () => {
  const press = async (name: string) => {
    screen.getByRole("button", { name }).focus();
    await userEvent.keyboard("{Enter}");
  };

  it("stays with the bar after Cancel and Hide", async () => {
    const view = await open(OFFER);
    await press("Review");
    await press("Cancel");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Review" }));

    hide.mockImplementation(async () =>
      view.rerender(<Page segments={autoHidden("copy-1", "copy-2")} />),
    );
    await press("Review");
    await press("Hide 2 lines");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Show" }));
  });

  it("stays above the transcript after Bring back", async () => {
    const view = await open(NONE, autoHidden("copy-1", "copy-2"));
    show.mockImplementation(async () => view.rerender(<Page />));
    await press("Bring back");
    expect(bar()).toBeNull();
    expect(document.activeElement).not.toBe(document.body);
  });

  it("isn't taken from the note", async () => {
    await open(OFFER);
    await press("Review");
    const note = document.body.appendChild(document.createElement("textarea"));
    note.focus();
    act(() => screen.getByRole("button", { name: "Cancel" }).click());
    expect(document.activeElement).toBe(note);
    note.remove();
  });
});

describe("a review opened from the session's header", () => {
  const Header = () => {
    const copied = useCopiedLines("s1", SEGMENTS);
    return (
      <TooltipProvider>
        <SessionHeader
          session={makeSession({ id: "s1" })}
          segments={SEGMENTS}
          onReviewCopiedLines={copied.copies.length > 0 ? copied.startReview : undefined}
        />
        <CompletedTranscript sessionId="s1" segments={SEGMENTS} copied={copied} isEditable />
      </TooltipProvider>
    );
  };

  it.each([
    ["the menu", /Session actions/, "menuitem", "Next copied line", OFFER],
    ["the stats", /^Session stats/, "button", "Next copied line", OFFER],
    ["the menu, for one line", /Session actions/, "menuitem", "Cancel", { ...NONE, copies: ["copy-1"] }],
  ])("starts the keyboard in the review: %s", async (_, opener, role, name, found) => {
    find.mockResolvedValue(found);
    stats.mockResolvedValue({ kind: "without", reason: "copiedLines" });
    render(<Header />);
    await act(async () => {});
    await userEvent.click(screen.getByRole("button", { name: opener }));
    await userEvent.click(await screen.findByRole(role, { name: "Review copied lines" }));
    // Past the moment when closing gives the focus back.
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(document.activeElement).toBe(screen.getByRole("button", { name }));
  });
});

describe("CompletedTranscript", () => {
  it("says nothing when there are no copies, or too few to offer", async () => {
    await open(NONE);
    expect(bar()).toBeNull();
    cleanup();
    await open({ ...OFFER, offered: false });
    expect(bar()).toBeNull();
  });

  it("doesn't look when only one side was recorded", async () => {
    await open(OFFER, [seg("own", "Mic", 0)]);
    expect(find).not.toHaveBeenCalled();
    expect(bar()).toBeNull();
  });

  it("previews the copies beside their originals before hiding them", async () => {
    await open({ ...OFFER, partlyCopied: 3 });
    expect(bar()).toHaveTextContent("2 lines from your speakers also appear as yours.");
    expect(shown()).toHaveLength(6);

    await click("Review");
    expect(bar()).toHaveTextContent(
      "Hide your copy of these lines? Check these aren't your own words. 3 lines only partly copied will stay.",
    );
    expect(shown()).toEqual(["them-1", "copy-1", "them-2", "copy-2"]);
    expect(screen.getByTestId("lines")).toHaveAttribute("data-editable", "false");
    expect(hide).not.toHaveBeenCalled();

    await click("Cancel");
    expect(shown()).toHaveLength(6);
    expect(hide).not.toHaveBeenCalled();

    await click("Review");
    await click("Hide 2 lines");
    expect(hide).toHaveBeenCalledWith("s1", ["copy-1", "copy-2"], []);
  });

  it("marks each copy and none of the lines beside it", async () => {
    await open(OFFER);
    expect(screen.queryByText("Will be hidden")).toBeNull();
    await click("Review");
    expect(line("copy-1")).toHaveTextContent("Will be hidden");
    expect(line("copy-2")).toHaveTextContent("Will be hidden");
    expect(line("them-1")).not.toHaveTextContent("Will");
  });

  it("announces the caution when a review opens", async () => {
    await open(OFFER);
    const announcer = screen.getAllByRole("status").find((el) => !bar()!.contains(el))!;
    expect(announcer).toBeEmptyDOMElement();
    await click("Review");
    expect(announcer).toHaveTextContent("Check these aren't your own words.");
  });

  it("steps through the copies and round at the ends", async () => {
    await open(OFFER);
    await click("Review");
    const status = () => within(bar()!).getByRole("status");
    expect(focused()).toBe("copy-1");
    expect(status()).toHaveTextContent("1 of 2: copy-1");
    await click("Next copied line");
    expect(focused()).toBe("copy-2");
    expect(status()).toHaveTextContent("2 of 2: copy-2");
    await click("Next copied line");
    expect(focused()).toBe("copy-1");
    await click("Previous copied line");
    expect(focused()).toBe("copy-2");
  });

  it("leaves a line the user keeps", async () => {
    await open(OFFER);
    await click("Review");
    await click("Keep: copy-1");
    expect(line("copy-1")).toHaveTextContent("Will stay");
    await click("Hide 1 line");
    expect(hide).toHaveBeenCalledWith("s1", ["copy-2"], ["copy-1"]);
  });

  it("stays open with the user's choices when hiding fails", async () => {
    hide.mockRejectedValueOnce("disk I/O error");
    await open(OFFER);
    await click("Review");
    await click("Keep: copy-1");
    await click("Hide 1 line");
    expect(screen.getByRole("alert")).toHaveTextContent("Couldn't hide the lines: disk I/O error");
    expect(line("copy-1")).toHaveTextContent("Will stay");
    await click("Hide 1 line");
    expect(hide).toHaveBeenLastCalledWith("s1", ["copy-2"], ["copy-1"]);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText("Will stay")).toBeNull();
  });

  it("can keep every line, and change its mind", async () => {
    await open(OFFER);
    await click("Review");
    await click("Keep: copy-1");
    await click("Keep: copy-2");
    expect(screen.getByRole("button", { name: "Keep them all" })).toBeEnabled();
    await click("Hide: copy-2");
    expect(screen.getByRole("button", { name: "Hide 1 line" })).toBeEnabled();
  });

  it("remembers a dismissed offer for that session, and the menu still opens the review", async () => {
    await open(OFFER);
    await click("Dismiss");
    expect(bar()).toBeNull();
    expect(useAppStore.getState().settings.dismissedCopiedLines).toEqual(["s1"]);
    cleanup();
    await open(OFFER);
    expect(bar()).toBeNull();
    await click("Menu");
    expect(screen.getByRole("button", { name: "Hide 2 lines" })).toBeEnabled();
    cleanup();
    await open(OFFER, SEGMENTS, "s2");
    expect(bar()).not.toBeNull();
  });

  it("leaves out what the app hid until asked, and brings it back", async () => {
    await open(NONE, autoHidden("copy-1", "copy-2"));
    expect(bar()).toHaveTextContent("2 lines copied from your speakers are hidden.");
    expect(shown()).toEqual(["them-1", "own", "them-2", "them-3"]);
    await click("Show");
    expect(bar()).toHaveTextContent("are dimmed");
    expect(shown()).toHaveLength(6);
    await click("Hide");
    expect(shown()).toHaveLength(4);
    await click("Bring back");
    expect(show).toHaveBeenCalledWith("s1", ["duplicate:x"]);
  });

  // The pane can be 112px wide; jsdom has no layout, so this checks the classes.
  it("lets its sentence and buttons wrap in a narrow pane", async () => {
    await open(NONE, autoHidden("copy-1", "copy-2"));
    const sentence = within(bar()!).getByRole("status");
    expect(sentence).toHaveClass("min-w-0");
    expect(sentence.className).not.toMatch(/truncate|nowrap|line-clamp|min-w-[1-9]/);
    expect(screen.getByRole("button", { name: "Show" }).parentElement).toHaveClass("flex-wrap");
  });

  it("speaks of one line as one", async () => {
    await open(NONE, autoHidden("copy-1"));
    expect(bar()).toHaveTextContent("1 line copied from your speakers is hidden.");
  });

  it("leaves a line the user hid in place", async () => {
    await open(
      NONE,
      autoHidden("copy-1", "copy-2").map((s) =>
        s.id === "own" || s.id === "copy-1" ? { ...s, hidden: 1 } : s,
      ),
    );
    expect(shown()).toEqual(["them-1", "copy-1", "own", "them-2", "them-3"]);
    expect(bar()).toHaveTextContent("1 line copied");
  });

  it("keeps no line selected once it leaves the transcript", async () => {
    await open(NONE, autoHidden("copy-1"));
    await click("Show");
    act(() => useAppStore.setState({ selectedSegmentIds: new Set(["copy-1"]) }));
    await click("Hide");
    expect(useAppStore.getState().selectedSegmentIds.size).toBe(0);
  });

  it("looks again when the lines change", async () => {
    const { rerender } = await open(OFFER);
    find.mockResolvedValue(NONE);
    rerender(<Page segments={autoHidden("copy-1", "copy-2")} />);
    // Even before the new answer, the old one can't offer what is now hidden.
    expect(bar()).toHaveTextContent("are hidden");
    expect(screen.queryByRole("button", { name: "Review" })).toBeNull();
    await act(async () => {});
    expect(find).toHaveBeenCalledTimes(2);
  });

  it("never shows one session's answer on another", async () => {
    let answer: (lines: DuplicateLines) => void = () => {};
    find.mockReturnValueOnce(new Promise((resolve) => (answer = resolve)));
    const { rerender } = render(
      <Page sessionId="s1" />,
    );
    find.mockResolvedValue(NONE);
    rerender(<Page sessionId="s2" />);
    await act(async () => answer(OFFER));
    expect(bar()).toBeNull();
  });

  it("reports a failed check and tries again", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    find.mockRejectedValueOnce("database is locked");
    render(<Page sessionId="s1" />);
    await act(async () => {});
    expect(bar()).toHaveTextContent("Couldn't check for copied lines.");
    find.mockResolvedValue(NONE);
    await click("Try again");
    expect(bar()).toBeNull();
  });
});
