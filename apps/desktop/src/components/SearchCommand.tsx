import { useState, useEffect, useCallback, useMemo, type ReactNode } from "react";
import { useAppStore } from "@/stores/appStore";
import {
  CommandDialog,
  CommandInput,
  CommandList,
  CommandEmpty,
  CommandGroup,
  CommandItem,
  CommandSeparator,
  CommandShortcut,
  CommandFooter,
  CommandLoading,
} from "@/components/ui/command";
import { hasSessionStats, searchLibrary, searchFolders } from "@/lib/db";
import type { LibraryHit, LibraryResults, SearchKind, SnippetPart } from "@/lib/types";
import { trackSearchUsed } from "@/lib/analytics";
import { formatShortcutDisplay } from "@/lib/utils";
import { getBinding } from "@/lib/shortcuts";
import {
  ChartNoAxesColumn,
  Mic,
  PenLine,
  FileText,
  Inbox,
  Pin,
  Folder,
  Settings,
  Plus,
  FolderPlus,
  Search,
  ArrowUp,
  ArrowDown,
  CornerDownLeft,
} from "lucide-react";
import { ICON_MAP } from "@/lib/folder-constants";

function TypeBadge({ type }: { type: SearchKind | "folder" }) {
  const styles: Record<SearchKind | "folder", string> = {
    title: "bg-category-1/15 text-category-1",
    note: "bg-category-2/15 text-category-2",
    transcript: "bg-category-3/15 text-category-3",
    folder: "bg-muted text-muted-foreground",
    dictation: "bg-category-4/15 text-category-4",
  };
  const labels: Record<SearchKind | "folder", string> = {
    title: "Session",
    note: "Note",
    transcript: "Transcript",
    folder: "Folder",
    dictation: "Dictation",
  };
  return (
    <span className={`ml-auto shrink-0 rounded-full px-2 py-0.5 text-2xs font-medium ${styles[type]}`}>
      {labels[type]}
    </span>
  );
}

function FooterKey({ children }: { children: ReactNode }) {
  return (
    <kbd className="inline-flex h-5 min-w-5 items-center justify-center rounded border border-border/50 bg-muted/50 px-1 text-2xs font-medium keybind-display">
      {children}
    </kbd>
  );
}

function Snippet({ parts }: { parts: SnippetPart[] }) {
  return (
    <span className="text-xs text-muted-foreground truncate">
      {parts.map((part, i) =>
        part.matched ? (
          <mark key={i} className="command-highlight">
            {part.text}
          </mark>
        ) : (
          part.text
        ),
      )}
    </span>
  );
}

const HIT_ICONS = { title: FileText, note: PenLine, transcript: Mic, dictation: Mic };

function hitKey(hit: LibraryHit): string {
  return `${hit.kind}-${hit.dictationId ?? hit.sessionId}`;
}

function HitItem({ hit, onSelect }: { hit: LibraryHit; onSelect: () => void }) {
  const Icon = HIT_ICONS[hit.kind];
  return (
    <CommandItem value={hitKey(hit)} onSelect={onSelect}>
      <Icon className="shrink-0 text-muted-foreground" />
      <div className="flex flex-col gap-0.5 min-w-0">
        <span className="text-sm font-medium truncate">
          {hit.kind === "dictation" ? hit.slotName : hit.title || "Untitled"}
        </span>
        {hit.kind !== "title" && <Snippet parts={hit.snippet} />}
      </div>
      <TypeBadge type={hit.kind} />
    </CommandItem>
  );
}

const NO_RESULTS: LibraryResults = { hits: [], allWordsFirst: true };

