import { useState, useEffect, useMemo } from "react";
import { useAppStore } from "@/stores/appStore";
import { SortableContext, verticalListSortingStrategy } from "@dnd-kit/sortable";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Button } from "@/components/ui/button";
import { Separator } from "@/components/ui/separator";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import {
  ChartNoAxesColumn,
  Plus,
  Settings,
  Pin,
  FolderPlus,
  Inbox,
  PenLine,
  ChevronRight,
  Loader2,
} from "lucide-react";
import { useCreateSession } from "@/hooks/useCreateSession";
import { RecordingBeacon } from "@/components/RecordingBeacon";
import { FolderItem } from "@/components/FolderItem";
import { FolderDialog } from "@/components/FolderDialog";
import type { FolderDialogData } from "@/components/FolderDialog";
import { DictationTrayItem } from "@/components/DictationTrayItem";
import { formatShortcutDisplay } from "@/lib/utils";
import { getBinding } from "@/lib/shortcuts";
import { SidebarHeader, SidebarSectionLabel } from "@/components/SidebarParts";
import { sidebarRowClass } from "@/components/sidebar-row";
import { BackfillDropdown } from "@/components/BackfillDropdown";
import { UpdateBanner } from "@/components/UpdateBanner";
import { SyncStatusGlyph } from "@/components/SyncStatusGlyph";
import { FinishSetupEntry } from "@/components/welcome/FinishSetupEntry";

