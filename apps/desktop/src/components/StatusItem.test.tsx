import { act, render, screen, cleanup } from "@testing-library/react";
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
import { PRESENCE_FIXTURES } from "@/test/presence-fixtures";
import { listen } from "@tauri-apps/api/event";
import { commands, type ShellPresence } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { SettingsPanel } from "./SettingsPanel";
import { DIAGNOSTICS_LINK } from "./status-card-copy";
import { StatusItem } from "./StatusItem";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const { getRecentLogs } = vi.hoisted(() => ({ getRecentLogs: vi.fn() }));
vi.mock("@/lib/logs", async () => {
  const actual = await vi.importActual<typeof import("@/lib/logs")>("@/lib/logs");
  return {
    ...actual,
    getRecentLogs,
    subscribeLogs: vi.fn().mockResolvedValue(() => {}),
  };
});

let emitPresence: (p: ShellPresence) => void;

const at = (seq: number, p: ShellPresence): ShellPresence => ({ ...p, seq });

/// The main window's title bar and, once navigated, Settings.
function MainWindow() {
  const settingsOpen = useAppStore((s) => s.currentView === "settings");
  return (
    <>
      <StatusItem />
      {settingsOpen && <SettingsPanel />}
    </>
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  getRecentLogs.mockResolvedValue([
    { ts_ms: 1_700_000_000_000, level: "INFO", target: "yapstack", message: "capture started" },
  ]);
  vi.mocked(listen).mockImplementation(async (_event, handler) => {
    emitPresence = (payload) =>
      handler({ payload } as Parameters<typeof handler>[0]);
    return () => {};
  });
  useAppStore.setState({ currentView: "note-list", settingsRequest: null });
});

afterEach(() => {
  cleanup();
});

describe("StatusItem chip", () => {
  it.each(Object.entries(PRESENCE_FIXTURES))(
    "shows the payload's words: %s",
    async (_name, presence) => {
      vi.mocked(commands.getShellPresence).mockResolvedValue(presence);
      render(<StatusItem />);
      const chip = await screen.findByRole("button", {
        name: new RegExp(presence.title),
      });
      expect(chip).toHaveTextContent(
        presence.detail ? `${presence.title} · ${presence.detail}` : presence.title,
      );
    },
  );

  it("follows presence edges and ignores an older seq", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(
      PRESENCE_FIXTURES["Rewind on"],
    );
    render(<StatusItem />);
    await screen.findByText("Rewind on");

    act(() => emitPresence(at(2, PRESENCE_FIXTURES.Dictating)));
    expect(screen.getByRole("button")).toHaveTextContent("Dictating");
    expect(document.querySelector("span[data-state]")).toHaveClass("bg-capture");

    act(() => emitPresence(at(1, PRESENCE_FIXTURES["Rewind on"])));
    expect(screen.getByRole("button")).toHaveTextContent("Dictating");
  });

  it("keeps Rewind on neutral, never amber", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(
      PRESENCE_FIXTURES["Rewind on"],
    );
    render(<StatusItem />);
    await screen.findByText("Rewind on");
    const dot = document.querySelector("span[data-state]");
    expect(dot).toHaveClass("bg-listening");
    expect(dot).not.toHaveClass("bg-capture");
  });
});

describe("StatusItem card", () => {
  it("opens the card with the same words as the chip", async () => {
    const presence = PRESENCE_FIXTURES["Rewind on, saving"];
    vi.mocked(commands.getShellPresence).mockResolvedValue(presence);
    render(<StatusItem />);
    await userEvent.click(await screen.findByRole("button", { name: /Rewind on/ }));
    const card = await screen.findByRole("dialog");
    expect(card).toHaveTextContent(presence.title);
    expect(card).toHaveTextContent(presence.detail!);
  });

  it("reaches the logs in two clicks: the chip, then Diagnostics…", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(
      PRESENCE_FIXTURES["Rewind on"],
    );
    render(<MainWindow />);
    await userEvent.click(await screen.findByRole("button", { name: /Rewind on/ }));
    await userEvent.click(screen.getByRole("button", { name: DIAGNOSTICS_LINK }));

    expect(await screen.findByText("capture started")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Copy debug info" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(useAppStore.getState().settingsRequest).toBeNull();
  });

  it("opens Diagnostics directly on ⌥-click, without the card", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(
      PRESENCE_FIXTURES["Rewind on"],
    );
    render(<MainWindow />);
    const chip = await screen.findByRole("button", { name: /Rewind on/ });
    const user = userEvent.setup();
    await user.keyboard("{Alt>}");
    await user.click(chip);
    await user.keyboard("{/Alt}");

    expect(screen.queryByRole("dialog")).toBeNull();
    expect(await screen.findByText("capture started")).toBeInTheDocument();
  });
});
