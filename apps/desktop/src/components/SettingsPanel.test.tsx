import { render, screen, cleanup, within } from "@testing-library/react";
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
  tauriOpenerMock,
  tauriDialogMock,
  tauriPathMock,
} from "@/test/tauri-mocks";
import { useAppStore } from "@/stores/appStore";
import { buildInsight } from "@/lib/insights";
import {
  REWIND_DEFINITION,
  REWIND_SHEET_DICTATION,
  REWIND_SHEET_MIC_DOT,
  REWIND_SHEET_PAUSE,
} from "@/lib/backfill";
import { SettingsPanel } from "./SettingsPanel";
import {
  ANALYTICS_DEFAULT,
  ANALYTICS_SUMMARY,
  LEAVES_TITLE,
} from "./settings/privacy-copy";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@tauri-apps/plugin-opener", () => tauriOpenerMock());
vi.mock("@tauri-apps/plugin-dialog", () => tauriDialogMock());
vi.mock("@tauri-apps/api/path", () => tauriPathMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@tauri-apps/api/app", () => ({ getVersion: vi.fn().mockResolvedValue("1.2.3") }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@/lib/logs", async () => ({
  ...(await vi.importActual<typeof import("@/lib/logs")>("@/lib/logs")),
  getRecentLogs: vi.fn().mockResolvedValue([]),
  subscribeLogs: vi.fn().mockResolvedValue(() => {}),
}));

type Page =
  | "General"
  | "Recording"
  | "Transcription"
  | "AI"
  | "Dictation"
  | "Live insights"
  | "Sync"
  | "Shortcuts"
  | "Advanced"
  | "About";

/// Every control in the settings inventory before the regroup, and where it
/// lives now. `fold` marks rows behind the page's Advanced fold.
const INVENTORY: { control: string; page: Page; find: string | RegExp; fold?: boolean }[] = [
  { control: "Theme: light", page: "General", find: "Light" },
  { control: "Theme: dark", page: "General", find: "Dark" },
  { control: "Theme: system", page: "General", find: "Match system" },
  { control: "Launch at login", page: "General", find: "Launch at login" },
  { control: "Analytics", page: "General", find: "Share anonymous usage analytics" },
  { control: "Recording indicator", page: "General", find: "Recording indicator", fold: true },
  { control: "Check for updates", page: "About", find: "Check for updates" },
  { control: "Version", page: "About", find: "Version 1.2.3" },
  { control: "Replay onboarding", page: "About", find: "Show the welcome" },
  { control: "Footer", page: "About", find: "hookr.dev" },
  { control: "Clear all sessions", page: "Advanced", find: "Clear all sessions" },
  { control: "Capture source", page: "Recording", find: "Capture source" },
  { control: "Input device", page: "Recording", find: "Input device" },
  { control: "Buffer size", page: "Recording", find: "10 min" },
  { control: "Export format", page: "Recording", find: "WAV", fold: true },
  { control: "MP3 quality", page: "Recording", find: "64 kbps", fold: true },
  { control: "Save location", page: "Recording", find: "Save location", fold: true },
  { control: "Mic gain", page: "Recording", find: "Mic volume boost", fold: true },
  { control: "System gain", page: "Recording", find: "Computer sound volume boost", fold: true },
  { control: "Languages", page: "Transcription", find: /European languages/ },
  { control: "How your words get here", page: "Transcription", find: "How your words get here" },
  { control: "AI connections", page: "AI", find: "Connections" },
  { control: "Dictation switch", page: "Dictation", find: "Voice Dictation" },
  { control: "Activation mode", page: "Dictation", find: "Activation Mode" },
  { control: "Lower volume", page: "Dictation", find: "Lower volume while dictating" },
  { control: "Reduce volume by", page: "Dictation", find: "Reduce volume by", fold: true },
  { control: "Add dictation slot", page: "Dictation", find: "Add Slot" },
  { control: "Insights switch", page: "Live insights", find: /Surface AI commentary/ },
  { control: "Default insight", page: "Live insights", find: "Default Insight" },
  { control: "Insight type", page: "Live insights", find: "Type" },
  { control: "Insight cadence preset", page: "Live insights", find: "How often" },
  { control: "Insight threshold", page: "Live insights", find: "Threshold", fold: true },
  { control: "Insight settle", page: "Live insights", find: "Settle", fold: true },
  { control: "Insight min gap", page: "Live insights", find: "Min gap", fold: true },
  { control: "Insight max wait", page: "Live insights", find: "Max wait", fold: true },
  { control: "Add insight", page: "Live insights", find: "Add Insight" },
  { control: "Sync", page: "Sync", find: "Your notes on every device" },
  { control: "Shortcuts", page: "Shortcuts", find: "Search" },
  { control: "Diagnostics", page: "Advanced", find: "Copy debug info" },
  { control: "Logs", page: "Advanced", find: "Logs" },
  { control: "Speech details", page: "Advanced", find: "Speech details" },
];

