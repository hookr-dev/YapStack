import { act, render, renderHook, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { useAppStore } from "@/stores/appStore";
import { installDownloadedUpdate } from "@/lib/updater";
import { useUpdateCheck } from "@/hooks/useUpdateCheck";
import { UpdateBanner } from "./UpdateBanner";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@/lib/updater", () => ({
  downloadUpdate: vi.fn().mockResolvedValue(null),
  installDownloadedUpdate: vi.fn().mockResolvedValue(undefined),
}));

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({
    updateAvailable: { version: "2.0.0", body: undefined },
    updateDismissedVersion: null,
    updateReady: true,
    updateAfterRecording: false,
    activeSessionId: null,
  });
});

describe("UpdateBanner", () => {
  it("shows nothing until the update has downloaded", () => {
    useAppStore.setState({ updateReady: false });
    const { container } = render(<UpdateBanner />);
    expect(container.firstChild).toBeNull();
  });

  it("restarts into a downloaded update when nothing is recording", async () => {
    const user = userEvent.setup();
    render(<UpdateBanner />);
    await user.click(screen.getByRole("button", { name: "Update ready · Restart" }));
    expect(installDownloadedUpdate).toHaveBeenCalled();
  });

  it("waits for the recording to finish saving, then updates", async () => {
    const user = userEvent.setup();
    useAppStore.setState({ activeSessionId: "s1" });
    renderHook(() => useUpdateCheck());
    render(<UpdateBanner />);
    await user.click(screen.getByRole("button", { name: "Restart after this recording" }));
    expect(installDownloadedUpdate).not.toHaveBeenCalled();
    expect(screen.getByText("Restarts after this recording · Cancel")).toBeInTheDocument();

    act(() => useAppStore.setState({ sessionStopping: true }));
    expect(installDownloadedUpdate).not.toHaveBeenCalled();
    act(() => useAppStore.setState({ activeSessionId: null, sessionStopping: false }));
    expect(installDownloadedUpdate).toHaveBeenCalledTimes(1);
  });

  it("cancels a queued update when pressed again", async () => {
    const user = userEvent.setup();
    useAppStore.setState({ activeSessionId: "s1" });
    renderHook(() => useUpdateCheck());
    render(<UpdateBanner />);
    await user.click(screen.getByRole("button", { name: "Restart after this recording" }));
    await user.click(screen.getByRole("button", { name: "Restarts after this recording · Cancel" }));
    act(() => useAppStore.setState({ activeSessionId: null }));
    expect(installDownloadedUpdate).not.toHaveBeenCalled();
    expect(screen.getByText("Update ready · Restart")).toBeInTheDocument();
  });

  it("hides once the user dismisses that version", async () => {
    const user = userEvent.setup();
    render(<UpdateBanner />);
    await user.click(screen.getByRole("button", { name: "Dismiss update" }));
    expect(screen.queryByText("Update ready · Restart")).not.toBeInTheDocument();
  });
});
