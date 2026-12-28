import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  tauriCommandsMock,
  tauriCoreMock,
  tauriDpiMock,
  tauriEventMock,
  tauriSqlMock,
  tauriWebviewWindowMock,
  tauriWindowMock,
} from "@/test/tauri-mocks";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { DbDictationHistory } from "@/lib/db";
import { useAppStore } from "@/stores/appStore";
import { AppSidebar } from "./AppSidebar";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const dictation = (id: string): DbDictationHistory => ({
  id,
  slot_id: "1",
  slot_name: "Dictate",
  input_text: id,
  output_text: `Said ${id}`,
  ai_enabled: 0,
  ai_prompt: null,
  output_action: "paste",
  wav_file_path: null,
  wav_duration_seconds: 4,
  session_id: null,
  created_at: "2026-12-05 03:15:00",
});

const show = () => render(<AppSidebar />, { wrapper: TooltipProvider });

beforeEach(() => {
  const { settings } = useAppStore.getState();
  useAppStore.setState({
    settings: {
      ...settings,
      dictation: { ...settings.dictation, enabled: true },
      recentDictationsOpen: true,
    },
    dictationHistory: ["one", "two", "three", "four", "five", "six"].map(dictation),
  });
});
afterEach(cleanup);

it("copies one of the five latest dictations with a click", async () => {
  const user = userEvent.setup();
  show();
  expect(screen.queryByText("Said six")).toBeNull();
  await user.click(screen.getByRole("button", { name: /^Said four.*Copy$/ }));
  expect(await navigator.clipboard.readText()).toBe("Said four");
});

it("stays closed once closed", async () => {
  show();
  await userEvent.click(screen.getByRole("button", { name: "Dictation" }));
  expect(screen.queryByText("Said one")).toBeNull();
  cleanup();
  show();
  expect(screen.queryByText("Said one")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Dictation" }));
  expect(screen.getByText("Said one")).toBeTruthy();
});
