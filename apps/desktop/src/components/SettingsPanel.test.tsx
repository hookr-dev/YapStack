import { render, screen, cleanup, within, fireEvent, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeAll, beforeEach, afterEach } from "vitest";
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
import { COREML_SWITCH_FAILED, useAppStore } from "@/stores/appStore";
import { buildInsight } from "@/lib/insights";
import { SettingsPanel, type SettingsPageId } from "./SettingsPanel";
import { SETTINGS_INDEX } from "./settings/settings-index";
import { DOWNLOAD_FAILED_TITLE } from "./settings/speech-copy";
import {
  REWIND_DEFINITION,
  REWIND_SHEET_DICTATION,
  REWIND_SHEET_MIC_DOT,
  REWIND_SHEET_PAUSE,
} from "@/lib/backfill";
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
  | "AI"
  | "Dictation"
  | "Live insights"
  | "Sync"
  | "Agents"
  | "Shortcuts"
  | "Advanced"
  | "About";

const PAGE_ID: Record<Page, SettingsPageId> = {
  General: "general",
  Recording: "recording",
  AI: "ai",
  Dictation: "dictation",
  "Live insights": "insights",
  Sync: "sync",
  Agents: "agents",
  Shortcuts: "shortcuts",
  Advanced: "advanced",
  About: "about",
};

/// Every control in the settings inventory before the regroup, and where it
/// lives now. `fold` marks rows behind a fold.
const INVENTORY: {
  control: string;
  page: Page;
  find: string | RegExp;
  fold?: boolean;
  /** The list item to open first, for a control inside an item editor. */
  item?: string;
}[] = [
  { control: "Theme: light", page: "General", find: "Light" },
  { control: "Theme: dark", page: "General", find: "Dark" },
  { control: "Theme: system", page: "General", find: "Match system" },
  { control: "Launch at login", page: "General", find: "Launch at login" },
  { control: "Analytics", page: "General", find: "Share anonymous usage analytics" },
  { control: "Check for updates", page: "About", find: "Check for updates" },
  { control: "Replay onboarding", page: "About", find: "Show the welcome" },
  { control: "Delete all sessions", page: "Advanced", find: "Delete all sessions" },
  { control: "Capture source", page: "Recording", find: "Capture source" },
  { control: "Input device", page: "Recording", find: "Input device" },
  { control: "Buffer size", page: "Recording", find: "10 min" },
  { control: "Export format", page: "Recording", find: "WAV" },
  { control: "MP3 quality", page: "Recording", find: "64 kbps" },
  { control: "Save location", page: "Recording", find: "Location" },
  { control: "Mic gain", page: "Recording", find: "Mic boost", fold: true },
  { control: "System gain", page: "Recording", find: "System audio boost", fold: true },
  { control: "AI providers", page: "AI", find: "Providers" },
  { control: "Dictation switch", page: "Dictation", find: "Voice dictation" },
  { control: "Activation mode", page: "Dictation", find: "Activation mode" },
  { control: "Lower volume", page: "Dictation", find: "Lower volume while dictating" },
  { control: "Reduce volume by", page: "Dictation", find: "Reduce volume by" },
  { control: "Add dictation slot", page: "Dictation", find: "Add slot" },
  { control: "Insights switch", page: "Live insights", find: /AI commentary on the live transcript/ },
  { control: "Default insight", page: "Live insights", find: "Default insight" },
  { control: "Insight type", page: "Live insights", find: "Type", item: "Acronyms" },
  { control: "Insight cadence preset", page: "Live insights", find: "How often", item: "Acronyms" },
  { control: "Insight threshold", page: "Live insights", find: "Threshold", item: "Acronyms" },
  { control: "Insight settle", page: "Live insights", find: "Settle", item: "Acronyms" },
  { control: "Insight min gap", page: "Live insights", find: "Min gap", item: "Acronyms" },
  { control: "Insight max wait", page: "Live insights", find: "Max wait", item: "Acronyms" },
  { control: "Add insight", page: "Live insights", find: "Add insight" },
  { control: "Sync", page: "Sync", find: "Do you already use YapStack on another device?" },
  { control: "Speech details", page: "Advanced", find: "Speech details" },
  { control: "Languages", page: "Advanced", find: /European languages/ },
  { control: "Diagnostics", page: "Advanced", find: "Copy debug info" },
  { control: "Logs", page: "Advanced", find: "Logs" },
];

