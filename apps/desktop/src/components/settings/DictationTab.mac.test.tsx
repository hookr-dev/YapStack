import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi } from "vitest";

vi.hoisted(() => {
  Object.defineProperty(navigator, "userAgent", {
    value: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)",
    configurable: true,
  });
});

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
import { DictationTab } from "./DictationTab";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

describe("DictationTab on a Mac", () => {
  it("shows a slot's shortcut with Mac key symbols", async () => {
    useAppStore.setState({
      settings: {
        ...useAppStore.getState().settings,
        shortcutBindings: {},
        dictation: {
          enabled: true,
          activationMode: "hold",
          slots: [
            {
              id: "1",
              name: "Dictate",
              enabled: true,
              style: "standard",
              model: "off",
              prompt: "",
              outputAction: "paste",
              defaultBinding: "Control+Shift+D",
            },
          ],
        },
      },
      updateSettings: vi.fn(),
    });
    render(<DictationTab />);
    const header = screen.getByRole("button", { name: "Edit Dictate" });
    expect(within(header).getAllByText(/./, { selector: "kbd" }).map((k) => k.textContent)).toEqual(["⌃", "⇧", "D"]);

    await userEvent.click(header);
    expect(screen.getByRole("button", { name: "Change shortcut, ⌃⇧D" })).toBeInTheDocument();
  });
});
