import { renderHook, waitFor, act } from "@testing-library/react";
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

const { register, unregisterAll } = vi.hoisted(() => ({
  register: vi.fn().mockResolvedValue(undefined),
  unregisterAll: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-global-shortcut", () => ({ register, unregisterAll }));
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

import { useAppStore } from "@/stores/appStore";
import type { DictationSlot } from "@/stores/appStore";
import { useGlobalShortcuts } from "./useGlobalShortcuts";

const SLOT: DictationSlot = {
  id: "1",
  name: "Dictate",
  enabled: true,
  style: "standard",
  model: "inherit",
  prompt: "",
  outputAction: "paste",
  defaultBinding: "Control+Shift+D",
};

function setSlots(slots: DictationSlot[], shortcutBindings: Record<string, string> = {}) {
  useAppStore.setState((s) => ({
    settings: { ...s.settings, shortcutBindings, dictation: { ...s.settings.dictation, slots } },
  }));
}

const registered = () => register.mock.calls.map(([bindings]) => (bindings as string[])[0]);

beforeEach(() => {
  vi.clearAllMocks();
  setSlots([SLOT]);
});

describe("useGlobalShortcuts", () => {
  it("doesn't re-register when a slot's name or instructions change", async () => {
    renderHook(() => useGlobalShortcuts());
    await waitFor(() => expect(registered()).toContain("CommandOrControl+Shift+D"));
    const registers = register.mock.calls.length;
    const unregisters = unregisterAll.mock.calls.length;

    act(() => setSlots([{ ...SLOT, name: "Dictate now" }]));
    act(() => setSlots([{ ...SLOT, name: "Dictate now", prompt: "Be brief." }]));
    await act(async () => {});

    expect(register.mock.calls.length).toBe(registers);
    expect(unregisterAll.mock.calls.length).toBe(unregisters);
  });

  it("re-registers when a slot's shortcut changes", async () => {
    renderHook(() => useGlobalShortcuts());
    await waitFor(() => expect(registered()).toContain("CommandOrControl+Shift+D"));
    register.mockClear();

    act(() => setSlots([SLOT], { "global.dictation-1": "Alt+K" }));
    await waitFor(() => expect(registered()).toContain("Alt+K"));
    expect(registered()).not.toContain("CommandOrControl+Shift+D");
  });
});
