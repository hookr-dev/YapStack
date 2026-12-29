import { useState, useRef, useEffect } from "react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ArrowLeft, ChartNoAxesColumn, Check, Copy, Download, EyeOff, FolderMinus, FolderOpen, FolderPlus, Loader2, Mic, MoreHorizontal, Square, Trash2 } from "lucide-react";
import { openSessionStats } from "@/components/stats/openSessionStats";
import { SessionStatsButton } from "@/components/stats/SessionStatsButton";
import { toast } from "sonner";
import type { DbSession, DbSegment } from "@/lib/db";
import {
  canResumeSession,
  hasSessionStats,
  updateSessionTitle,
  getSession,
} from "@/lib/db";
import { segmentsToAttributedMarkdown, segmentsForSpeaker } from "@/lib/export";
import { isSegmentHidden, withoutHiddenByApp } from "@/lib/segment-visibility";
import { speakersFromNames } from "@/lib/speakers";
import { exportTranscriptToFile } from "@/lib/transcript-export";
import { trackTranscriptExported } from "@/lib/analytics";
import { useAfterClose } from "@/hooks/useAfterClose";
import { formatDuration, formatElapsed } from "@/lib/utils";
import { log } from "@/lib/logger";
import { ICON_MAP } from "@/lib/folder-constants";
import type { FolderTreeNode } from "@/lib/folder-tree";
import { revealRecording } from "@/lib/reveal-file";

function RecordingBadge() {
  const activeSessionStartTime = useAppStore((s) => s.activeSessionStartTime);
  const stopActiveSession = useAppStore((s) => s.stopActiveSession);
  const sessionStopping = useAppStore((s) => s.sessionStopping);
  const [elapsed, setElapsed] = useState(0);

  useEffect(() => {
    if (!activeSessionStartTime || sessionStopping) return;
    const update = () => setElapsed(Date.now() - activeSessionStartTime);
    update();
    const id = setInterval(update, 1000);
    return () => clearInterval(id);
  }, [activeSessionStartTime, sessionStopping]);

  if (sessionStopping) {
    return (
      <div
        className="flex items-center gap-2 rounded-full bg-muted border border-border text-muted-foreground px-3 py-1 text-xs font-medium"
        aria-live="polite"
      >
        <Loader2 className="h-3 w-3 animate-spin" />
        <span>Finalizing…</span>
      </div>
    );
  }

  return (
    <button
      onClick={stopActiveSession}
      className="flex items-center gap-2 rounded-full bg-record/10 border border-record/25 text-record px-3 py-1 text-xs font-medium hover:bg-record/15 transition-colors"
    >
      <span className="h-2 w-2 rounded-full bg-record animate-presence-pulse" />
      <span className="font-mono tabular-nums">{formatElapsed(elapsed)}</span>
      <Square className="h-3 w-3" />
    </button>
  );
}

function FolderRowContent({
  folder,
  isInFolder,
}: {
  folder: FolderTreeNode["folder"];
  isInFolder: boolean;
}) {
  const FolderIcon = folder.icon ? ICON_MAP[folder.icon] : null;
  return (
    <>
      {FolderIcon && (
        <FolderIcon
          style={folder.color ? { color: folder.color } : undefined}
        />
      )}
      <span className="flex-1">{folder.name}</span>
      {isInFolder && <Check className="text-muted-foreground" />}
    </>
  );
}

function FolderMenuNode({
  node,
  sessionId,
  sessionFolderIds,
  onToggle,
}: {
  node: FolderTreeNode;
  sessionId: string;
  sessionFolderIds: string[];
  onToggle: (sessionId: string, folderId: string) => void;
}) {
  const { folder, children } = node;
  const isInFolder = sessionFolderIds.includes(folder.id);

  if (children.length === 0) {
    return (
      <DropdownMenuItem onClick={() => onToggle(sessionId, folder.id)}>
        <FolderRowContent folder={folder} isInFolder={isInFolder} />
      </DropdownMenuItem>
    );
  }

  return (
    <DropdownMenuSub>
      <DropdownMenuSubTrigger>
        <FolderRowContent folder={folder} isInFolder={isInFolder} />
      </DropdownMenuSubTrigger>
      <DropdownMenuSubContent>
        <DropdownMenuItem onClick={() => onToggle(sessionId, folder.id)}>
          <FolderRowContent folder={folder} isInFolder={isInFolder} />
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        {children.map((child) => (
          <FolderMenuNode
            key={child.folder.id}
            node={child}
            sessionId={sessionId}
            sessionFolderIds={sessionFolderIds}
            onToggle={onToggle}
          />
        ))}
      </DropdownMenuSubContent>
    </DropdownMenuSub>
  );
}

