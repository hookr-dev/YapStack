import { render, screen } from "@testing-library/react";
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
import { RecordSplitButton } from "./RecordSplitButton";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const buffer = (seconds: number) => ({
  mic: {
    capacity_samples: 0,
    samples_written: 0,
    available_samples: 0,
    capacity_seconds: 300,
    available_seconds: seconds,
    sample_rate: 16000,
    channels: 1,
  },
  system: null,
});

type Store = ReturnType<typeof useAppStore.getState>;
let createAndStartSession: ReturnType<typeof vi.fn<Store["createAndStartSession"]>>;
let createManualNote: ReturnType<typeof vi.fn<Store["createManualNote"]>>;

beforeEach(() => {
  createAndStartSession = vi.fn<Store["createAndStartSession"]>().mockResolvedValue(undefined);
  createManualNote = vi.fn<Store["createManualNote"]>().mockResolvedValue(undefined);
  useAppStore.setState({
    enginePhase: "ready",
    captureStatus: {
      state: "Capturing",
      mic_active: true,
      system_audio_active: false,
      error_message: null,
    },
    activeSessionId: null,
    creatingSession: false,
    bufferInfo: buffer(252),
    createAndStartSession,
    createManualNote,
  });
});

describe("RecordSplitButton", () => {
  it("records now and says how much Rewind holds", async () => {
    const user = userEvent.setup();
    render(<RecordSplitButton />);
    expect(screen.getByText("4:12")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Record" }));
    expect(createAndStartSession).toHaveBeenCalledWith(undefined, "sidebar");
  });

  it("starts from earlier with only the lengths Rewind holds", async () => {
    const user = userEvent.setup();
    render(<RecordSplitButton />);
    await user.click(screen.getByRole("button", { name: "More ways to start" }));
    expect(screen.getByRole("menuitem", { name: "Start from 2 minutes ago" })).toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: "Start from 5 minutes ago" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("menuitem", { name: /as far back as possible/ }));
    expect(createAndStartSession).toHaveBeenCalledWith(252, "sidebar");
  });

  it("explains an empty Rewind and still offers a new note", async () => {
    useAppStore.setState({ bufferInfo: buffer(0) });
    const user = userEvent.setup();
    render(<RecordSplitButton />);
    expect(screen.queryByText(/kept/)).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "More ways to start" }));
    expect(screen.getByRole("menuitem", { name: "Turn on Rewind to keep recent audio" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    await user.click(screen.getByRole("menuitem", { name: /New note/ }));
    expect(createManualNote).toHaveBeenCalled();
  });

  it("can't record while a session is running", () => {
    useAppStore.setState({ activeSessionId: "s1" });
    render(<RecordSplitButton />);
    expect(screen.getByRole("button", { name: "Recording" })).toBeDisabled();
  });
});
