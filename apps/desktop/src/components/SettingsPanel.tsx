import { useEffect, useRef, useState, type ComponentType } from "react";
import { useAppStore, type SettingsRequest } from "@/stores/appStore";
import { ScrollArea } from "@/components/ui/scroll-area";
import * as TabsPrimitive from "@radix-ui/react-tabs";
import { Tabs, TabsContent } from "@/components/ui/tabs";
import { Separator } from "@/components/ui/separator";
import { SidebarHeader, SidebarSectionLabel } from "@/components/SidebarParts";
import { sidebarRowClass } from "@/components/sidebar-row";
import { cn } from "@/lib/utils";
import {
  Bot,
  Info,
  Keyboard,
  Lightbulb,
  Mic,
  RefreshCw,
  Settings2,
  Sparkles,
  TextCursorInput,
  Wrench,
  type LucideIcon,
} from "lucide-react";
import { GeneralTab } from "@/components/settings/GeneralTab";
import { RecordingTab } from "@/components/settings/RecordingTab";
import { ShortcutsTab } from "@/components/settings/ShortcutsTab";
import { AITab } from "@/components/settings/AITab";
import { DictationTab } from "@/components/settings/DictationTab";
import { InsightsTab } from "@/components/settings/InsightsTab";
import { SyncTab } from "@/components/sync/SyncTab";
import { AgentsTab } from "@/components/settings/AgentsTab";
import { AdvancedTab } from "@/components/settings/AdvancedTab";
import { AboutTab } from "@/components/settings/AboutTab";
import { OpenAdvancedFolds } from "@/components/settings/open-advanced-folds";
import { RevealItemList } from "@/components/settings/reveal-item-list";
import { SettingsSearch } from "@/components/settings/SettingsSearch";
import { SETTINGS_INDEX, type SettingEntry } from "@/components/settings/settings-index";

export type SettingsPageId =
  | "general"
  | "recording"
  | "ai"
  | "dictation"
  | "insights"
  | "sync"
  | "agents"
  | "shortcuts"
  | "advanced"
  | "about";

interface SettingsPage {
  id: SettingsPageId;
  label: string;
  icon: LucideIcon;
  Body: ComponentType<{ openPage: (page: SettingsPageId) => void }>;
}

/// The everyday pages, then the maintenance pages in the nav's footer, where
/// the app sidebar keeps its Settings row.
const EVERYDAY_PAGES: SettingsPage[] = [
  { id: "general", label: "General", icon: Settings2, Body: GeneralTab },
  { id: "recording", label: "Recording", icon: Mic, Body: RecordingTab },
  { id: "ai", label: "AI", icon: Sparkles, Body: AITab },
  { id: "dictation", label: "Dictation", icon: TextCursorInput, Body: DictationTab },
  { id: "insights", label: "Live insights", icon: Lightbulb, Body: InsightsTab },
  { id: "sync", label: "Sync", icon: RefreshCw, Body: SyncTab },
  { id: "agents", label: "Agents", icon: Bot, Body: AgentsTab },
  { id: "shortcuts", label: "Shortcuts", icon: Keyboard, Body: ShortcutsTab },
];

const MAINTENANCE_PAGES: SettingsPage[] = [
  { id: "advanced", label: "Advanced", icon: Wrench, Body: AdvancedTab },
  {
    id: "about",
    label: "About",
    icon: Info,
    Body: ({ openPage }) => <AboutTab onOpenGeneral={() => openPage("general")} />,
  },
];

const ALL_PAGES = [...EVERYDAY_PAGES, ...MAINTENANCE_PAGES];
const PAGE_LABEL = Object.fromEntries(ALL_PAGES.map((p) => [p.id, p.label])) as Record<
  SettingsPageId,
  string
>;
const pageLabel = (entry: SettingEntry) => PAGE_LABEL[entry.page];

/// How long a revealed row keeps its highlight before it fades.
const REVEAL_HOLD_MS = 1600;
/// A button that destroys something opts out, so a stray Enter can't press it.
const FOCUSABLE = 'button:not([data-skip-reveal-focus]), input, textarea, [role="switch"], [role="combobox"], [role="slider"]';

/// The page each deep link lands on.
const REQUEST_PAGE: Record<NonNullable<SettingsRequest>, SettingsPageId> = {
  ai: "ai",
  about: "about",
  sync: "sync",
  "sync-setup": "sync",
  audio: "recording",
  diagnostics: "advanced",
  "agent-activity": "agents",
};

/// Requests that also scroll to a row of their page.
const REQUEST_ENTRY: Partial<Record<NonNullable<SettingsRequest>, SettingEntry>> = {
  "agent-activity": SETTINGS_INDEX.find((entry) => entry.id === "agent-activity"),
};

/// Requests the target page consumes once it has mounted (SyncTab opens its
/// wizard). The panel consumes the rest.
const PAGE_CONSUMES: ReadonlySet<SettingsRequest> = new Set(["sync-setup"]);

