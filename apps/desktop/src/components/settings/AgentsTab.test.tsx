import { act, render, screen, cleanup } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  MOCK_AGENT_ACCESS,
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { listen } from "@tauri-apps/api/event";
import { EVENTS } from "@/lib/events";
import { commands, type AgentRequest } from "@/lib/tauri";
import { AgentsTab } from "./AgentsTab";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const SWITCH = "Let AI apps read my library";

describe("AgentsTab", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });
  afterEach(cleanup);

  it("is off until the person turns it on, and says what apps can see", async () => {
    render(<AgentsTab />);
    const toggle = await screen.findByRole("switch", { name: SWITCH });
    expect(toggle).not.toBeChecked();
    expect(screen.getByText("Status: Off")).toBeInTheDocument();
    expect(
      screen.getByText(/including ones synced from your other devices/),
    ).toBeInTheDocument();
    expect(
      screen.getByText(/stored unencrypted on this computer/),
    ).toBeInTheDocument();
    expect(
      screen.getByText(/^Letting apps read your library doesn't upload it/),
    ).toBeInTheDocument();

    await userEvent.click(toggle);
    expect(commands.setAgentAccessEnabled).toHaveBeenCalledWith(true);
    expect(
      await screen.findByText("Status: On · no app has used it this week"),
    ).toBeInTheDocument();
  });

  it("copies an app's setup text and tests its connection", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    render(<AgentsTab />);

    const copyClaudeCode = await screen.findByRole("button", {
      name: "Copy setup for Claude Code",
    });
    await userEvent.click(copyClaudeCode);
    expect(commands.getAgentSnippet).toHaveBeenCalledWith("claude-code");
    expect(writeText).toHaveBeenCalledWith(
      expect.stringContaining("claude mcp add"),
    );
    expect(
      await screen.findByRole("button", {
        name: "Copied setup for Claude Code",
      }),
    ).toBeInTheDocument();

    await userEvent.click(
      screen.getByRole("button", { name: "Test Claude Code" }),
    );
    expect(commands.testAgentConnection).toHaveBeenCalledWith("claude-code");
    expect(
      await screen.findByText(
        "Answers · 6 tools · sees transcripts, notes and dictations",
      ),
    ).toBeInTheDocument();
  });

  it("says that hiding a folder also hides deleted dictated notes", async () => {
    render(<AgentsTab />);
    expect(
      (await screen.findAllByText(/Also hides dictated notes you've deleted\./)).length,
    ).toBeGreaterThan(0);
  });

  it("offers no setup text while running from a disk image", async () => {
    vi.mocked(commands.getAgentSnippet).mockResolvedValue({
      status: "ok",
      data: {
        kind: "moveToApplications",
        serverPath: "/Volumes/YapStack/yapstack-mcp",
      },
    });
    render(<AgentsTab />);
    expect(
      await screen.findByText(
        /Move YapStack to your Applications folder first/,
      ),
    ).toBeInTheDocument();
    for (const button of screen.getAllByRole("button", {
      name: /^Copy setup for /,
    })) {
      expect(button).toBeDisabled();
    }
  });

  it("keeps the last kind on, so a view never sees nothing", async () => {
    vi.mocked(commands.getAgentAccess).mockResolvedValue({
      status: "ok",
      data: {
        ...MOCK_AGENT_ACCESS,
        defaultView: {
          ...MOCK_AGENT_ACCESS.defaultView,
          transcripts: false,
          dictations: false,
        },
      },
    });
    render(<AgentsTab />);
    const [notes] = await screen.findAllByRole("switch", { name: "Notes" });
    expect(notes).toBeChecked();
    expect(notes).toBeDisabled();
    expect(
      screen.getByText("One kind stays on. To share nothing, turn access off."),
    ).toBeInTheDocument();

    const [transcripts] = screen.getAllByRole("switch", {
      name: "Meeting and session transcripts",
    });
    await userEvent.click(transcripts);
    expect(commands.setAgentView).toHaveBeenCalledWith(
      null,
      expect.objectContaining({
        transcripts: true,
        notes: true,
        dictations: false,
      }),
    );
  });

  const logged = (recent: AgentRequest[]) => ({
    status: "ok" as const,
    data: { recent, clientsThisWeek: [...new Set(recent.map((r) => r.client))] },
  });
  const search: AgentRequest = {
    at: new Date().toISOString(),
    client: "claude-code",
    kind: "tool",
    name: "search_library",
    ok: true,
    results: 4,
  };

  it("lists recent requests without content, and clears them", async () => {
    vi.mocked(commands.getAgentActivity)
      .mockResolvedValueOnce(logged([search]))
      .mockResolvedValueOnce(logged([]));
    render(<AgentsTab />);
    expect(
      await screen.findByText("searched the library · 4 results"),
    ).toBeInTheDocument();
    expect(screen.getAllByText("Claude Code").length).toBeGreaterThan(1);

    await userEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(commands.clearAgentActivity).toHaveBeenCalled();
    expect(
      await screen.findByText(/No app has read your library yet/),
    ).toBeInTheDocument();
  });

  it("adds requests as they arrive and says which apps are connected", async () => {
    const handlers = new Map<string, (event: { payload: unknown }) => void>();
    vi.mocked(listen).mockImplementation(async (event, handler) => {
      handlers.set(event, handler as (event: { payload: unknown }) => void);
      return () => {};
    });
    vi.mocked(commands.getAgentAccess).mockResolvedValue({
      status: "ok",
      data: { ...MOCK_AGENT_ACCESS, enabled: true },
    });
    vi.mocked(commands.getAgentActivity)
      .mockResolvedValueOnce(logged([]))
      .mockResolvedValueOnce(logged([search]));
    render(<AgentsTab />);
    expect(
      await screen.findByText("No app has read your library yet."),
    ).toBeInTheDocument();

    act(() => handlers.get(EVENTS.AGENT_REQUESTS)!({ payload: [search] }));
    expect(
      await screen.findByText("searched the library · 4 results"),
    ).toBeInTheDocument();
    expect(screen.getByText("Status: On · 1 app used it this week")).toBeInTheDocument();

    const agent = (client: string) => ({ client, sessions: 1, lastReadAt: null });
    act(() =>
      handlers.get(EVENTS.AGENT_CONNECTIONS)!({
        payload: { seq: 1, enabled: true, connected: [agent("claude-code"), agent("cursor")] },
      }),
    );
    expect(
      screen.getByText("Status: On · Claude Code and Cursor connected"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("No queries or content are recorded."),
    ).toBeInTheDocument();
  });

  it("ignores an older activity reply that lands after a newer one", async () => {
    let onRequests: (event: { payload: unknown }) => void = () => {};
    vi.mocked(listen).mockImplementation(async (event, handler) => {
      if (event === EVENTS.AGENT_REQUESTS) onRequests = handler as typeof onRequests;
      return () => {};
    });
    let replyLate: (value: ReturnType<typeof logged>) => void = () => {};
    vi.mocked(commands.getAgentActivity)
      .mockReturnValueOnce(new Promise((resolve) => (replyLate = resolve)))
      .mockResolvedValueOnce(logged([search]));
    render(<AgentsTab />);
    await screen.findByText("Recent activity");
    act(() => onRequests({ payload: [search] }));
    await screen.findByText("searched the library · 4 results");

    await act(async () => replyLate(logged([])));
    expect(screen.getByText("searched the library · 4 results")).toBeInTheDocument();
  });
});