beforeAll(() => {
  Element.prototype.scrollIntoView = vi.fn();
});

beforeEach(() => {
  vi.clearAllMocks();
  const settings = useAppStore.getState().settings;
  const custom = buildInsight("Acronyms");
  custom.trigger = { ...custom.trigger, preset: "custom" };
  useAppStore.setState({
    settingsRequest: null,
    engineCatalogue: [
      { kind: "Parakeet", display_name: "Parakeet", languages: ["en", "de", "fr"], supports_diarization: false },
    ],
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

async function openItem(name: string) {
  await userEvent.click(within(activePanel()).getByRole("button", { name: `Edit ${name}` }));
}

async function openFold() {
  await userEvent.click(within(activePanel()).getByRole("button", { name: "Advanced" }));
}

const CONTROL_ROLES = [
  "button",
  "switch",
  "combobox",
  "slider",
  "textbox",
  "checkbox",
  "radio",
  "spinbutton",
] as const;

function rowOf(el: Element): string | null {
  return el.closest("[data-setting-id]")?.getAttribute("data-setting-id") ?? null;
}

describe("SettingsPanel", () => {
  it.each(INVENTORY)("$control is still reachable on $page", async ({ page, find, fold, item }) => {
    render(<SettingsPanel />);
    await openPage(page);
    if (item) await openItem(item);
    if (fold) {
      expect(within(activePanel()).queryByText(find)).not.toBeInTheDocument();
      await openFold();
    }
    expect((await within(activePanel()).findAllByText(find)).length).toBeGreaterThan(0);
  });

  // Adding a control without an index row fails here, so the index can't rot.
  it.each(Object.keys(PAGE_ID) as Page[])(
    "every control on %s sits in a row the search index knows",
    async (page) => {
      render(<SettingsPanel />);
      await openPage(page);
      const pageId = PAGE_ID[page];
      const rows = SETTINGS_INDEX.filter((e) => e.page === pageId);
      // Some pages render their rows after an async load.
      await waitFor(() => {
        const mounted = rows.filter((e) =>
          activePanel().querySelector(`[data-setting-id="${e.item?.list ?? e.id}"]`),
        );
        expect(mounted.length).toBeGreaterThan(0);
      });
      for (const fold of within(activePanel()).queryAllByRole("button", { name: "Advanced" })) {
        if (fold.getAttribute("aria-expanded") === "false") await userEvent.click(fold);
      }

      // A field inside an item editor mounts once its item opens; its list must be there.
      const missing = rows
        .filter((e) => !activePanel().querySelector(`[data-setting-id="${e.item?.list ?? e.id}"]`))
        .map((e) => e.id);
      expect(missing, "index rows with nothing mounted").toEqual([]);

      const known = new Set(rows.map((e) => e.id));
      const unindexed = CONTROL_ROLES.flatMap((role) =>
        within(activePanel()).queryAllByRole(role),
      )
        .filter((el) => el.textContent !== "Advanced")
        .filter((el) => !known.has(rowOf(el) ?? ""))
        .map((el) => el.getAttribute("aria-label") ?? el.textContent ?? el.outerHTML);
      expect(unindexed, "controls outside any indexed row").toEqual([]);
    },
  );

  // The page column owns the gap between groups; a section margin would let a
  // wrapper around it change the gap again.
  it.each(Object.keys(PAGE_ID) as Page[])(
    "%s spaces its groups from the page column, not from section margins",
    async (page) => {
      render(<SettingsPanel />);
      await openPage(page);
      const body = activePanel().querySelector("h2")?.nextElementSibling;
      expect(body?.className.split(" ")).toEqual(expect.arrayContaining(["flex-col", "gap-8"]));
      const withMargin = [...activePanel().querySelectorAll("section")].filter((el) =>
        /(^|\s)-?m[tby]?-/.test(el.className),
      );
      expect(withMargin.map((el) => el.className)).toEqual([]);
    },
  );

  it("opens each page's Advanced fold closed on every visit", async () => {
    render(<SettingsPanel />);
    await openPage("Recording");
    await openFold();
    expect(screen.getByText("Mic boost")).toBeInTheDocument();

    await openPage("General");
    await openPage("Recording");
    expect(screen.queryByText("Mic boost")).not.toBeInTheDocument();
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

  it("About claims only that audio isn't sent out for transcription, since sync uploads recordings", async () => {
    render(<SettingsPanel />);
    await openPage("About");
    expect(
      screen.getByText("On this computer. Your audio isn't sent anywhere to be transcribed."),
    ).toBeInTheDocument();
  });

  it("About lists what AI apps reading the library may send on", async () => {
    render(<SettingsPanel />);
    await openPage("About");
    const leaves = screen.getByRole("region", { name: LEAVES_TITLE });
    expect(
      within(leaves).getByText(
        "Only if you let them read your library. A connected app may send what it reads to its AI provider.",
      ),
    ).toBeInTheDocument();
  });

  it("About's analytics link opens General", async () => {
    render(<SettingsPanel />);
    await openPage("About");
    await userEvent.click(screen.getByRole("button", { name: "Change in General" }));
    expect(screen.getByRole("tab", { name: "General" })).toHaveAttribute("aria-selected", "true");
  });

  it("has no Transcription page", () => {
    render(<SettingsPanel />);
    const nav = screen.getByRole("tablist", { name: "Settings pages" });
    expect(within(nav).queryByRole("tab", { name: "Transcription" })).not.toBeInTheDocument();
  });

  it("offers the speech setup Retry on Advanced", async () => {
    const autoSetup = vi.fn().mockResolvedValue(undefined);
    useAppStore.setState({ enginePhase: "error", engineError: "connection reset", autoSetup });
    render(<SettingsPanel />);
    await openPage("Advanced");
    const speech = within(activePanel()).getByRole("region", { name: "Speech details" });
    expect(within(speech).getByText(DOWNLOAD_FAILED_TITLE)).toBeInTheDocument();
    await userEvent.click(within(speech).getByRole("button", { name: "Retry" }));
    expect(autoSetup).toHaveBeenCalledWith({ retry: true });
  });

  it("offers the Neural Engine switch's Try again on Advanced", async () => {
    const retryCoreMlSwitch = vi.fn().mockResolvedValue(undefined);
    const settings = useAppStore.getState().settings;
    useAppStore.setState({
      enginePhase: "ready",
      retryCoreMlSwitch,
      settings: { ...settings, coreMlSwitchFailure: { variant: "TdtV3CoreMl", appVersion: "1.0.0" } },
    });
    render(<SettingsPanel />);
    await openPage("Advanced");
    const speech = within(activePanel()).getByRole("region", { name: "Speech details" });
    expect(within(speech).getByText(COREML_SWITCH_FAILED)).toBeInTheDocument();
    await userEvent.click(within(speech).getByRole("button", { name: "Try again" }));
    expect(retryCoreMlSwitch).toHaveBeenCalledTimes(1);
  });

  it("lands the audio deep link on Recording", () => {
    useAppStore.setState({ settingsRequest: "audio" });
    render(<SettingsPanel />);
    expect(screen.getByRole("tab", { name: "Recording" })).toHaveAttribute("aria-selected", "true");
  });

  it("explains Rewind in Recording", async () => {
    render(<SettingsPanel />);
    await openPage("Recording");
    expect(screen.getByText(REWIND_DEFINITION)).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "10 min" }));
    expect(useAppStore.getState().settings.bufferMaxSeconds).toBe(600);
    expect(screen.getByText(REWIND_DEFINITION)).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "About Rewind" }));
    for (const line of [REWIND_SHEET_MIC_DOT, REWIND_SHEET_PAUSE, REWIND_SHEET_DICTATION]) {
      expect(await screen.findByText(line)).toBeInTheDocument();
    }
  });
});

