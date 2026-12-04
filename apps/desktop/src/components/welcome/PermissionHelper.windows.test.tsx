import { render, screen, within, cleanup } from "@testing-library/react";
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
import { setupMatchMedia } from "@/test/match-media";
import { PRESENCE_FIXTURES } from "@/test/presence-fixtures";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@/lib/utils", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/utils")>()),
  isMac: false,
  isWindows: true,
}));

import { commands } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { StatusCard } from "@/components/StatusCard";
import { WelcomePage } from "./WelcomePage";
import * as copy from "./welcome-copy";

const initial = useAppStore.getState();

function seed(microphone: "Granted" | "Denied") {
  useAppStore.setState({
    ...initial,
    welcomeVisibility: "auto",
    osPermissions: { microphone, accessibility: "Unavailable", automation: "Unavailable" },
    settings: { ...initial.settings, onboarding: { completedFlows: {} } },
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  setupMatchMedia();
});

afterEach(() => cleanup());

describe("Windows mic privacy", () => {
  it("capture blocked by the privacy switch shows the Windows row with a link to its page", async () => {
    seed("Denied");
    render(<WelcomePage />);

    expect(screen.queryByRole("heading", { name: copy.MIC_TITLE })).not.toBeInTheDocument();
    const row = screen.getByRole("heading", { name: copy.WINDOWS_MIC_TITLE }).closest("li")!;
    expect(within(row).getByText(copy.WINDOWS_MIC_BODY)).toBeInTheDocument();
    await userEvent.click(within(row).getByRole("button", { name: copy.OPEN_WINDOWS_SETTINGS }));
    expect(commands.openPrivacySettings).toHaveBeenCalledWith("Microphone");
  });

  it("shows no Windows row while the mic works, and no Mac-only rows", () => {
    seed("Granted");
    render(<WelcomePage />);

    expect(screen.queryByRole("heading", { name: copy.WINDOWS_MIC_TITLE })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: copy.SYSTEM_AUDIO_TITLE })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: copy.PASTE_TITLE })).not.toBeInTheDocument();
  });

  it("the status card's mic problem links to the privacy page when Windows blocks the mic", async () => {
    seed("Denied");
    const onOpenSettings = vi.fn();
    render(<StatusCard presence={PRESENCE_FIXTURES["Microphone unavailable"]} onOpenSettings={onOpenSettings} />);

    expect(screen.getByText(copy.HELPER_STEP)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: copy.OPEN_WINDOWS_SETTINGS }));
    expect(commands.openPrivacySettings).toHaveBeenCalledWith("Microphone");
    expect(onOpenSettings).not.toHaveBeenCalled();
  });

  it("the status card still opens audio settings when the mic is allowed", async () => {
    seed("Granted");
    const onOpenSettings = vi.fn();
    render(<StatusCard presence={PRESENCE_FIXTURES["Microphone unavailable"]} onOpenSettings={onOpenSettings} />);

    await userEvent.click(screen.getByRole("button", { name: "Open settings" }));
    expect(onOpenSettings).toHaveBeenCalledWith("audio");
  });
});
