import { fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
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
import { DEFAULT_DICTATION_SLOTS, useAppStore } from "@/stores/appStore";
import { useGlobalShortcuts } from "@/hooks/useGlobalShortcuts";
import { DictationTab } from "./DictationTab";

const { register } = vi.hoisted(() => ({ register: vi.fn().mockResolvedValue(undefined) }));
vi.mock("@tauri-apps/plugin-global-shortcut", () => ({
  register,
  unregisterAll: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

describe("DictationTab on a Mac", () => {
  it("shows the shipped default as ⌘⇧D and registers it on ⌘", async () => {
    useAppStore.setState({
      settings: {
        ...useAppStore.getState().settings,
        shortcutBindings: {},
        dictation: { enabled: true, activationMode: "hold", slots: [DEFAULT_DICTATION_SLOTS[0]!] },
      },
      updateSettings: vi.fn(),
    });
    renderHook(() => useGlobalShortcuts());
    render(<DictationTab />);
    const header = screen.getByRole("button", { name: "Edit Dictate" });
    expect(within(header).getAllByText(/./, { selector: "kbd" }).map((k) => k.textContent)).toEqual(["⌘", "⇧", "D"]);

    await userEvent.click(header);
    expect(screen.getByRole("button", { name: "Change shortcut, ⌘⇧D" })).toBeInTheDocument();
    await waitFor(() => expect(register).toHaveBeenCalledWith(["CommandOrControl+Shift+D"], expect.any(Function)));
  });

  it("records ⌃ as Control, not ⌘", async () => {
    const updateSettings = vi.fn((patch: Record<string, unknown>) =>
      useAppStore.setState((st) => ({ settings: { ...st.settings, ...patch } })),
    );
    useAppStore.setState({
      settings: {
        ...useAppStore.getState().settings,
        shortcutBindings: {},
        dictation: {
          enabled: true,
          activationMode: "hold",
          slots: [{ id: "2", name: "Notes", enabled: true, style: "standard", model: "off", prompt: "", outputAction: "paste" }],
        },
      },
      updateSettings: updateSettings as never,
    });
    render(<DictationTab />);
    await userEvent.click(screen.getByRole("button", { name: "Edit Notes" }));
    await userEvent.click(screen.getByRole("button", { name: "Set shortcut" }));
    fireEvent.keyDown(window, { key: "d", code: "KeyD", ctrlKey: true, shiftKey: true });
    fireEvent.keyUp(window, { key: "Control", code: "ControlLeft" });
    expect(useAppStore.getState().settings.shortcutBindings).toEqual({ "global.dictation-2": "Control+Shift+D" });
    expect(screen.getByRole("button", { name: "Change shortcut, ⌃⇧D" })).toBeInTheDocument();
  });
});
