import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  MOCK_AGENT_ACCESS,
  tauriCommandsMock,
  tauriCoreMock,
  tauriDpiMock,
  tauriEventMock,
  tauriSqlMock,
  tauriWebviewWindowMock,
  tauriWindowMock,
} from "@/test/tauri-mocks";
import type { DbFolder } from "@/lib/db";
import { buildFolderTree } from "@/lib/folder-tree";
import { commands } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { FolderItem } from "./FolderItem";

const { deleteFolder } = vi.hoisted(() => ({ deleteFolder: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@/lib/db", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/db")>()),
  deleteFolder,
}));

const folder = (id: string, name: string, parent_id: string | null = null): DbFolder => ({
  id,
  name,
  parent_id,
  sort_order: 0,
  icon: null,
  color: null,
  description: null,
  created_at: "2026-12-01 09:00:00",
  updated_at: "2026-12-01 09:00:00",
});

const FOLDERS = [
  folder("hr", "HR"),
  folder("reviews", "Reviews", "hr"),
  folder("drafts", "Drafts", "reviews"),
  folder("pay", "Pay", "reviews"),
  folder("work", "Work"),
  folder("q4", "Q4", "work"),
];

const DEFAULT_VIEW = MOCK_AGENT_ACCESS.defaultView;

function setAccess(enabled: boolean, hidden: string[], cursorHidden?: string[]) {
  vi.mocked(commands.getAgentAccess).mockResolvedValue({
    status: "ok",
    data: {
      enabled,
      defaultView: { ...DEFAULT_VIEW, hiddenFolders: hidden },
      clients: cursorHidden
        ? [{ client: "cursor", view: { ...DEFAULT_VIEW, hiddenFolders: cursorHidden } }]
        : [],
    },
  });
}

async function chooseDelete(id: string) {
  useAppStore.setState({ folders: FOLDERS });
  const find = (nodes: ReturnType<typeof buildFolderTree>): (typeof nodes)[number] | undefined =>
    nodes.find((n) => n.folder.id === id) ?? nodes.map((n) => find(n.children)).find(Boolean);
  const node = find(buildFolderTree(FOLDERS))!;
  render(<FolderItem folder={node.folder} childNodes={node.children} depth={0} />);
  fireEvent.contextMenu(screen.getByText(node.folder.name));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
}

describe("deleting a folder", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    deleteFolder.mockResolvedValue(undefined);
  });
  afterEach(cleanup);

  it.each([
    ["hidden itself", true, ["reviews"]],
    ["inside a hidden folder", true, ["hr"]],
    ["hidden while no app can read the library", false, ["reviews"]],
  ])("asks first when the folder is %s", async (_, enabled, hidden) => {
    setAccess(enabled, hidden);
    await chooseDelete("reviews");

    const dialog = await screen.findByRole("alertdialog", { name: "Delete “Reviews”?" });
    expect(dialog).toHaveTextContent(
      "any AI app you let read your library can read its sessions",
    );
    expect(deleteFolder).not.toHaveBeenCalled();

    await userEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(deleteFolder).toHaveBeenCalledWith("reviews"));
  });

  it("keeps the folder when the person cancels", async () => {
    setAccess(true, ["reviews"]);
    await chooseDelete("reviews");
    await userEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(deleteFolder).not.toHaveBeenCalled();
    expect(commands.setAgentView).not.toHaveBeenCalled();
  });

  it("asks when only one app's own view hides the folder", async () => {
    setAccess(true, [], ["reviews"]);
    await chooseDelete("reviews");
    expect(await screen.findByRole("alertdialog")).toBeInTheDocument();
  });

  it("stays one click for a folder no view hides", async () => {
    setAccess(true, ["hr"]);
    await chooseDelete("work");
    await waitFor(() => expect(deleteFolder).toHaveBeenCalledWith("work"));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(commands.setAgentView).not.toHaveBeenCalled();
  });

  it("hides its subfolders directly before deleting, even while access is off", async () => {
    setAccess(false, ["hr", "pay"], ["reviews"]);
    await chooseDelete("reviews");
    await userEvent.click(await screen.findByRole("button", { name: "Delete" }));
    await waitFor(() => expect(deleteFolder).toHaveBeenCalledWith("reviews"));

    expect(vi.mocked(commands.setAgentView).mock.calls).toEqual([
      [null, { ...DEFAULT_VIEW, hiddenFolders: ["hr", "pay", "drafts"] }],
      ["cursor", { ...DEFAULT_VIEW, hiddenFolders: ["reviews", "drafts", "pay"] }],
    ]);
    const lastHide = Math.max(...vi.mocked(commands.setAgentView).mock.invocationCallOrder);
    expect(lastHide).toBeLessThan(deleteFolder.mock.invocationCallOrder[0]);
  });

  it("keeps the folder when its subfolders can't be hidden", async () => {
    setAccess(false, ["reviews"]);
    vi.mocked(commands.setAgentView).mockResolvedValueOnce({
      status: "error",
      error: { type: "Internal", message: "disk full" },
    } as never);
    await chooseDelete("reviews");
    await userEvent.click(await screen.findByRole("button", { name: "Delete" }));
    await waitFor(() => expect(commands.setAgentView).toHaveBeenCalled());
    expect(deleteFolder).not.toHaveBeenCalled();
  });
});
