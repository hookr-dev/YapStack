import { describe, it, expect, beforeEach, vi } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const slot = (id: string, defaultBinding?: string) => ({
  id,
  name: `Slot ${id}`,
  enabled: true,
  style: "standard",
  model: "off",
  prompt: "",
  outputAction: "paste",
  ...(defaultBinding ? { defaultBinding } : {}),
});

/** Settings saved by a build whose built-in slots defaulted to "Control+Shift+…". */
function seedPersisted(version: number) {
  localStorage.setItem(
    "yapstack-settings",
    JSON.stringify({
      state: {
        settings: {
          shortcutBindings: { "global.dictation-2": "Alt+K" },
          dictation: {
            enabled: true,
            activationMode: "hold",
            slots: [
              slot("1", "Control+Shift+D"),
              slot("2", "Control+Shift+C"),
              slot("3", "Control+Shift+X"),
              slot("custom"),
            ],
          },
        },
      },
      version,
    }),
  );
}

async function launch() {
  const { useAppStore } = await import("./appStore");
  return useAppStore.getState().settings;
}

beforeEach(() => {
  vi.resetModules();
  localStorage.clear();
});

describe("upgrading the built-in slots' Control defaults", () => {
  it("stores them as the CommandOrControl shortcut they always fired on", async () => {
    seedPersisted(36);
    const settings = await launch();
    expect(settings.dictation.slots.map((s) => [s.id, s.defaultBinding])).toEqual([
      ["1", "CommandOrControl+Shift+D"],
      ["2", "CommandOrControl+Shift+C"],
      ["3", "CommandOrControl+Shift+X"],
      ["custom", undefined],
    ]);
  });

  it("leaves the user's own shortcuts alone", async () => {
    seedPersisted(36);
    const settings = await launch();
    expect(settings.shortcutBindings).toEqual({ "global.dictation-2": "Alt+K" });
  });

  it("runs once: a Control default saved after the upgrade stays Control", async () => {
    seedPersisted(38);
    const settings = await launch();
    expect(settings.dictation.slots[0]!.defaultBinding).toBe("Control+Shift+D");
  });
});
