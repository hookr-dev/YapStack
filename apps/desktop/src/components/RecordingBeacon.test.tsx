import { act, render, screen } from "@testing-library/react";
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
import { RecordingBeacon } from "./RecordingBeacon";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({
    sessionStopping: false,
    currentView: "note-list",
    selectedSessionId: null,
  });
});

describe("RecordingBeacon", () => {
  it("renders nothing when no active session", () => {
    useAppStore.setState({ activeSessionId: null });
    const { container } = render(<RecordingBeacon />);
    expect(container.firstChild).toBeNull();
  });

  it("renders Recording text when session is active", () => {
    useAppStore.setState({
      activeSessionId: "session-1",
      activeSessionStartTime: Date.now(),
    });
    render(<RecordingBeacon />);
    expect(screen.getByText("Recording")).toBeInTheDocument();
  });

  it("calls openSession on click", async () => {
    const openSession = vi.fn();
    useAppStore.setState({
      activeSessionId: "session-1",
      activeSessionStartTime: Date.now(),
      openSession,
    });
    render(<RecordingBeacon />);
    await userEvent.click(screen.getByText("Recording"));
    expect(openSession).toHaveBeenCalledWith("session-1");
  });

  it("marks a live recording with the capture color, never the error color", () => {
    useAppStore.setState({
      activeSessionId: "session-1",
      activeSessionStartTime: Date.now(),
    });
    render(<RecordingBeacon />);
    const beacon = screen.getByRole("button", { name: /Recording/ });
    expect(beacon.className).toContain("bg-capture/10");
    expect(beacon.innerHTML).not.toContain("destructive");
  });

  it("shows saving as a neutral state without the capture color", () => {
    useAppStore.setState({
      activeSessionId: "session-1",
      activeSessionStartTime: Date.now(),
      sessionStopping: true,
    });
    render(<RecordingBeacon />);
    const beacon = screen.getByRole("button", { name: "Saving…" });
    expect(beacon.outerHTML).not.toContain("capture");
  });

  it("displays elapsed time", () => {
    useAppStore.setState({
      activeSessionId: "session-1",
      activeSessionStartTime: Date.now() - 150000, // 2.5 minutes ago
    });
    render(<RecordingBeacon />);
    expect(screen.getByText("02:30")).toBeInTheDocument();
  });

  it("hides while the active session is the open view, and comes back elsewhere", () => {
    useAppStore.setState({
      activeSessionId: "session-1",
      activeSessionStartTime: Date.now(),
      currentView: "note-detail",
      selectedSessionId: "session-1",
    });
    const { container } = render(<RecordingBeacon />);
    expect(container.firstChild).toBeNull();
    act(() => useAppStore.setState({ selectedSessionId: "session-2" }));
    expect(screen.getByText("Recording")).toBeInTheDocument();
  });

  it("pulses with the presence animation, not ping or pulse", () => {
    useAppStore.setState({
      activeSessionId: "session-1",
      activeSessionStartTime: Date.now(),
    });
    render(<RecordingBeacon />);
    const html = screen.getByRole("button").innerHTML;
    expect(html).toContain("animate-presence-pulse");
    expect(html).not.toMatch(/animate-(ping|pulse)\b/);
  });
});