export function SettingsPanel() {
  const settingsRequest = useAppStore((s) => s.settingsRequest);
  const setSettingsRequest = useAppStore((s) => s.setSettingsRequest);
  const [page, setPage] = useState<SettingsPageId>(
    settingsRequest ? REQUEST_PAGE[settingsRequest] : "general",
  );

  const [query, setQuery] = useState("");
  // The row a search result points at, until it has been scrolled to.
  const [reveal, setReveal] = useState<SettingEntry | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);

  const pick = (entry: SettingEntry) => {
    setQuery("");
    setPage(entry.page);
    setReveal(entry);
  };

  const openPage = (next: SettingsPageId) => {
    setReveal(null);
    setPage(next);
  };

  useEffect(() => {
    const root = rootRef.current;
    if (!reveal || !root) return;
    const selector = reveal.item
      ? `[data-setting-id="${reveal.item.list}"] [data-item-field="${reveal.item.field}"]`
      : `[data-setting-id="${reveal.id}"]`;
    const land = (row: HTMLElement) => {
      // Centring a row taller than the page would hide its heading.
      const fits = row.offsetHeight <= root.clientHeight;
      row.scrollIntoView({ block: fits ? "center" : "start" });
      row.querySelector<HTMLElement>(FOCUSABLE)?.focus({ preventScroll: true });
      row.setAttribute("data-setting-revealed", "");
      setTimeout(() => row.removeAttribute("data-setting-revealed"), REVEAL_HOLD_MS);
      setReveal(null);
    };
    // A list with no items has no field to land on; land on the list.
    const find = () => {
      const field = root.querySelector<HTMLElement>(selector);
      if (field || !reveal.item) return field;
      const list = root.querySelector<HTMLElement>(`[data-setting-id="${reveal.item.list}"]`);
      return list && !list.querySelector("[data-item-id]") ? list : null;
    };
    const row = find();
    if (row) {
      land(row);
      return;
    }
    // Some pages render their rows only once their data has loaded.
    const observer = new MutationObserver(() => {
      const late = find();
      if (!late) return;
      observer.disconnect();
      land(late);
    });
    observer.observe(root, { childList: true, subtree: true });
    return () => observer.disconnect();
  }, [reveal]);

  // Also follows a request that arrives while the panel is already open.
  useEffect(() => {
    if (!settingsRequest) return;
    setPage(REQUEST_PAGE[settingsRequest]);
    setReveal(REQUEST_ENTRY[settingsRequest] ?? null);
    if (!PAGE_CONSUMES.has(settingsRequest)) setSettingsRequest(null);
  }, [settingsRequest, setSettingsRequest]);

  return (
    <div ref={rootRef} className="flex min-h-0 flex-1 text-sm">
      <Tabs
        value={page}
        onValueChange={(v) => openPage(v as SettingsPageId)}
        orientation="vertical"
        className="flex min-h-0 flex-1 gap-0"
      >
        <div className="flex w-56 shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground">
          <SidebarHeader />
          <div className={cn("flex min-h-0 flex-col px-2 pt-2", query && "flex-1")}>
            <SettingsSearch
              query={query}
              onQueryChange={setQuery}
              onPick={pick}
              pageLabel={pageLabel}
            />
          </div>
          <div hidden={query !== ""} className="flex min-h-0 flex-1 flex-col">
            <Separator className="my-1.5" />
            <div className="py-1 pr-2 pl-4">
              <SidebarSectionLabel>Settings</SidebarSectionLabel>
            </div>
            {/* One tab list for both runs, so the arrow keys walk every page. */}
            <TabsPrimitive.List aria-label="Settings pages" className="flex min-h-0 flex-1 flex-col">
              <ScrollArea className="min-h-0 flex-1 px-2">
                <NavRows pages={EVERYDAY_PAGES} current={page} />
              </ScrollArea>
              <div className="border-t border-sidebar-border px-2 py-2">
                <NavRows pages={MAINTENANCE_PAGES} current={page} />
              </div>
            </TabsPrimitive.List>
          </div>
        </div>

        <OpenAdvancedFolds.Provider value={reveal?.inAdvanced ?? false}>
          <RevealItemList.Provider value={reveal?.item?.list ?? null}>
            {ALL_PAGES.map(({ id, label, icon: Icon, Body }) => (
              <TabsContent key={id} value={id} className="flex min-h-0 min-w-0 flex-col">
                <ScrollArea className="min-h-0 flex-1">
                  <div className="mx-auto w-full max-w-170 px-6 pt-6 pb-12">
                    <h2 className="mb-8 flex items-center gap-2 px-1 text-base font-semibold">
                      <Icon className="size-4 text-muted-foreground" aria-hidden />
                      {label}
                    </h2>
                    {/* The page owns the gap between its groups, so a wrapper
                        around a section can't change it. */}
                    <div className="flex flex-col gap-8">
                      <Body openPage={openPage} />
                    </div>
                  </div>
                </ScrollArea>
              </TabsContent>
            ))}
          </RevealItemList.Provider>
        </OpenAdvancedFolds.Provider>
      </Tabs>
    </div>
  );
}

/// The selected row's fill already marks keyboard focus as the arrow keys
/// move it, so only an unselected row draws the focus ring.
function NavRows({ pages, current }: { pages: SettingsPage[]; current: SettingsPageId }) {
  return (
    <div className="flex flex-col gap-0.5">
      {pages.map(({ id, label, icon: Icon }) => (
        <TabsPrimitive.Trigger
          key={id}
          value={id}
          className={sidebarRowClass(id === current, id === current && "focus-visible:ring-0")}
        >
          <Icon aria-hidden />
          {label}
        </TabsPrimitive.Trigger>
      ))}
    </div>
  );
}
