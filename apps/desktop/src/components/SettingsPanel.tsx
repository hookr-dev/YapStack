import { useEffect, useState, type ComponentType } from "react";
import { useAppStore, type SettingsRequest } from "@/stores/appStore";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import {
  ArrowLeft,
  AudioLines,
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
import { TranscriptionTab } from "@/components/settings/TranscriptionTab";
import { ShortcutsTab } from "@/components/settings/ShortcutsTab";
import { AITab } from "@/components/settings/AITab";
import { DictationTab } from "@/components/settings/DictationTab";
import { InsightsTab } from "@/components/settings/InsightsTab";
import { SyncTab } from "@/components/sync/SyncTab";
import { AgentsTab } from "@/components/settings/AgentsTab";
import { AdvancedTab } from "@/components/settings/AdvancedTab";
import { AboutTab } from "@/components/settings/AboutTab";

export type SettingsPageId =
  | "general"
  | "recording"
  | "transcription"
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

/// The everyday pages, then the maintenance pages pinned to the bottom of the
/// nav. The groups have no headings; whitespace separates them.
const EVERYDAY_PAGES: SettingsPage[] = [
  { id: "general", label: "General", icon: Settings2, Body: GeneralTab },
  { id: "recording", label: "Recording", icon: Mic, Body: RecordingTab },
  { id: "transcription", label: "Transcription", icon: AudioLines, Body: TranscriptionTab },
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

/// The page each deep link lands on.
const REQUEST_PAGE: Record<NonNullable<SettingsRequest>, SettingsPageId> = {
  "ai-add-connection": "ai",
  sync: "sync",
  "sync-setup": "sync",
  audio: "recording",
  diagnostics: "advanced",
};

/// Requests the target page consumes once it has mounted (AITab opens its
/// editor, SyncTab its wizard). The panel consumes the rest.
const PAGE_CONSUMES: ReadonlySet<SettingsRequest> = new Set([
  "ai-add-connection",
  "sync-setup",
]);

export function SettingsPanel() {
  const navigateTo = useAppStore((s) => s.navigateTo);
  const settingsRequest = useAppStore((s) => s.settingsRequest);
  const setSettingsRequest = useAppStore((s) => s.setSettingsRequest);
  const [page, setPage] = useState<SettingsPageId>(
    settingsRequest ? REQUEST_PAGE[settingsRequest] : "general",
  );

  // Also follows a request that arrives while the panel is already open.
  useEffect(() => {
    if (!settingsRequest) return;
    setPage(REQUEST_PAGE[settingsRequest]);
    if (!PAGE_CONSUMES.has(settingsRequest)) setSettingsRequest(null);
  }, [settingsRequest, setSettingsRequest]);

  return (
    <div className="flex flex-1 flex-col min-h-0">
      <div className="flex items-center gap-2 border-b px-4 py-2">
        <button
          className="rounded p-1 text-muted-foreground hover:bg-muted"
          onClick={() => navigateTo("note-list")}
          aria-label="Back to notes"
        >
          <ArrowLeft className="h-4 w-4" />
        </button>
        <span className="text-sm font-bold">Settings</span>
      </div>

      <Tabs
        value={page}
        onValueChange={(v) => setPage(v as SettingsPageId)}
        orientation="vertical"
        className="flex flex-1 min-h-0 gap-0"
      >
        <TabsList
          aria-label="Settings pages"
          className="h-full! w-44 shrink-0 items-stretch justify-start gap-0.5 rounded-none border-r bg-transparent p-2"
        >
          {EVERYDAY_PAGES.map((p) => (
            <NavItem key={p.id} page={p} />
          ))}
          <div className="mt-auto pt-4" aria-hidden />
          {MAINTENANCE_PAGES.map((p) => (
            <NavItem key={p.id} page={p} />
          ))}
        </TabsList>

        {ALL_PAGES.map(({ id, Body }) => (
          <TabsContent key={id} value={id} className="min-w-0 min-h-0">
            <ScrollArea className="h-full">
              <div className="max-w-3xl space-y-5 p-4">
                <Body openPage={setPage} />
              </div>
            </ScrollArea>
          </TabsContent>
        ))}
      </Tabs>
    </div>
  );
}

function NavItem({ page }: { page: SettingsPage }) {
  const Icon = page.icon;
  return (
    <TabsTrigger
      value={page.id}
      className="h-8 flex-none gap-2 px-2 text-xs font-normal data-[state=active]:bg-muted data-[state=active]:font-medium dark:data-[state=active]:border-transparent dark:data-[state=active]:bg-muted data-[state=active]:[&_svg]:text-foreground"
    >
      <Icon className="size-3.5 text-muted-foreground" aria-hidden />
      {page.label}
    </TabsTrigger>
  );
}