describe("settings search", () => {
  const search = () => screen.getByRole("combobox", { name: "Search settings" });
  const results = () =>
    within(screen.getByRole("listbox", { name: "Matching settings" }))
      .getAllByRole("option")
      .map((o) => o.firstChild?.textContent);
  const row = (id: string) => activePanel().querySelector(`[data-setting-id="${id}"]`);

  it("lands languages on the Languages row in Speech details", async () => {
    render(<SettingsPanel />);
    await userEvent.type(search(), "languages");
    expect(results()[0]).toBe("Languages");

    await userEvent.keyboard("{Enter}");
    expect(screen.getByRole("tab", { name: "Advanced" })).toHaveAttribute("aria-selected", "true");
    expect(row("languages")).toHaveAttribute("data-setting-revealed");
    expect(row("languages")).toHaveTextContent("3 European languages, detected automatically.");
  });

  it.each(["transcription", "parakeet", "model download"])(
    "lands %s on Speech details in Advanced",
    async (query) => {
      render(<SettingsPanel />);
      await userEvent.type(search(), query);
      expect(results()[0]).toBe("Speech details");

      await userEvent.keyboard("{Enter}");
      expect(screen.getByRole("tab", { name: "Advanced" })).toHaveAttribute("aria-selected", "true");
      expect(row("speech-details")).toHaveAttribute("data-setting-revealed");
      expect(search()).toHaveValue("");
    },
  );

  it("opens the Recording fold and focuses the row for mic gain", async () => {
    render(<SettingsPanel />);
    await userEvent.type(search(), "mic gain");
    await userEvent.click(screen.getByRole("option", { name: /Mic boost/ }));

    expect(screen.getByRole("tab", { name: "Recording" })).toHaveAttribute("aria-selected", "true");
    expect(within(activePanel()).getByRole("button", { name: "Advanced" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    expect(row("mic-boost")).toHaveAttribute("data-setting-revealed");
    expect(row("mic-boost")).toContainElement(document.activeElement as HTMLElement);
  });

  it("opens the fold only for that visit", async () => {
    render(<SettingsPanel />);
    await userEvent.type(search(), "system audio boost{Enter}");
    expect(row("system-boost")).toBeInTheDocument();

    await openPage("General");
    await openPage("Recording");
    expect(row("system-boost")).not.toBeInTheDocument();
  });

  it("opens the default insight and lands on How often for a cadence word", async () => {
    render(<SettingsPanel />);
    await userEvent.type(search(), "threshold");
    await userEvent.click(screen.getByRole("option", { name: /How often an insight updates/ }));

    expect(screen.getByRole("tab", { name: "Live insights" })).toHaveAttribute("aria-selected", "true");
    expect(within(activePanel()).getByRole("button", { name: "Edit Acronyms" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    const field = activePanel().querySelector('[data-item-field="cadence"]');
    expect(field).toHaveAttribute("data-setting-revealed");
    expect(document.activeElement).toBe(within(field as HTMLElement).getByRole("combobox"));
  });

  it("opens the first slot and lands on its output for “clipboard”", async () => {
    render(<SettingsPanel />);
    await userEvent.type(search(), "clipboard");
    await userEvent.click(screen.getByRole("option", { name: /Dictation slot output/ }));

    expect(screen.getByRole("tab", { name: "Dictation" })).toHaveAttribute("aria-selected", "true");
    const field = activePanel().querySelector('[data-item-field="output"]');
    expect(field).toHaveAttribute("data-setting-revealed");
    expect(document.activeElement).toBe(within(field as HTMLElement).getByRole("combobox"));
  });

  it("moves through results with the arrow keys", async () => {
    render(<SettingsPanel />);
    await userEvent.type(search(), "gain");
    expect(results()).toEqual(["Mic boost", "System audio boost"]);

    await userEvent.keyboard("{ArrowDown}{Enter}");
    expect(row("system-boost")).toHaveAttribute("data-setting-revealed");
  });

  it("focuses the search field with the find shortcut", () => {
    render(<SettingsPanel />);
    fireEvent.keyDown(window, { key: "f", metaKey: true, ctrlKey: true });
    expect(search()).toHaveFocus();
  });

  it("Escape clears the query and brings back the pages", async () => {
    render(<SettingsPanel />);
    await userEvent.type(search(), "zzz");
    expect(screen.getByText("No matching settings")).toBeInTheDocument();
    expect(screen.queryByRole("tablist", { name: "Settings pages" })).not.toBeInTheDocument();

    await userEvent.keyboard("{Escape}");
    expect(search()).toHaveValue("");
    expect(screen.getByRole("tablist", { name: "Settings pages" })).toBeInTheDocument();
  });
});

describe("SettingsPanel landing on a row", () => {
  afterEach(() => vi.restoreAllMocks());

  it.each([
    ["starts at the top of a row taller than the page", 2000, "start"],
    ["centres a row that fits", 200, "center"],
  ])("%s", async (_name, rowHeight, block) => {
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(rowHeight);
    vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(900);
    const scroll = vi.spyOn(Element.prototype, "scrollIntoView");
    useAppStore.setState({ settingsRequest: "agent-activity" });
    render(<SettingsPanel />);
    await waitFor(() => expect(scroll).toHaveBeenCalledWith({ block }));
  });
});