beforeEach(() => {
  vi.clearAllMocks();
  const settings = useAppStore.getState().settings;
  const custom = buildInsight("Acronyms");
  custom.trigger = { ...custom.trigger, preset: "custom" };
  useAppStore.setState({
    settingsRequest: null,
    settings: {
      ...settings,
      audioExportFormat: "mp3",
      dictation: { ...settings.dictation, enabled: true },
      insights: { ...settings.insights, enabled: true, slots: [custom] },
    },
  });
});

afterEach(() => cleanup());

async function openPage(page: Page) {
  const nav = screen.getByRole("tablist", { name: "Settings pages" });
  await userEvent.click(within(nav).getByRole("tab", { name: page }));
}

function activePanel() {
  return screen.getByRole("tabpanel");
}

async function openFold() {
  await userEvent.click(within(activePanel()).getByRole("button", { name: "Advanced" }));
}

describe("SettingsPanel", () => {
  it.each(INVENTORY)("$control is still reachable on $page", async ({ page, find, fold }) => {
    render(<SettingsPanel />);
    await openPage(page);
    if (fold) {
      expect(within(activePanel()).queryByText(find)).not.toBeInTheDocument();
      await openFold();
    }
    expect((await within(activePanel()).findAllByText(find)).length).toBeGreaterThan(0);
  });

  it("opens each page's Advanced fold closed on every visit", async () => {
    render(<SettingsPanel />);
    await openFold();
    expect(screen.getByText("Recording indicator")).toBeInTheDocument();

    await openPage("Recording");
    await openPage("General");
    expect(screen.queryByText("Recording indicator")).not.toBeInTheDocument();
    expect(
      within(activePanel()).getByRole("button", { name: "Advanced" }),
    ).toHaveAttribute("aria-expanded", "false");
  });

  it("describes analytics with the same constants in General and About", async () => {
    render(<SettingsPanel />);
    expect(screen.getByText(ANALYTICS_SUMMARY)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "About usage analytics" }));
    expect(await screen.findByText(ANALYTICS_DEFAULT)).toBeInTheDocument();
    await userEvent.keyboard("{Escape}");

    await openPage("About");
    const leaves = screen.getByRole("region", { name: LEAVES_TITLE });
    expect(within(leaves).getByText(new RegExp(ANALYTICS_SUMMARY))).toBeInTheDocument();
    expect(within(leaves).getByText(new RegExp(ANALYTICS_DEFAULT))).toBeInTheDocument();
  });

  it("About's analytics link opens General", async () => {
    render(<SettingsPanel />);
    await openPage("About");
    await userEvent.click(screen.getByRole("button", { name: "Change in General" }));
    expect(screen.getByRole("tab", { name: "General" })).toHaveAttribute("aria-selected", "true");
  });

  it("lands the audio deep link on Recording", () => {
    useAppStore.setState({ settingsRequest: "audio" });
    render(<SettingsPanel />);
    expect(screen.getByRole("tab", { name: "Recording" })).toHaveAttribute("aria-selected", "true");
  });

  it("explains Rewind in Recording, at the length the person chose", async () => {
    render(<SettingsPanel />);
    await openPage("Recording");
    expect(screen.getByText(REWIND_DEFINITION(5))).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "10 min" }));
    expect(useAppStore.getState().settings.bufferMaxSeconds).toBe(600);
    expect(screen.getByText(REWIND_DEFINITION(10))).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "About Rewind" }));
    for (const line of [REWIND_SHEET_MIC_DOT, REWIND_SHEET_PAUSE, REWIND_SHEET_DICTATION]) {
      expect(await screen.findByText(line)).toBeInTheDocument();
    }
  });
});
