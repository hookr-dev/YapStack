import { render, screen, cleanup, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import type { RecordingJournalEntry } from "@/lib/recording-journal";

const { readRecordingJournal } = vi.hoisted(() => ({
  readRecordingJournal: vi.fn(),
}));
vi.mock("@/lib/tauri", () => ({ commands: { readRecordingJournal } }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

import { RecordingLog } from "./RecordingLog";

const ENTRIES: RecordingJournalEntry[] = [
  {
    session_id: "earlier",
    ts_ms: Date.UTC(2026, 11, 2, 9),
    elapsed_ms: 0,
    event: { kind: "started", source: "MicOnly", part_index: 0 },
  },
  {
    session_id: "earlier",
    ts_ms: Date.UTC(2026, 11, 3, 8),
    elapsed_ms: null,
    event: { kind: "interrupted" },
  },
  {
    session_id: "latest",
    ts_ms: Date.UTC(2026, 11, 3, 10),
    elapsed_ms: 0,
    event: { kind: "started", source: "Mixed", part_index: 0 },
  },
  {
    session_id: "latest",
    ts_ms: Date.UTC(2026, 11, 3, 10, 5),
    elapsed_ms: 300_000,
    event: { kind: "device_switched", input: "Mic", device: "MacBook Pro Microphone" },
  },
];

describe("RecordingLog", () => {
  beforeEach(() => {
    readRecordingJournal.mockResolvedValue({ status: "ok", data: ENTRIES });
  });

  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("shows the newest recording's timeline and copies it", async () => {
    const user = userEvent.setup();
    const writeText = vi.spyOn(navigator.clipboard, "writeText");
    render(<RecordingLog />);

    const list = await screen.findByRole("list", { name: "Recording events" });
    expect(within(list).getAllByRole("listitem")).toHaveLength(2);
    expect(list).toHaveTextContent("Recording started (your mic + computer sound)");
    expect(list).toHaveTextContent("Microphone switched to MacBook Pro Microphone");

    await user.click(screen.getByRole("button", { name: "Copy" }));
    const copied = writeText.mock.calls[0][0] as string;
    expect(copied).toContain("session latest");
    expect(copied).toContain("Microphone switched to MacBook Pro Microphone");
    expect(copied).not.toContain("Recording started (your mic)");
  });

  it("says so when there are no recordings yet", async () => {
    readRecordingJournal.mockResolvedValue({ status: "ok", data: [] });
    render(<RecordingLog />);
    expect(await screen.findByText(/No recordings yet/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Copy" })).toBeDisabled();
  });

  it("surfaces a read failure", async () => {
    readRecordingJournal.mockResolvedValue({
      status: "error",
      error: { kind: "Internal", message: "disk unreadable" },
    });
    render(<RecordingLog />);
    expect(await screen.findByRole("alert")).toHaveTextContent("disk unreadable");
  });
});
