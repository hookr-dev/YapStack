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

async function store() {
  const { useAppStore } = await import("./appStore");
  return useAppStore.getState().settings.dictation.slots;
}

beforeEach(() => {
  vi.resetModules();
  localStorage.clear();
});

describe("dictation styles (persist v36)", () => {
  it("moves every existing slot to Verbatim and keeps its name and model", async () => {
    localStorage.setItem(
      "yapstack-settings",
      JSON.stringify({
        state: {
          settings: {
            dictation: {
              enabled: true,
              activationMode: "hold",
              slots: [
                { id: "1", name: "Raw Dictation", enabled: true, model: "off", prompt: "", outputAction: "paste" },
                { id: "2", name: "Clean & Focus", enabled: true, model: "inherit", prompt: "Clean.", outputAction: "paste" },
              ],
            },
          },
        },
        version: 35,
      }),
    );

    const slots = await store();

    expect(slots.map((s) => [s.name, s.style, s.model])).toEqual([
      ["Raw Dictation", "verbatim", "off"],
      ["Clean & Focus", "verbatim", "inherit"],
    ]);
  });

  it("starts a new install on Standard with AI off and a slot named Dictate", async () => {
    const slots = await store();

    expect(slots.every((s) => s.style === "standard" && s.model === "off")).toBe(true);
    expect(slots[0]?.name).toBe("Dictate");
  });
});
