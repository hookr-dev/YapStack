import { render, screen, cleanup } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, afterEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { commands } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import type { ScreenCapturePermission } from "@/lib/screen-capture-permission";
import type { CaptureSourceDto } from "@/lib/types";
import { SystemAudioOffNotice } from "./SystemAudioOffNotice";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@aptabase/tauri", () => ({
  trackEvent: vi.fn().mockResolvedValue(undefined),
}));

function renderWith(
  permission: ScreenCapturePermission,
  captureSource: CaptureSourceDto = "Mixed",
) {
  useAppStore.setState((s) => ({
    screenCapturePermission: permission,
    settings: { ...s.settings, captureSource },
  }));
  render(<SystemAudioOffNotice />);
}

afterEach(cleanup);

describe("SystemAudioOffNotice", () => {
  it("denied: explains system audio is off and opens the Screen Recording pane", async () => {
    renderWith("Denied");

    expect(screen.getByRole("status")).toHaveTextContent(
      "System audio is off. Allow YapStack in System Settings › Privacy › Screen Recording to include the other side of calls.",
    );
    await userEvent.click(
      screen.getByRole("button", { name: "Open System Settings" }),
    );
    expect(commands.openPrivacySettings).toHaveBeenCalledWith("ScreenRecording");
  });

  it.each<ScreenCapturePermission>(["Granted", "NotDetermined", "Unavailable"])(
    "%s: shows nothing",
    (permission) => {
      renderWith(permission);
      expect(screen.queryByRole("status")).toBeNull();
    },
  );

  it("denied but mic-only by choice: shows nothing", () => {
    renderWith("Denied", "MicOnly");
    expect(screen.queryByRole("status")).toBeNull();
  });
});
