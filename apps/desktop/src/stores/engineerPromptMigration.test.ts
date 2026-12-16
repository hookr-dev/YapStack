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

/** SHA-256 of the Engineer prompt every build through persist version 38 shipped. */
const SHIPPED_UNTIL_V38_SHA256 = "eb40559713fd7873c000ef3f4d3a6c87ff67e64671e72601c2f19d1cb7b45c55";

const slot = (id: string, prompt: string) => ({
  id,
  name: `Slot ${id}`,
  enabled: true,
  style: "standard",
  model: "off",
  prompt,
  outputAction: "paste",
});

function seedPersisted(version: number, slots: ReturnType<typeof slot>[]) {
  localStorage.setItem(
    "yapstack-settings",
    JSON.stringify({
      state: { settings: { dictation: { enabled: true, activationMode: "hold", slots } } },
      version,
    }),
  );
}

async function load() {
  const mod = await import("./appStore");
  return { mod, settings: mod.useAppStore.getState().settings };
}

beforeEach(() => {
  vi.resetModules();
  localStorage.clear();
});

describe("upgrading the built-in Engineer prompt", () => {
  it("knows the exact text earlier builds shipped", async () => {
    const { mod } = await load();
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(mod.ENGINEER_PROMPT_UNTIL_V38));
    const sha = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
    expect(sha).toBe(SHIPPED_UNTIL_V38_SHA256);
    expect(mod.ENGINEER_PROMPT_UNTIL_V38).not.toBe(mod.DEFAULT_DICTATION_SLOTS[2]!.prompt);
  });

  it("gives an unedited Engineer slot the new prompt", async () => {
    const { mod: first } = await load();
    seedPersisted(38, [slot("3", first.ENGINEER_PROMPT_UNTIL_V38)]);
    vi.resetModules();
    const { mod, settings } = await load();
    expect(settings.dictation.slots[0]!.prompt).toBe(mod.DEFAULT_DICTATION_SLOTS[2]!.prompt);
  });

  it("leaves an edited Engineer prompt alone", async () => {
    const { mod: first } = await load();
    const edited = `${first.ENGINEER_PROMPT_UNTIL_V38}\n\nAlways answer in French.`;
    seedPersisted(38, [slot("3", edited)]);
    vi.resetModules();
    const { settings } = await load();
    expect(settings.dictation.slots[0]!.prompt).toBe(edited);
  });

  it("leaves other slots alone, even with the old Engineer text", async () => {
    const { mod: first } = await load();
    seedPersisted(38, [slot("custom", first.ENGINEER_PROMPT_UNTIL_V38)]);
    vi.resetModules();
    const { settings } = await load();
    expect(settings.dictation.slots[0]!.prompt).toBe(first.ENGINEER_PROMPT_UNTIL_V38);
  });

  it("runs once: the old text saved after the upgrade stays", async () => {
    const { mod: first } = await load();
    seedPersisted(39, [slot("3", first.ENGINEER_PROMPT_UNTIL_V38)]);
    vi.resetModules();
    const { settings } = await load();
    expect(settings.dictation.slots[0]!.prompt).toBe(first.ENGINEER_PROMPT_UNTIL_V38);
  });
});
