import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DbSegment } from "@/lib/db";
import type { DuplicateLines } from "@/lib/types";

const { find } = vi.hoisted(() => ({ find: vi.fn() }));
vi.mock("@/lib/db", async (original) => ({
  ...(await original<typeof import("@/lib/db")>()),
  findDuplicateLines: find,
}));
vi.mock("@/components/ChatView", () => ({
  ChatView: ({ segments, isEditable }: { segments: DbSegment[]; isEditable: boolean }) => (
    <ul data-testid="lines" data-editable={isEditable}>
      {segments.map((s) => (
        <li key={s.id}>{s.id}</li>
      ))}
    </ul>
  ),
}));

import { useAppStore } from "@/stores/appStore";
import { CompletedTranscript } from "./CompletedTranscript";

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

const NONE: DuplicateLines = { copies: [], offered: false, partlyCopied: 0, hidden: [] };
const OFFER: DuplicateLines = { ...NONE, copies: ["copy-1", "copy-2"], offered: true };
const HIDDEN: DuplicateLines = { ...NONE, hidden: [{ run: "duplicate:x", lines: 2 }] };

const hide = vi.fn();
const show = vi.fn();

async function open(result: DuplicateLines, segments = SEGMENTS, sessionId = "s1") {
  find.mockResolvedValue(result);
  const view = render(
    <CompletedTranscript sessionId={sessionId} segments={segments} isEditable />,
  );
  await act(async () => {});
  return view;
}

const bar = () => screen.queryByRole("group", { name: "Copied lines" });
const shown = () => screen.getAllByRole("listitem").map((li) => li.textContent);
const click = (name: string) => userEvent.click(screen.getByRole("button", { name }));

beforeEach(() => {
  vi.clearAllMocks();
  hide.mockResolvedValue(undefined);
  show.mockResolvedValue(undefined);
  useAppStore.setState({ hideDuplicateLines: hide, showDuplicateLines: show });
});
afterEach(cleanup);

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
      "Hide your copy of these 2 lines? 3 lines only partly copied will stay.",
    );
    expect(shown()).toEqual(["them-1", "copy-1", "them-2", "copy-2"]);
    expect(screen.getByTestId("lines")).toHaveAttribute("data-editable", "false");
    expect(hide).not.toHaveBeenCalled();

    await click("Cancel");
    expect(shown()).toHaveLength(6);
    expect(hide).not.toHaveBeenCalled();

    await click("Review");
    await click("Hide 2 lines");
    expect(hide).toHaveBeenCalledWith("s1", ["copy-1", "copy-2"]);
  });

  it("counts what is hidden and brings it back", async () => {
    await open(HIDDEN);
    expect(bar()).toHaveTextContent("2 lines copied from your speakers are hidden.");
    await click("Bring back");
    expect(show).toHaveBeenCalledWith("s1", ["duplicate:x"]);
  });

  it("speaks of one line as one", async () => {
    await open({ ...NONE, hidden: [{ run: "duplicate:x", lines: 1 }] });
    expect(bar()).toHaveTextContent("1 line copied from your speakers is hidden.");
  });

  it("looks again when the lines change", async () => {
    const { rerender } = await open(OFFER);
    find.mockResolvedValue(HIDDEN);
    rerender(<CompletedTranscript sessionId="s1" segments={[...SEGMENTS]} isEditable />);
    await act(async () => {});
    expect(bar()).toHaveTextContent("are hidden");
  });

  it("never shows one session's answer on another", async () => {
    let answer: (lines: DuplicateLines) => void = () => {};
    find.mockReturnValueOnce(new Promise((resolve) => (answer = resolve)));
    const { rerender } = render(
      <CompletedTranscript sessionId="s1" segments={SEGMENTS} isEditable />,
    );
    find.mockResolvedValue(NONE);
    rerender(<CompletedTranscript sessionId="s2" segments={SEGMENTS} isEditable />);
    await act(async () => answer(OFFER));
    expect(bar()).toBeNull();
  });

  it("reports a failed check and tries again", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    find.mockRejectedValueOnce("database is locked");
    render(<CompletedTranscript sessionId="s1" segments={SEGMENTS} isEditable />);
    await act(async () => {});
    expect(bar()).toHaveTextContent("Couldn't check for copied lines.");
    find.mockResolvedValue(NONE);
    await click("Try again");
    expect(bar()).toBeNull();
  });
});
