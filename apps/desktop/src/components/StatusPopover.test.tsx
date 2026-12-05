import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  tauriCoreMock,
  tauriDpiMock,
  tauriEventMock,
  tauriSqlMock,
  tauriWebviewWindowMock,
  tauriWindowMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { useAppStore } from "@/stores/appStore";
import {
  SETUP_FAILED_BODY,
  SETUP_FAILED_TITLE,
} from "@/components/settings/transcription-copy";
import {
  CAPTURE_FAILED_STATUS,
  CAPTURE_FAILED_TITLE,
  ENGINE_FAILED_STATUS,
  StatusPopover,
} from "./StatusPopover";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const initialState = useAppStore.getState();

beforeEach(() => useAppStore.setState(initialState, true));
afterEach(cleanup);

describe("StatusPopover errors", () => {
  it("says transcription stopped and keeps the raw message behind Details", async () => {
    const user = userEvent.setup();
    const autoSetup = vi.fn().mockResolvedValue(undefined);
    useAppStore.setState({
      enginePhase: "error",
      engineError: "ort session failed: code 7",
      autoSetup,
    });
    render(<StatusPopover />);

    expect(screen.getByText(ENGINE_FAILED_STATUS)).toBeInTheDocument();
    expect(screen.getByText(SETUP_FAILED_BODY)).toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent(SETUP_FAILED_TITLE);
    expect(screen.queryByText("ort session failed: code 7")).toBeNull();

    await user.click(screen.getByRole("button", { name: /Details/ }));
    expect(screen.getByText("ort session failed: code 7")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(autoSetup).toHaveBeenCalledExactlyOnceWith({ retry: true });
  });

  it("sends a capture failure to the Audio settings", async () => {
    const user = userEvent.setup();
    useAppStore.setState({
      enginePhase: "ready",
      captureStatus: {
        state: "Error",
        mic_active: false,
        system_audio_active: false,
        error_message: "stream callback error: device lost",
      },
    });
    render(<StatusPopover />);

    expect(screen.getByText(CAPTURE_FAILED_STATUS)).toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent(CAPTURE_FAILED_TITLE);
    expect(screen.queryByText(/device lost/)).toBeNull();

    await user.click(screen.getByRole("button", { name: "Open settings" }));
    expect(useAppStore.getState().currentView).toBe("settings");
    expect(useAppStore.getState().settingsRequest).toBe("audio");
  });
});