export function SessionHeader({
  session,
  segments = [],
  onReviewCopiedLines,
}: {
  session: DbSession;
  segments?: DbSegment[];
  /// Given when the session has copied lines to review.
  onReviewCopiedLines?: () => void;
}) {
  const deleteSession = useAppStore((s) => s.deleteSession);
  const activeSessionId = useAppStore((s) => s.activeSessionId);
  const navigateTo = useAppStore((s) => s.navigateTo);
  const loadSessions = useAppStore((s) => s.loadSessions);
  const resumeSession = useAppStore((s) => s.resumeSession);
  const stopActiveSession = useAppStore((s) => s.stopActiveSession);
  const liveTranscriptionActive = useAppStore((s) => s.liveTranscriptionActive);
  const sessionStopping = useAppStore((s) => s.sessionStopping);
  const viewSessionParts = useAppStore((s) => s.viewSessionParts);
  const folderTree = useAppStore((s) => s.folderTree);
  const sessionFolderMap = useAppStore((s) => s.sessionFolderMap);
  const toggleSessionFolder = useAppStore((s) => s.toggleSessionFolder);
  const removeSessionFromAllFolders = useAppStore((s) => s.removeSessionFromAllFolders);
  const speakerNames = useAppStore((s) => s.settings.speakerNames[session.id]);

  const sessionFolderIds = sessionFolderMap[session.id] ?? [];
  const inAnyFolder = sessionFolderIds.length > 0;
  const isRecording = session.id === activeSessionId;
  const [isEditingTitle, setIsEditingTitle] = useState(false);
  const [titleText, setTitleText] = useState(session.title);
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false);
  const focusBeforeDelete = useRef<Element | null>(null);

  // Hidden segments are excluded from copy/export.
  const exportable = segments.filter((s) => !isSegmentHidden(s));
  // The lines the transcript shows. `total_segments` also has deleted ones.
  const lineCount = withoutHiddenByApp(segments).filter((s) => s.text.trim() !== "").length;
  const speakers = speakersFromNames(speakerNames);
  const micCount = exportable.filter((s) => s.source === "Mic").length;
  const systemCount = exportable.filter((s) => s.source === "System").length;
  const hasMic = micCount > 0;
  const hasSystem = systemCount > 0;
  const segmentCountForKind = (kind: string) =>
    kind === "mine" ? micCount : kind === "theirs" ? systemCount : exportable.length;
  // Filesystem-safe stem for the save dialog's default filename.
  const exportBaseName =
    (session.title || "transcript").replace(/[/\\:*?"<>|]/g, "").trim() ||
    "transcript";

  const canResume =
    !isRecording &&
    canResumeSession(
      session,
      viewSessionParts,
      liveTranscriptionActive,
      sessionStopping,
    );
  const hasAudioFile = !isRecording && viewSessionParts.length > 0;
  const hasTranscript = exportable.length > 0;
  const hasStats = hasSessionStats(session, activeSessionId);
  const { afterClose, onCloseAutoFocus } = useAfterClose();
  const hasManageActions = canResume || folderTree.length > 0;
  const hasContentActions = hasAudioFile || hasTranscript || !!onReviewCopiedLines || hasStats;

  const copyTranscript = async (
    text: string,
    kind: string,
    successMessage: string,
  ) => {
    if (text.length === 0) {
      toast.info("Nothing to copy");
      return;
    }
    try {
      await navigator.clipboard.writeText(text);
      toast.success(successMessage);
      trackTranscriptExported({
        scope: "session",
        mechanism: "clipboard",
        kind,
        segments: segmentCountForKind(kind),
      });
    } catch {
      toast.error("Couldn't copy");
    }
  };

  const exportTranscript = async (
    text: string,
    kind: string,
    fileName: string,
  ) => {
    if (await exportTranscriptToFile(text, fileName)) {
      trackTranscriptExported({
        scope: "session",
        mechanism: "file",
        kind,
        segments: segmentCountForKind(kind),
      });
    }
  };

  // Sync local titleText when the session prop changes (AI tool renamed it, or a
  // remote rename merged in). A3: while the title input is focused this must NOT
  // run — and, critically, `prevTitleRef` must NOT advance either. Advancing it
  // mid-edit is what made a remote rename invisible: the reset was skipped, the
  // ref moved on, and the subsequent blur-save compared against the REMOTE title
  // and overwrote it with no trace. Leaving the ref behind means the next render
  // after blur adopts the remote title (when the user typed nothing), and
  // `handleSaveTitle` can tell that the row moved under the edit.
  const prevTitleRef = useRef(session.title);
  // The title as it stood when this edit began — the reference point for "did
  // the user actually change anything?" and "did the row move under the edit?".
  const titleEditBaseRef = useRef(session.title);
  // `sessionMetaRefreshCounter` as it stood when this edit began. If it moves
  // (and records THIS session) while the input is open, the row that changed
  // under the edit came from a LOCAL same-machine rename (the AI `update_title`
  // tool, a dictation rename), not a peer edit — see handleSaveTitle. Sync never
  // bumps that counter (D4), so a genuine remote rename leaves this unchanged.
  const sessionMetaRefreshAtEditStartRef = useRef(0);
  if (!isEditingTitle && session.title !== prevTitleRef.current) {
    prevTitleRef.current = session.title;
    setTitleText(session.title);
  }

  // Listen for keyboard shortcut delete trigger
  useEffect(() => {
    const handler = () => {
      if (!isRecording) setDeleteDialogOpen(true);
    };
    window.addEventListener("yapstack:confirm-delete-session", handler);
    return () => window.removeEventListener("yapstack:confirm-delete-session", handler);
  }, [isRecording]);

  const handleSaveTitle = async () => {
    const trimmed = titleText.trim();
    const base = titleEditBaseRef.current;
    // No local change (or an empty title): never write. Adopt whatever the row
    // says now — which may be a rename that merged in while the input was open.
    if (!trimmed || trimmed === base) {
      setTitleText(session.title);
      prevTitleRef.current = session.title;
      setIsEditingTitle(false);
      return;
    }
    if (trimmed !== session.title) {
      // `sessions.title` is one last-writer-wins cell: this write supersedes a
      // remote rename that landed during the edit. Same posture as the note
      // editor — LWW proceeds, but visibly (A3 / A1d).
      if (session.title !== base) {
        // The row moved under the edit. Distinguish a LOCAL same-machine rename
        // (the AI `update_title` tool via handleToolsExecuted, a dictation
        // rename — each bumps sessionMetaRefreshCounter; the sync path never
        // does, D4) from a genuine remote peer rename. On a local write the DB +
        // viewSession already hold the new title, so re-asserting our stale draft
        // would clobber it and the "another device" toast would be wrong. Yield:
        // skip the write and the toast, adopt the row (mirror NoteEditor's guard).
        const metaStore = useAppStore.getState();
        if (
          metaStore.sessionMetaRefreshCounter !==
            sessionMetaRefreshAtEditStartRef.current &&
          metaStore.sessionMetaRefreshSessionId === session.id
        ) {
          log.info(
            `session ${session.id}: a local rename superseded this title edit; yielding (no clobber)`,
            "session-header",
          );
          toast.info("Title was changed here by another action — your edit was replaced");
          setTitleText(session.title);
          prevTitleRef.current = session.title;
          setIsEditingTitle(false);
          return;
        }
        log.warn(
          `session ${session.id}: remote rename landed during title edit; local version wins (LWW)`,
          "session-header",
        );
        toast.info("Title updated on another device — your version was saved");
      }
      await updateSessionTitle(session.id, trimmed);
      prevTitleRef.current = trimmed;
      await loadSessions();
      // Refresh viewSession so the header re-renders with the new title.
      const updated = await getSession(session.id);
      // Post-await recheck (commit-after-navigation): the user may have opened a
      // different session while updateSessionTitle + getSession were in flight —
      // don't overwrite the now-open view with this row.
      if (updated && useAppStore.getState().selectedSessionId === session.id) {
        useAppStore.setState({ viewSession: updated });
      }
    }
    setIsEditingTitle(false);
  };

  const summary = [
    session.duration_seconds != null && formatDuration(session.duration_seconds),
    lineCount > 0 && `${lineCount} ${lineCount === 1 ? "segment" : "segments"}`,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <div className="flex items-center justify-between border-b px-4 py-2">
      {/* Left: back + title */}
      <div className="flex items-center gap-2 min-w-0 flex-1">
        <button
          className="rounded p-1 text-muted-foreground hover:bg-muted shrink-0"
          onClick={() => navigateTo("note-list")}
          aria-label="Back"
        >
          <ArrowLeft className="h-4 w-4" />
        </button>

        {isEditingTitle ? (
          <Input
            value={titleText}
            onChange={(e) => setTitleText(e.target.value)}
            onBlur={handleSaveTitle}
            onKeyDown={(e) => {
              if (e.key === "Enter") handleSaveTitle();
              if (e.key === "Escape") {
                // Discard the draft and adopt the current row (which may have
                // been renamed remotely during the edit).
                setTitleText(session.title);
                prevTitleRef.current = session.title;
                setIsEditingTitle(false);
              }
            }}
            className="h-7 text-sm font-medium"
            autoFocus
          />
        ) : (
          <span
            className="truncate text-sm font-medium cursor-pointer hover:underline"
            onDoubleClick={() => {
              if (!isRecording) {
                setTitleText(session.title);
                titleEditBaseRef.current = session.title;
                sessionMetaRefreshAtEditStartRef.current =
                  useAppStore.getState().sessionMetaRefreshCounter;
                setIsEditingTitle(true);
              }
            }}
          >
            {session.title || "Untitled"}
          </span>
        )}
      </div>

      {/* Center: badges + info */}
      <div className="flex items-center gap-2 shrink-0 px-2">
        {isRecording ? (
          <RecordingBadge />
        ) : hasStats ? (
          <SessionStatsButton
            key={session.id}
            sessionId={session.id}
            segments={segments}
            summary={summary}
            onReview={onReviewCopiedLines}
          />
        ) : (
          <span className="text-xs text-muted-foreground">{summary}</span>
        )}
      </div>

      {/* Right: dropdown actions */}
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button variant="ghost" size="icon-xs" className="shrink-0" aria-label="Session actions">
            <MoreHorizontal className="h-4 w-4" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" onCloseAutoFocus={onCloseAutoFocus}>
          {canResume && (
            <DropdownMenuItem onClick={() => resumeSession(session.id)}>
              <Mic />
              Resume recording
            </DropdownMenuItem>
          )}
          {folderTree.length > 0 && (
            <DropdownMenuSub>
              <DropdownMenuSubTrigger>
                <FolderPlus />
                <span className="flex-1">Folders</span>
              </DropdownMenuSubTrigger>
              <DropdownMenuSubContent>
                {folderTree.map((node) => (
                  <FolderMenuNode
                    key={node.folder.id}
                    node={node}
                    sessionId={session.id}
                    sessionFolderIds={sessionFolderIds}
                    onToggle={toggleSessionFolder}
                  />
                ))}
                {inAnyFolder && (
                  <>
                    <DropdownMenuSeparator />
                    <DropdownMenuItem
                      onClick={() => removeSessionFromAllFolders(session.id)}
                    >
                      <FolderMinus />
                      Remove from all folders
                    </DropdownMenuItem>
                  </>
                )}
              </DropdownMenuSubContent>
            </DropdownMenuSub>
          )}

          {hasManageActions && hasContentActions && <DropdownMenuSeparator />}

          {hasStats && (
            <DropdownMenuItem onClick={() => afterClose(openSessionStats)}>
              <ChartNoAxesColumn />
              Session stats
            </DropdownMenuItem>
          )}
          {hasAudioFile && (
            <DropdownMenuItem
              onClick={() => {
                // Reveal the most recent part. The other parts live in the
                // same directory, so this gets the user there either way.
                const latest = viewSessionParts[viewSessionParts.length - 1];
                if (latest) revealRecording(latest.file_path);
              }}
            >
              <FolderOpen />
              Show audio file
            </DropdownMenuItem>
          )}
          {onReviewCopiedLines && (
            <DropdownMenuItem onClick={() => afterClose(onReviewCopiedLines)}>
              <EyeOff />
              Review copied lines
            </DropdownMenuItem>
          )}
          {hasTranscript && (
            <>
              <DropdownMenuSub>
                <DropdownMenuSubTrigger>
                  <Copy />
                  <span className="flex-1">Copy transcript</span>
                </DropdownMenuSubTrigger>
                <DropdownMenuSubContent>
                  <DropdownMenuItem
                    onClick={() =>
                      copyTranscript(
                        segmentsToAttributedMarkdown(exportable, { speakers }),
                        "full",
                        "Copied transcript",
                      )
                    }
                  >
                    Full transcript
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    disabled={!hasMic}
                    onClick={() =>
                      copyTranscript(
                        segmentsForSpeaker(exportable, "Mic"),
                        "mine",
                        "Copied my side",
                      )
                    }
                  >
                    My side
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    disabled={!hasSystem}
                    onClick={() =>
                      copyTranscript(
                        segmentsForSpeaker(exportable, "System"),
                        "theirs",
                        "Copied their side",
                      )
                    }
                  >
                    Their side
                  </DropdownMenuItem>
                </DropdownMenuSubContent>
              </DropdownMenuSub>
              <DropdownMenuSub>
                <DropdownMenuSubTrigger>
                  <Download />
                  <span className="flex-1">Export transcript</span>
                </DropdownMenuSubTrigger>
                <DropdownMenuSubContent>
                  <DropdownMenuItem
                    onClick={() =>
                      exportTranscript(
                        segmentsToAttributedMarkdown(exportable, { speakers }),
                        "full",
                        `${exportBaseName}.md`,
                      )
                    }
                  >
                    Full transcript
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    disabled={!hasMic}
                    onClick={() =>
                      exportTranscript(
                        segmentsForSpeaker(exportable, "Mic"),
                        "mine",
                        `${exportBaseName} - my side.txt`,
                      )
                    }
                  >
                    My side
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    disabled={!hasSystem}
                    onClick={() =>
                      exportTranscript(
                        segmentsForSpeaker(exportable, "System"),
                        "theirs",
                        `${exportBaseName} - their side.txt`,
                      )
                    }
                  >
                    Their side
                  </DropdownMenuItem>
                </DropdownMenuSubContent>
              </DropdownMenuSub>
            </>
          )}
          <DropdownMenuSeparator />
          {isRecording ? (
            <DropdownMenuItem
              className="text-destructive"
              disabled={sessionStopping}
              onClick={stopActiveSession}
            >
              <Square />
              Stop recording
            </DropdownMenuItem>
          ) : (
            <DropdownMenuItem
              className="text-destructive"
              onClick={() => afterClose(() => setDeleteDialogOpen(true))}
            >
              <Trash2 />
              Delete session
            </DropdownMenuItem>
          )}
        </DropdownMenuContent>
      </DropdownMenu>

      <AlertDialog open={deleteDialogOpen} onOpenChange={setDeleteDialogOpen}>
        <AlertDialogContent
          onOpenAutoFocus={() => {
            focusBeforeDelete.current = document.activeElement;
          }}
          onCloseAutoFocus={(e) => {
            // Radix returns focus only to a dialog's own trigger; this has none.
            e.preventDefault();
            if (focusBeforeDelete.current instanceof HTMLElement) {
              focusBeforeDelete.current.focus({ preventScroll: true });
            }
          }}
        >
          <AlertDialogHeader>
            <AlertDialogTitle>Delete session?</AlertDialogTitle>
            <AlertDialogDescription>
              This can't be undone.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction
              className="bg-destructive text-white hover:bg-destructive/90"
              onClick={() => deleteSession(session.id)}
            >
              Delete
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