export function SearchCommand({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const openSession = useAppStore((s) => s.openSession);
  const navigateTo = useAppStore((s) => s.navigateTo);
  const setListFilter = useAppStore((s) => s.setListFilter);
  const setSessionStatsFor = useAppStore((s) => s.setSessionStatsFor);
  const folders = useAppStore((s) => s.folders);
  const sessions = useAppStore((s) => s.sessions);
  const createManualNote = useAppStore((s) => s.createManualNote);
  const selectedSessionId = useAppStore((s) => s.selectedSessionId);
  const currentView = useAppStore((s) => s.currentView);
  const togglePin = useAppStore((s) => s.togglePin);
  const shortcutBindings = useAppStore((s) => s.settings.shortcutBindings);

  const [query, setQuery] = useState("");
  const [results, setResults] = useState<LibraryResults>(NO_RESULTS);
  const [folderResults, setFolderResults] = useState<{ id: string; name: string }[]>([]);
  const [searching, setSearching] = useState(false);
  const [failed, setFailed] = useState(false);
  const [newFolderRequested, setNewFolderRequested] = useState(false);

  // Recent sessions (last 5 opened/created)
  const recentSessions = useMemo(
    () => sessions.slice(0, 5),
    [sessions],
  );

  // Helper for shortcut display
  const shortcut = (id: string) => formatShortcutDisplay(getBinding(id, shortcutBindings));

  // Debounced search
  useEffect(() => {
    if (!query.trim()) {
      setResults(NO_RESULTS);
      setFolderResults([]);
      setFailed(false);
      setSearching(false);
      return;
    }

    let current = true;
    setSearching(true);
    const timeout = setTimeout(async () => {
      try {
        const [found, fResults] = await Promise.all([
          searchLibrary(query.trim()),
          searchFolders(query.trim()),
        ]);
        if (!current) return;
        setResults(found);
        setFolderResults(fResults);
        setFailed(false);
        trackSearchUsed();
      } catch (e) {
        console.error("Search failed:", e);
        if (!current) return;
        setResults(NO_RESULTS);
        setFolderResults([]);
        setFailed(true);
      } finally {
        if (current) setSearching(false);
      }
    }, 300);

    return () => {
      current = false;
      clearTimeout(timeout);
    };
  }, [query]);

  const handleSelect = useCallback(
    (sessionId: string) => {
      openSession(sessionId);
      onOpenChange(false);
      setQuery("");
    },
    [openSession, onOpenChange],
  );

  const handleAction = useCallback(
    (action: () => void) => {
      action();
      onOpenChange(false);
      setQuery("");
    },
    [onOpenChange],
  );

  const handleSelectDictation = useCallback(
    (dictationId: string) => {
      setListFilter({ type: "dictation" });
      navigateTo("note-list");
      onOpenChange(false);
      setQuery("");
      // List may still be mounting or loading entries — fire the event after
      // the filter switch has a chance to render.
      requestAnimationFrame(() => {
        window.dispatchEvent(
          new CustomEvent("yapstack:scroll-to-dictation", {
            detail: { dictationId },
          }),
        );
      });
    },
    [setListFilter, navigateTo, onOpenChange],
  );

  // Reset on close
  useEffect(() => {
    if (!open) {
      setQuery("");
      setResults(NO_RESULTS);
      setFolderResults([]);
      setFailed(false);
      setNewFolderRequested(false);
    }
  }, [open]);

  // Emit folder dialog request
  useEffect(() => {
    if (newFolderRequested) {
      window.dispatchEvent(new CustomEvent("yapstack:open-new-folder-dialog"));
      setNewFolderRequested(false);
    }
  }, [newFolderRequested]);

  const hasQuery = query.trim().length > 0;
  const { hits, allWordsFirst } = results;
  const resultGroups = allWordsFirst
    ? [
        { heading: "Results", hits: hits.filter((h) => h.allWords) },
        { heading: "Some words match", hits: hits.filter((h) => !h.allWords) },
      ]
    : [{ heading: "Results", hits }];
  const selectHit = (hit: LibraryHit) => {
    if (hit.dictationId) handleSelectDictation(hit.dictationId);
    else if (hit.sessionId) handleSelect(hit.sessionId);
  };

  // Filter commands by query for non-empty queries
  const matchesQuery = (label: string) =>
    !hasQuery || label.toLowerCase().includes(query.toLowerCase());

  const statsItem = (
    <CommandItem
      value="nav-stats"
      onSelect={() =>
        handleAction(() => {
          setListFilter({ type: "stats" });
          navigateTo("note-list");
        })
      }
    >
      <ChartNoAxesColumn className="shrink-0 text-muted-foreground" />
      <span className="text-sm">Stats</span>
    </CommandItem>
  );
  // From four letters, so a word like "standup" doesn't lead here.
  const typed = query.trim().toLowerCase();
  const askedForStats =
    typed.length >= 4 && ("stats".startsWith(typed) || "statistics".startsWith(typed));

  const statsSession = useAppStore((s) =>
    s.currentView === "note-detail" &&
    s.viewSession?.id === s.selectedSessionId &&
    s.viewSession &&
    hasSessionStats(s.viewSession, s.activeSessionId)
      ? s.viewSession.id
      : null,
  );
  const sessionStatsItem = statsSession && (
    <CommandItem
      value="action-session-stats"
      onSelect={() => handleAction(() => setSessionStatsFor(statsSession))}
    >
      <ChartNoAxesColumn className="shrink-0 text-muted-foreground" />
      <span className="text-sm">Session stats</span>
    </CommandItem>
  );
  const askedForSessionStats =
    sessionStatsItem &&
    (askedForStats || (typed.length > "session".length && "session stats".startsWith(typed)));

  const canTogglePin = currentView === "note-detail" && selectedSessionId;

  return (
    <CommandDialog open={open} onOpenChange={onOpenChange} shouldFilter={false}>
      <div className="relative">
        {searching && <CommandLoading />}
        <CommandInput
          placeholder="Search or type a command..."
          value={query}
          onValueChange={setQuery}
        />
      </div>
      <CommandList>
        {askedForSessionStats && (
          <CommandGroup heading="Actions">{sessionStatsItem}</CommandGroup>
        )}
        {askedForStats && <CommandGroup heading="Navigation">{statsItem}</CommandGroup>}

        {/* Empty state when query typed but no results */}
        {hasQuery && !askedForStats && !askedForSessionStats && !searching && hits.length === 0 && folderResults.length === 0 && (
          <CommandEmpty>
            <div className="flex flex-col items-center gap-2">
              <Search className="h-10 w-10 text-muted-foreground/30" />
              <p className="text-sm text-muted-foreground">
                {failed ? "Search didn't work" : <>No results for &ldquo;{query}&rdquo;</>}
              </p>
              {failed && (
                <p className="text-xs text-muted-foreground/60">Try again in a moment</p>
              )}
            </div>
          </CommandEmpty>
        )}

        {/* Search results when query is present */}
        {hasQuery && (
          <>
            {folderResults.length > 0 && (
              <CommandGroup heading="Folders">
                {folderResults.map((f) => {
                  const FolderIcon = ICON_MAP[folders.find((fl) => fl.id === f.id)?.icon ?? ""] ?? Folder;
                  const folderColor = folders.find((fl) => fl.id === f.id)?.color;
                  return (
                    <CommandItem
                      key={`folder-${f.id}`}
                      value={`folder-${f.id}`}
                      onSelect={() =>
                        handleAction(() => {
                          setListFilter({ type: "folder", folderId: f.id });
                          navigateTo("note-list");
                        })
                      }
                    >
                      <FolderIcon
                        className="shrink-0 text-muted-foreground"
                        style={folderColor ? { color: folderColor } : undefined}
                      />
                      <span className="text-sm font-medium truncate">{f.name}</span>
                      <TypeBadge type="folder" />
                    </CommandItem>
                  );
                })}
              </CommandGroup>
            )}
            {resultGroups.map(
              ({ heading, hits }) =>
                hits.length > 0 && (
                  <CommandGroup key={heading} heading={heading}>
                    {hits.map((hit) => (
                      <HitItem key={hitKey(hit)} hit={hit} onSelect={() => selectHit(hit)} />
                    ))}
                  </CommandGroup>
                ),
            )}
          </>
        )}

        {/* Command palette when query is empty */}
        {!hasQuery && (
          <>
            {/* Navigation */}
            <CommandGroup heading="Navigation">
              {matchesQuery("All Sessions") && (
                <CommandItem
                  value="nav-all"
                  onSelect={() =>
                    handleAction(() => {
                      setListFilter({ type: "all" });
                      navigateTo("note-list");
                    })
                  }
                >
                  <Inbox className="shrink-0 text-muted-foreground" />
                  <span className="text-sm">All Sessions</span>
                  <CommandShortcut>{shortcut("filter-all")}</CommandShortcut>
                </CommandItem>
              )}
              {matchesQuery("Pinned") && (
                <CommandItem
                  value="nav-pinned"
                  onSelect={() =>
                    handleAction(() => {
                      setListFilter({ type: "pinned" });
                      navigateTo("note-list");
                    })
                  }
                >
                  <Pin className="shrink-0 text-muted-foreground" />
                  <span className="text-sm">Pinned</span>
                  <CommandShortcut>{shortcut("filter-pinned")}</CommandShortcut>
                </CommandItem>
              )}
              {statsItem}
              {folders.map((f) => {
                if (!matchesQuery(f.name)) return null;
                const FolderIcon = f.icon ? (ICON_MAP[f.icon] ?? Folder) : Folder;
                return (
                  <CommandItem
                    key={`nav-folder-${f.id}`}
                    value={`nav-folder-${f.id}`}
                    onSelect={() =>
                      handleAction(() => {
                        setListFilter({ type: "folder", folderId: f.id });
                        navigateTo("note-list");
                      })
                    }
                  >
                    <FolderIcon
                      className="shrink-0"
                      style={f.color ? { color: f.color } : undefined}
                    />
                    <span className="text-sm">{f.name}</span>
                  </CommandItem>
                );
              })}
              {matchesQuery("Settings") && (
                <CommandItem
                  value="nav-settings"
                  onSelect={() => handleAction(() => navigateTo("settings"))}
                >
                  <Settings className="shrink-0 text-muted-foreground" />
                  <span className="text-sm">Settings</span>
                  <CommandShortcut>{shortcut("open-settings")}</CommandShortcut>
                </CommandItem>
              )}
            </CommandGroup>

            <CommandSeparator />

            {/* Actions */}
            <CommandGroup heading="Actions">
              {sessionStatsItem}
              {matchesQuery("Record") && (
                <CommandItem
                  value="action-new-session"
                  onSelect={() =>
                    handleAction(() => {
                      window.dispatchEvent(new CustomEvent("yapstack:create-session"));
                    })
                  }
                >
                  <Plus className="shrink-0 text-muted-foreground" />
                  <span className="text-sm">Record</span>
                </CommandItem>
              )}
              {matchesQuery("New Note") && (
                <CommandItem
                  value="action-new-note"
                  onSelect={() => handleAction(() => createManualNote())}
                >
                  <PenLine className="shrink-0 text-muted-foreground" />
                  <span className="text-sm">New Note</span>
                  <CommandShortcut>{shortcut("new-note")}</CommandShortcut>
                </CommandItem>
              )}
              {matchesQuery("New Folder") && (
                <CommandItem
                  value="action-new-folder"
                  onSelect={() =>
                    handleAction(() => setNewFolderRequested(true))
                  }
                >
                  <FolderPlus className="shrink-0 text-muted-foreground" />
                  <span className="text-sm">New Folder</span>
                </CommandItem>
              )}
              {canTogglePin && matchesQuery("Toggle Pin") && (
                <CommandItem
                  value="action-toggle-pin"
                  onSelect={() =>
                    handleAction(() => togglePin(selectedSessionId!))
                  }
                >
                  <Pin className="shrink-0 text-muted-foreground" />
                  <span className="text-sm">Toggle Pin</span>
                  <CommandShortcut>{shortcut("pin-session")}</CommandShortcut>
                </CommandItem>
              )}
            </CommandGroup>

            {/* Recent */}
            {recentSessions.length > 0 && (
              <>
                <CommandSeparator />
                <CommandGroup heading="Recent">
                  {recentSessions.map((s) => (
                    <CommandItem
                      key={`recent-${s.id}`}
                      value={`recent-${s.id}`}
                      onSelect={() => handleSelect(s.id)}
                    >
                      {s.session_type === "manual" ? (
                        <PenLine className="shrink-0 text-muted-foreground" />
                      ) : (
                        <Mic className="shrink-0 text-muted-foreground" />
                      )}
                      <span className="text-sm truncate">
                        {s.title || "Untitled"}
                      </span>
                    </CommandItem>
                  ))}
                </CommandGroup>
              </>
            )}
          </>
        )}
      </CommandList>

      {/* Footer navigation hints */}
      <CommandFooter>
        <span className="inline-flex items-center gap-1.5">
          <FooterKey><ArrowUp className="!size-3" /></FooterKey>
          <FooterKey><ArrowDown className="!size-3" /></FooterKey>
          Navigate
        </span>
        <span className="inline-flex items-center gap-1.5">
          <FooterKey><CornerDownLeft className="!size-3" /></FooterKey>
          Open
        </span>
        <span className="inline-flex items-center gap-1.5">
          <FooterKey>Esc</FooterKey>
          Close
        </span>
      </CommandFooter>
    </CommandDialog>
  );
}