export function AppSidebar() {
  const navigateTo = useAppStore((s) => s.navigateTo);
  const folderTree = useAppStore((s) => s.folderTree);
  const listFilter = useAppStore((s) => s.listFilter);
  const setListFilter = useAppStore((s) => s.setListFilter);
  const createFolder = useAppStore((s) => s.createFolder);
  const createManualNote = useAppStore((s) => s.createManualNote);
  const availableSeconds = useAppStore((s) =>
    Math.max(
      s.bufferInfo?.mic?.available_seconds ?? 0,
      s.bufferInfo?.system?.available_seconds ?? 0,
    ),
  );
  const shortcutBindings = useAppStore((s) => s.settings.shortcutBindings);
  const dictationEnabled = useAppStore((s) => s.settings.dictation.enabled);
  const dictationHistory = useAppStore((s) => s.dictationHistory);
  const { canCreate, creatingSession, handleNew } = useCreateSession();

  const dictationOpen = useAppStore((s) => s.settings.recentDictationsOpen);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const recentDictations = useMemo(() => dictationHistory.slice(0, 5), [dictationHistory]);

  const [newFolderOpen, setNewFolderOpen] = useState(false);

  useEffect(() => {
    const handler = () => setNewFolderOpen(true);
    window.addEventListener("yapstack:open-new-folder-dialog", handler);
    return () => window.removeEventListener("yapstack:open-new-folder-dialog", handler);
  }, []);

  const handleCreateFolder = (data: FolderDialogData) => {
    createFolder(data.name, null, data.icon, data.color, data.description);
  };

  return (
    <div className="flex h-full flex-col bg-sidebar text-sidebar-foreground">
      <SidebarHeader>
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              variant="ghost"
              size="icon-xs"
              disabled={!canCreate}
              onClick={() => handleNew()}
            >
              {creatingSession ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Plus className="h-3.5 w-3.5" />
              )}
            </Button>
          </TooltipTrigger>
          <TooltipContent>
            {creatingSession ? "Starting session…" : "Record"}
          </TooltipContent>
        </Tooltip>
        <BackfillDropdown
          availableSeconds={availableSeconds}
          canCreate={canCreate}
          onBackfill={handleNew}
        />
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              variant="ghost"
              size="icon-xs"
              onClick={() => createManualNote()}
            >
              <PenLine className="h-3.5 w-3.5" />
            </Button>
          </TooltipTrigger>
          <TooltipContent>New note ({formatShortcutDisplay(getBinding("new-note", shortcutBindings))})</TooltipContent>
        </Tooltip>
      </SidebarHeader>

      {/* Navigation */}
      <div className="px-2 pt-2 space-y-1.5">
        <RecordingBeacon />
        <div className="space-y-0.5">
        <button
          className={sidebarRowClass(listFilter.type === "all")}
          onClick={() => {
            setListFilter({ type: "all" });
            navigateTo("note-list");
          }}
        >
          <Inbox className="h-3.5 w-3.5 shrink-0" />
          All Sessions
        </button>
        <button
          className={sidebarRowClass(listFilter.type === "pinned")}
          onClick={() => {
            setListFilter({ type: "pinned" });
            navigateTo("note-list");
          }}
        >
          <Pin className="h-3.5 w-3.5 shrink-0" />
          Pinned
        </button>
        <button
          className={sidebarRowClass(listFilter.type === "stats")}
          onClick={() => {
            setListFilter({ type: "stats" });
            navigateTo("note-list");
          }}
        >
          <ChartNoAxesColumn className="h-3.5 w-3.5 shrink-0" />
          Stats
        </button>
        </div>
      </div>

      <Separator className="my-1.5" />

      {/* Folders */}
      <div className="flex items-center justify-between pl-4 pr-2 py-1">
        <SidebarSectionLabel>Folders</SidebarSectionLabel>
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              variant="ghost"
              size="icon-xs"
              onClick={() => setNewFolderOpen(true)}
            >
              <FolderPlus className="h-3.5 w-3.5" />
            </Button>
          </TooltipTrigger>
          <TooltipContent>New folder</TooltipContent>
        </Tooltip>
      </div>

      <ScrollArea className="min-h-0 flex-1 px-2">
        <div className="space-y-0.5">
          <SortableContext items={folderTree.map(n => `folder-${n.folder.id}`)} strategy={verticalListSortingStrategy}>
            {folderTree.map((node) => (
              <FolderItem key={node.folder.id} folder={node.folder} childNodes={node.children} depth={0} />
            ))}
          </SortableContext>
          {folderTree.length === 0 && (
            <p className="px-2 py-2 text-center text-[11px] text-muted-foreground">
              No folders
            </p>
          )}
        </div>
      </ScrollArea>

      {/* Dictation tray */}
      {dictationEnabled && recentDictations.length > 0 && (
        <>
          <Separator className="mt-1.5" />
          <Collapsible
            open={dictationOpen}
            onOpenChange={(open) => updateSettings({ recentDictationsOpen: open })}
          >
            <div className="flex items-center justify-between px-4 py-1.5">
              <CollapsibleTrigger className="group flex items-center gap-1 rounded-sm text-2xs font-medium uppercase text-muted-foreground outline-none transition-colors hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50">
                Dictation
                <ChevronRight
                  className="size-3 transition-transform duration-(--duration-state) ease-(--ease-state) group-data-[state=open]:rotate-90"
                  aria-hidden
                />
              </CollapsibleTrigger>
              <Button
                variant="inline"
                size="inline"
                onClick={() => {
                  setListFilter({ type: "dictation" });
                  navigateTo("note-list");
                }}
              >
                View all &rarr;
              </Button>
            </div>
            {/* Room for the first row's focus ring inside the content's clip. */}
            <CollapsibleContent className="-mt-0.75">
              <div className="space-y-0.5 px-2 pt-0.75 pb-1">
                {recentDictations.map((entry) => (
                  <DictationTrayItem key={entry.id} entry={entry} />
                ))}
              </div>
            </CollapsibleContent>
          </Collapsible>
        </>
      )}

      {/* Footer */}
      <div className="border-t border-sidebar-border px-2 py-2">
        <UpdateBanner />
        <FinishSetupEntry />
        <div className="flex items-center gap-1">
          <button
            className={sidebarRowClass(false, "flex-1")}
            onClick={() => navigateTo("settings")}
            aria-label="Settings"
          >
            <Settings className="h-3.5 w-3.5 shrink-0" />
            Settings
          </button>
          <SyncStatusGlyph />
        </div>
      </div>

      {/* New folder dialog */}
      <FolderDialog
        open={newFolderOpen}
        onOpenChange={setNewFolderOpen}
        mode="create"
        onSubmit={handleCreateFolder}
      />
    </div>
  );
}
