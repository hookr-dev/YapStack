import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { tauriEventMock, tauriCommandsMock } from "@/test/tauri-mocks";
import { listen } from "@tauri-apps/api/event";
import { commands, type ShellPresence } from "@/lib/tauri";
import { TooltipProvider } from "@/components/ui/tooltip";
import { PresenceChip as Chip } from "./PresenceChip";

const PresenceChip = () => (
  <TooltipProvider>
    <Chip />
  </TooltipProvider>
);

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
  title: "Ready",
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
      "Ready · Saving…",
    );
  });

  it("follows presence edges and ignores an older seq", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(presence({ seq: 1 }));
    render(<PresenceChip />);
    await screen.findByText("Ready");

    act(() =>
      emitPresence(presence({ seq: 2, state: "capture", title: "Dictating" })),
    );
    expect(screen.getByRole("button")).toHaveTextContent("Dictating");
    expect(document.querySelector("span[data-state]")).toHaveClass("bg-capture");

    act(() => emitPresence(presence({ seq: 1 })));
    expect(screen.getByRole("button")).toHaveTextContent("Dictating");
  });

  it("shows Ready as a green dot, never amber", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(presence({}));
    render(<PresenceChip />);
    await screen.findByText("Ready");
    const dot = document.querySelector("span[data-state]");
    expect(dot).toHaveClass("bg-ready");
    expect(dot).not.toHaveClass("bg-capture");
  });

  it("says what Rewind is keeping on hover", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(presence({}));
    render(<PresenceChip />);
    await userEvent.hover(await screen.findByRole("button", { name: "Ready" }));
    expect(
      (await screen.findAllByText("Rewind is keeping the last 5 minutes")).length,
    ).toBeGreaterThan(0);
  });
});
