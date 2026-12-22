import { useState, useEffect, useCallback } from "react";
import { useAppStore } from "@/stores/appStore";
import { useCreateSession } from "@/hooks/useCreateSession";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import { formatShortcutDisplay, isMac } from "@/lib/utils";
import { getBinding } from "@/lib/shortcuts";
import { ArrowLeft, Search, PanelLeftClose, PanelLeftOpen, Plus, PenLine, Minus, Square, X, Loader2 } from "lucide-react";
import { SearchCommand } from "@/components/SearchCommand";
import { BackfillDropdown } from "@/components/BackfillDropdown";
import { AgentIndicator } from "@/components/AgentIndicator";
import { StatusItem } from "@/components/StatusItem";
import { getCurrentWindow } from "@tauri-apps/api/window";

export function TitleBar() {
  const sidebarCollapsed = useAppStore((s) => s.settings.sidebarCollapsed);
  const inSettings = useAppStore((s) => s.currentView === "settings");
  const navigateTo = useAppStore((s) => s.navigateTo);
  const toggleSidebar = useAppStore((s) => s.toggleSidebar);

  const createManualNote = useAppStore((s) => s.createManualNote);

  const shortcutBindings = useAppStore((s) => s.settings.shortcutBindings);
  const availableSeconds = useAppStore((s) =>
    Math.max(
      s.bufferInfo?.mic?.available_seconds ?? 0,
      s.bufferInfo?.system?.available_seconds ?? 0,
    ),
  );
  const [searchOpen, setSearchOpen] = useState(false);
  const { canCreate, creatingSession, handleNew } = useCreateSession();

  const onCreateSession = useCallback(() => handleNew(), [handleNew]);

  useEffect(() => {
    window.addEventListener("yapstack:create-session", onCreateSession);
    return () => window.removeEventListener("yapstack:create-session", onCreateSession);
  }, [onCreateSession]);

  useEffect(() => {
    const handler = () => setSearchOpen(true);
    window.addEventListener("yapstack:toggle-search", handler);
    return () => window.removeEventListener("yapstack:toggle-search", handler);
  }, []);

  return (
    <>
      <div className="flex h-[38px] shrink-0 items-center border-b px-2" data-tauri-drag-region>
        {/* Traffic light padding (macOS only) */}
        {isMac && <div className="w-[78px] shrink-0" data-tauri-drag-region />}

        {inSettings ? (
          <>
            <Button
              variant="ghost"
              size="icon-xs"
              onClick={() => navigateTo("note-list")}
              aria-label="Back"
              className="shrink-0 text-muted-foreground"
            >
              <ArrowLeft className="size-3.75" />
            </Button>
            <span className="ml-1.5 text-sm font-semibold" data-tauri-drag-region>
              Settings
            </span>
          </>
        ) : (
          <>
            {/* Sidebar toggle */}
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  variant="ghost"
                  size="icon-xs"
                  onClick={toggleSidebar}
                  className="shrink-0 text-muted-foreground"
                >
                  {sidebarCollapsed ? (
                    <PanelLeftOpen className="h-3.5 w-3.5" />
                  ) : (
                    <PanelLeftClose className="h-3.5 w-3.5" />
                  )}
                </Button>
              </TooltipTrigger>
              <TooltipContent>{sidebarCollapsed ? "Show sidebar" : "Hide sidebar"} ({formatShortcutDisplay(getBinding("toggle-sidebar", shortcutBindings))})</TooltipContent>
            </Tooltip>

            {sidebarCollapsed && (
              <>
                <div className="mx-1.5 h-4 w-px bg-border" />
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Button
                      variant="ghost"
                      size="icon-xs"
                      disabled={!canCreate}
                      onClick={() => handleNew()}
                      className="text-muted-foreground"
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
                      className="text-muted-foreground"
                    >
                      <PenLine className="h-3.5 w-3.5" />
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent>New note ({formatShortcutDisplay(getBinding("new-note", shortcutBindings))})</TooltipContent>
                </Tooltip>
              </>
            )}
          </>
        )}

        {/* Spacer */}
        <div className="flex-1" data-tauri-drag-region />

        <div className="flex items-center gap-1">
            <AgentIndicator />
            <StatusItem />

            {/* Search button */}
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  variant="ghost"
                  size="icon-xs"
                  onClick={() => setSearchOpen(true)}
                >
                  <Search className="h-3.5 w-3.5" />
                </Button>
              </TooltipTrigger>
              <TooltipContent>Search ({formatShortcutDisplay(getBinding("command-palette", shortcutBindings))})</TooltipContent>
            </Tooltip>
          </div>

          {/* Windows window controls (no native decorations) */}
          {!isMac && (
            <div className="ml-1 flex items-center">
              <button
                onClick={() => getCurrentWindow().minimize()}
                className="inline-flex h-[38px] w-[46px] items-center justify-center text-muted-foreground hover:bg-muted"
              >
                <Minus className="h-3.5 w-3.5" />
              </button>
              <button
                onClick={() => getCurrentWindow().toggleMaximize()}
                className="inline-flex h-[38px] w-[46px] items-center justify-center text-muted-foreground hover:bg-muted"
              >
                <Square className="h-3 w-3" />
              </button>
              <button
                onClick={() => getCurrentWindow().close()}
                className="inline-flex h-[38px] w-[46px] items-center justify-center text-muted-foreground hover:bg-red-500 hover:text-white"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          )}
      </div>

      <SearchCommand open={searchOpen} onOpenChange={setSearchOpen} />
    </>
  );
}
