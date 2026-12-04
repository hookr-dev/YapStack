import { act, render, screen } from "@testing-library/react";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { tauriEventMock, tauriCommandsMock } from "@/test/tauri-mocks";
import { listen } from "@tauri-apps/api/event";
import { commands, type ShellPresence } from "@/lib/tauri";
import { PresenceChip } from "./PresenceChip";

vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

let emitPresence: (p: ShellPresence) => void;

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(listen).mockImplementation(async (_event, handler) => {
    emitPresence = (payload) =>
      handler({ payload } as Parameters<typeof handler>[0]);
    return () => {};
  });
});

const presence = (p: Partial<ShellPresence>): ShellPresence => ({
  seq: 1,
  state: "rewind_on",
  title: "Rewind on",
  detail: null,
  ...p,
});

describe("PresenceChip", () => {
  it("shows the words the getter returns", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(
      presence({ detail: "Saving…" }),
    );
    render(<PresenceChip />);
    expect(await screen.findByRole("button")).toHaveTextContent(
      "Rewind on · Saving…",
    );
  });

  it("follows presence edges and ignores an older seq", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(presence({ seq: 1 }));
    render(<PresenceChip />);
    await screen.findByText("Rewind on");

    act(() =>
      emitPresence(presence({ seq: 2, state: "capture", title: "Dictating" })),
    );
    expect(screen.getByRole("button")).toHaveTextContent("Dictating");
    expect(document.querySelector("[data-state]")).toHaveClass("bg-capture");

    act(() => emitPresence(presence({ seq: 1 })));
    expect(screen.getByRole("button")).toHaveTextContent("Dictating");
  });

  it("keeps Rewind on neutral, never amber", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(presence({}));
    render(<PresenceChip />);
    await screen.findByText("Rewind on");
    const dot = document.querySelector("[data-state]");
    expect(dot).toHaveClass("bg-listening");
    expect(dot).not.toHaveClass("bg-capture");
  });
});
