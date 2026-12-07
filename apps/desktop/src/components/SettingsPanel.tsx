import { useEffect, useState } from "react";
import { useAppStore, type SettingsRequest } from "@/stores/appStore";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { ArrowLeft } from "lucide-react";
import { GeneralTab } from "@/components/settings/GeneralTab";
import { AudioTab } from "@/components/settings/AudioTab";
import { TranscriptionTab } from "@/components/settings/TranscriptionTab";
import { ShortcutsTab } from "@/components/settings/ShortcutsTab";
import { AITab } from "@/components/settings/AITab";
import { DictationTab } from "@/components/settings/DictationTab";
import { InsightsTab } from "@/components/settings/InsightsTab";
import { SyncTab } from "@/components/sync/SyncTab";
import { AdvancedTab } from "@/components/settings/AdvancedTab";

/// The tab each deep link lands on.
const REQUEST_TAB: Record<NonNullable<SettingsRequest>, string> = {
  ai: "ai",
  "ai-add-connection": "ai",
  sync: "sync",
  "sync-setup": "sync",
  audio: "audio",
  diagnostics: "advanced",
};

/// Requests the target tab consumes once it has mounted (AITab opens its
/// editor, SyncTab its wizard). The panel consumes the rest.
const TAB_CONSUMES: ReadonlySet<SettingsRequest> = new Set([
  "ai-add-connection",
  "sync-setup",
]);

export function SettingsPanel() {
  const navigateTo = useAppStore((s) => s.navigateTo);
  const settingsRequest = useAppStore((s) => s.settingsRequest);
  const setSettingsRequest = useAppStore((s) => s.setSettingsRequest);
  const [tab, setTab] = useState(
    settingsRequest ? REQUEST_TAB[settingsRequest] : "general",
  );

  // Also follows a request that arrives while the panel is already open.
  useEffect(() => {
    if (!settingsRequest) return;
    setTab(REQUEST_TAB[settingsRequest]);
    if (!TAB_CONSUMES.has(settingsRequest)) setSettingsRequest(null);
  }, [settingsRequest, setSettingsRequest]);

  return (
    <div className="flex flex-1 flex-col min-h-0">
      {/* Header */}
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

      {/* Tabs */}
      <Tabs
        value={tab}
        onValueChange={setTab}
        className="flex flex-1 flex-col min-h-0"
      >
        <TabsList variant="line" className="px-4 pt-1 w-full">
          <TabsTrigger value="general">General</TabsTrigger>
          <TabsTrigger value="audio">Audio</TabsTrigger>
          <TabsTrigger value="transcription">Transcription</TabsTrigger>
          <TabsTrigger value="ai">AI</TabsTrigger>
          <TabsTrigger value="dictation">Dictation</TabsTrigger>
          <TabsTrigger value="insights">Insights</TabsTrigger>
          <TabsTrigger value="sync">Sync</TabsTrigger>
          <TabsTrigger value="shortcuts">Shortcuts</TabsTrigger>
          <TabsTrigger value="advanced">Advanced</TabsTrigger>
        </TabsList>

        <TabsContent value="general" className="flex-1 min-h-0">
          <ScrollArea className="h-full">
            <div className="space-y-5 p-4">
              <GeneralTab />
            </div>
          </ScrollArea>
        </TabsContent>

        <TabsContent value="audio" className="flex-1 min-h-0">
          <ScrollArea className="h-full">
            <div className="space-y-5 p-4">
              <AudioTab />
            </div>
          </ScrollArea>
        </TabsContent>

        <TabsContent value="transcription" className="flex-1 min-h-0">
          <ScrollArea className="h-full">
            <div className="space-y-5 p-4">
              <TranscriptionTab />
            </div>
          </ScrollArea>
        </TabsContent>

        <TabsContent value="ai" className="flex-1 min-h-0">
          <ScrollArea className="h-full">
            <div className="space-y-5 p-4">
              <AITab />
            </div>
          </ScrollArea>
        </TabsContent>

        <TabsContent value="dictation" className="flex-1 min-h-0">
          <ScrollArea className="h-full">
            <div className="space-y-5 p-4">
              <DictationTab />
            </div>
          </ScrollArea>
        </TabsContent>

        <TabsContent value="insights" className="flex-1 min-h-0">
          <ScrollArea className="h-full">
            <div className="space-y-5 p-4">
              <InsightsTab />
            </div>
          </ScrollArea>
        </TabsContent>

        <TabsContent value="sync" className="flex-1 min-h-0">
          <ScrollArea className="h-full">
            <div className="space-y-5 p-4">
              <SyncTab />
            </div>
          </ScrollArea>
        </TabsContent>

        <TabsContent value="shortcuts" className="flex-1 min-h-0">
          <ScrollArea className="h-full">
            <ShortcutsTab />
          </ScrollArea>
        </TabsContent>

        <TabsContent value="advanced" className="flex-1 min-h-0">
          <ScrollArea className="h-full">
            <div className="p-4">
              <AdvancedTab />
            </div>
          </ScrollArea>
        </TabsContent>
      </Tabs>
    </div>
  );
}
