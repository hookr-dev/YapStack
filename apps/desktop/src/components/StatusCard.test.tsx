import { render, screen, cleanup } from "@testing-library/react";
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
import { BANNED_TERMS, PRESENCE_FIXTURES } from "@/test/presence-fixtures";
import { useAppStore } from "@/stores/appStore";
import { StatusCard } from "./StatusCard";
import {
  BACKGROUND_CATCHING_UP,
  backgroundDownloading,
  DIAGNOSTICS_LINK,
  REWIND_LABEL,
} from "./status-card-copy";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const ring = (available_seconds: number) => ({
  capacity_samples: 0,
  samples_written: 0,
  available_samples: 0,
  capacity_seconds: 300,
  available_seconds,
  sample_rate: 48_000,
  channels: 1,
});

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({
    enginePhase: "ready",
    engineError: null,
    modelDownloadProgress: null,
    backfillActive: false,
    captureStatus: {
      state: "Capturing",
      mic_active: true,
      system_audio_active: true,
      error_message: null,
      mic_device_name: null,
    },
    bufferInfo: { mic: ring(272), system: null },
    devices: [],
    settings: { ...useAppStore.getState().settings, captureSource: "Mixed" },
  });
});

afterEach(() => {
  cleanup();
});

describe("StatusCard", () => {
  it.each(Object.entries(PRESENCE_FIXTURES))(
    "shows the payload's status line and no engineering terms: %s",
    (_name, presence) => {
      const { container } = render(
        <StatusCard presence={presence} onOpenSettings={vi.fn()} />,
      );
      expect(container).toHaveTextContent(presence.title);
      if (presence.detail) expect(container).toHaveTextContent(presence.detail);
      if (presence.action) {
        expect(
          screen.getByRole("button", { name: presence.action.label }),
        ).toBeInTheDocument();
      }
      expect(container.textContent).not.toMatch(BANNED_TERMS);
    },
  );

  it("offers no action unless the state needs you", () => {
    render(
      <StatusCard
        presence={PRESENCE_FIXTURES.Ready}
        onOpenSettings={vi.fn()}
      />,
    );
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual([
      DIAGNOSTICS_LINK,
    ]);
  });

  it("says what Rewind is keeping under Ready, at the set length", () => {
    useAppStore.setState((s) => ({ settings: { ...s.settings, bufferMaxSeconds: 300 } }));
    render(
      <StatusCard presence={PRESENCE_FIXTURES.Ready} onOpenSettings={vi.fn()} />,
    );
    expect(screen.getByText("Rewind is keeping the last 5 minutes")).toBeInTheDocument();
  });

  it.each(["Rewind paused", "Recording"])(
    "says nothing about Rewind's length when it isn't Ready: %s",
    (name) => {
      render(
        <StatusCard presence={PRESENCE_FIXTURES[name]} onOpenSettings={vi.fn()} />,
      );
      expect(screen.queryByText(/Rewind is keeping/)).not.toBeInTheDocument();
    },
  );

  it("shows how full Rewind is while it's on", () => {
    render(
      <StatusCard
        presence={PRESENCE_FIXTURES.Ready}
        onOpenSettings={vi.fn()}
      />,
    );
    const fill = screen.getByRole("meter", { name: REWIND_LABEL });
    expect(fill).toHaveAttribute("aria-valuetext", "4:32 of 5:00");
    expect(screen.getByText("4:32 of 5:00")).toBeInTheDocument();
  });

  it.each(["Rewind paused", "Recording"])(
    "hides Rewind's fill when it isn't listening: %s",
    (name) => {
      render(
        <StatusCard presence={PRESENCE_FIXTURES[name]} onOpenSettings={vi.fn()} />,
      );
      expect(
        screen.queryByRole("meter", { name: REWIND_LABEL }),
      ).not.toBeInTheDocument();
    },
  );

  it("drops the long saved-or-not sentence", () => {
    const presence = PRESENCE_FIXTURES.Ready;
    const { container } = render(
      <StatusCard presence={presence} onOpenSettings={vi.fn()} />,
    );
    expect(container).not.toHaveTextContent(presence.kept);
  });

  it("retries speech recognition from its Retry action", async () => {
    const autoSetup = vi.fn().mockResolvedValue(undefined);
    useAppStore.setState({
      autoSetup,
      enginePhase: "error",
      engineError: "ort session failed",
    });
    render(
      <StatusCard
        presence={PRESENCE_FIXTURES["Speech recognition didn't load"]}
        onOpenSettings={vi.fn()}
      />,
    );
    await userEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(screen.getByText("ort session failed")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(autoSetup).toHaveBeenCalledExactlyOnceWith({ retry: true });
  });

  it("sends a mic problem to the audio settings", async () => {
    const onOpenSettings = vi.fn();
    render(
      <StatusCard
        presence={PRESENCE_FIXTURES["Microphone unavailable"]}
        onOpenSettings={onOpenSettings}
      />,
    );
    await userEvent.click(screen.getByRole("button", { name: "Open settings" }));
    expect(onOpenSettings).toHaveBeenCalledExactlyOnceWith("audio");
  });

  it("links to Diagnostics", async () => {
    const onOpenSettings = vi.fn();
    render(
      <StatusCard
        presence={PRESENCE_FIXTURES.Recording}
        onOpenSettings={onOpenSettings}
      />,
    );
    await userEvent.click(screen.getByRole("button", { name: DIAGNOSTICS_LINK }));
    expect(onOpenSettings).toHaveBeenCalledExactlyOnceWith("diagnostics");
  });

  it.each([
    [
      "a speech download",
      { enginePhase: "downloading" as const, modelDownloadProgress: 41.6 },
      backgroundDownloading(42),
    ],
    ["catching up from earlier", { backfillActive: true }, BACKGROUND_CATCHING_UP],
  ])("names background work: %s", (_name, state, line) => {
    useAppStore.setState(state);
    render(
      <StatusCard
        presence={PRESENCE_FIXTURES["Ready, saving"]}
        onOpenSettings={vi.fn()}
      />,
    );
    expect(screen.getByText(line)).toBeInTheDocument();
  });

  it("names the mic that is recording, not a saved one that couldn't open", () => {
    useAppStore.setState({
      captureStatus: {
        state: "Capturing",
        mic_active: true,
        system_audio_active: true,
        error_message: null,
        mic_device_name: "Laptop Mic",
      },
      devices: [
        { id: "usb", name: "USB Mic", device_type: "Input", is_default: false },
        { id: "laptop", name: "Laptop Mic", device_type: "Input", is_default: true },
      ],
      settings: { ...useAppStore.getState().settings, selectedMicDeviceId: "usb" },
    });
    render(
      <StatusCard presence={PRESENCE_FIXTURES.Ready} onOpenSettings={vi.fn()} />,
    );
    expect(screen.getByText("Laptop Mic")).toBeInTheDocument();
    expect(screen.queryByText("USB Mic")).not.toBeInTheDocument();
  });

  it("shows only the meters for the sources being captured", () => {
    useAppStore.setState({
      settings: { ...useAppStore.getState().settings, captureSource: "MicOnly" },
    });
    render(
      <StatusCard
        presence={PRESENCE_FIXTURES.Ready}
        onOpenSettings={vi.fn()}
      />,
    );
    expect(
      screen.getAllByRole("meter").map((m) => m.getAttribute("aria-label")),
    ).toEqual(["Your mic level", REWIND_LABEL]);
  });
});
