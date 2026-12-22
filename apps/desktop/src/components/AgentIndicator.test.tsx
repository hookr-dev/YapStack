import type { ReactElement } from "react";
import { act, cleanup, render as rtlRender, screen } from "@testing-library/react";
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
import { PRESENCE_FIXTURES } from "@/test/presence-fixtures";
import { listen } from "@tauri-apps/api/event";
import { EVENTS } from "@/lib/events";
import { commands, type AgentConnections, type AgentRequest } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { AgentIndicator } from "./AgentIndicator";
import { SettingsPanel } from "./SettingsPanel";
import { TitleBar } from "./TitleBar";
import { TooltipProvider } from "./ui/tooltip";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const NAME = "Claude Code connected. Show recent activity";

const handlers = new Map<string, (event: { payload: unknown }) => void>();
const send = (event: string, payload: unknown) =>
  act(() => handlers.get(event)!({ payload }));

const claude = { client: "claude-code", sessions: 1, lastReadAt: null as string | null };
const state = (rest: Partial<AgentConnections> = {}): AgentConnections => ({
  seq: 1,
  enabled: true,
  connected: [claude],
  ...rest,
});

const request = (name: string, rest: Partial<AgentRequest> = {}): AgentRequest => ({
  at: "2026-12-21T10:00:00+00:00",
  client: "claude-code",
  kind: "tool",
  name,
  ok: true,
  results: 1,
  ...rest,
});

/// Renders and waits for the first reply to land.
async function show(initial: AgentConnections, ui: ReactElement = <AgentIndicator />) {
  vi.mocked(commands.getAgentConnections).mockResolvedValue(initial);
  rtlRender(ui, { wrapper: TooltipProvider });
  await act(async () => {});
}

const icon = () => screen.queryByRole("button", { name: /Show recent activity$/ });

beforeEach(() => {
  vi.clearAllMocks();
  handlers.clear();
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    handlers.set(event, handler as (event: { payload: unknown }) => void);
    return () => {};
  });
  useAppStore.setState({ currentView: "note-list", settingsRequest: null });
});

afterEach(() => {
  vi.useRealTimers();
  cleanup();
});

describe("AgentIndicator", () => {
  it("shows nothing until an app connects, and nothing after it leaves", async () => {
    await show(state({ connected: [] }));
    expect(icon()).toBeNull();

    send(EVENTS.AGENT_CONNECTIONS, state({ seq: 2 }));
    expect(screen.getByRole("button", { name: NAME })).toHaveAttribute("data-active", "false");

    send(EVENTS.AGENT_CONNECTIONS, state({ seq: 3, connected: [] }));
    expect(icon()).toBeNull();
  });

  it("sits in the title bar, left of the status", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(PRESENCE_FIXTURES.Ready);
    await show(state(), <TitleBar />);
    const status = screen.getByRole("button", { name: "Ready" });
    expect(
      screen.getByRole("button", { name: NAME }).compareDocumentPosition(status),
    ).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });

  it("shows nothing while access is off, even as refused requests arrive", async () => {
    await show(state({ enabled: false, connected: [] }));
    send(EVENTS.AGENT_REQUESTS, [request("search_library", { ok: false })]);
    expect(icon()).toBeNull();
  });

  it("keeps the newer event when an older reply arrives late", async () => {
    let reply: (c: AgentConnections) => void = () => {};
    vi.mocked(commands.getAgentConnections).mockReturnValue(
      new Promise((resolve) => (reply = resolve)),
    );
    rtlRender(<AgentIndicator />, { wrapper: TooltipProvider });
    await act(async () => {});
    send(EVENTS.AGENT_CONNECTIONS, state({ seq: 2 }));
    await act(async () => reply(state({ seq: 1, connected: [] })));
    expect(icon()).not.toBeNull();
  });

  it("holds one label through a burst, then rests", async () => {
    vi.useFakeTimers();
    await show(state());
    const button = icon()!;
    const pulsing = () => button.querySelector(".animate-presence-pulse") !== null;
    expect(pulsing()).toBe(false);

    send(EVENTS.AGENT_REQUESTS, [request("list_sessions"), request("search_library")]);
    expect(button).toHaveTextContent("Searching");
    // Only the icon darkens: the words stay as quiet as Ready beside them.
    expect(button.querySelector("svg")).toHaveClass("text-foreground");
    expect(button).toHaveClass("text-muted-foreground");
    expect(pulsing()).toBe(true);

    act(() => vi.advanceTimersByTime(3000));
    send(EVENTS.AGENT_REQUESTS, [request("get_transcript", { ok: false })]);
    expect(button).toHaveTextContent("Reading a transcript");

    act(() => vi.advanceTimersByTime(3900));
    expect(button).toHaveAttribute("data-active", "true");
    act(() => vi.advanceTimersByTime(200));
    expect(button).toHaveAttribute("data-active", "false");
    expect(pulsing()).toBe(false);
  });

  it.each([
    [request("get_notes"), "Reading notes"],
    [request("list_dictations"), "Listing dictations"],
    [request("yapstack_status"), "Checking the library"],
    [request("recap-day", { kind: "prompt" }), "Using a prompt"],
    [request("session/latest", { kind: "resource" }), "Reading a session"],
    [request("a_newer_tool"), "Using a tool"],
  ])("names the request: %#", async (r, label) => {
    await show(state());
    send(EVENTS.AGENT_REQUESTS, [r]);
    expect(icon()).toHaveTextContent(label);
  });

  it("keeps its accessible name, with no live region, while an app reads", async () => {
    await show(state());
    send(EVENTS.AGENT_REQUESTS, [request("search_library")]);
    const button = screen.getByRole("button", { name: NAME });
    expect(button.closest("[aria-live], [role=status]")).toBeNull();
    expect(button.querySelector("[aria-live], [role=status]")).toBeNull();
  });

  it("says in its tooltip who is connected and when each last read", async () => {
    const lastReadAt = new Date(Date.now() - 20 * 60_000).toISOString();
    await show(
      state({
        connected: [
          { ...claude, lastReadAt },
          { client: "cursor", sessions: 2, lastReadAt: null },
        ],
      }),
    );
    await userEvent.tab();
    expect(
      screen.getByRole("button", {
        name: "Claude Code and Cursor connected. Show recent activity",
      }),
    ).toHaveFocus();
    const tooltip = await screen.findByRole("tooltip");
    expect([...tooltip.querySelectorAll("p")].map((p) => p.textContent)).toEqual([
      "Claude Code connected · last read 20 min ago",
      "Cursor connected",
    ]);
  });

  it("opens Settings at Recent activity", async () => {
    const landed = vi.fn();
    Element.prototype.scrollIntoView = function (this: Element) {
      landed(this.getAttribute("data-setting-id"));
    };
    function MainWindow() {
      const inSettings = useAppStore((s) => s.currentView === "settings");
      return (
        <>
          <AgentIndicator />
          {inSettings && <SettingsPanel />}
        </>
      );
    }
    vi.mocked(commands.getAgentActivity).mockResolvedValue({
      status: "ok",
      data: { recent: [request("get_notes")], clientsThisWeek: ["claude-code"] },
    });
    await show(state(), <MainWindow />);
    await userEvent.click(icon()!);
    expect(await screen.findByText("Recent activity")).toBeInTheDocument();
    await vi.waitFor(() => expect(landed).toHaveBeenCalledWith("agent-activity"));
    expect(useAppStore.getState().settingsRequest).toBeNull();
    const clear = screen.getByRole("button", { name: "Clear" });
    expect(clear).toBeEnabled();
    expect(clear).not.toHaveFocus();
  });
});
