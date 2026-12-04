import { ChevronDown, Loader2, PenLine } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { StartFromEarlierItems } from "@/components/BackfillDropdown";
import { useCreateSession } from "@/hooks/useCreateSession";
import { getBinding } from "@/lib/shortcuts";
import { formatShortcutDisplay, formatTime } from "@/lib/utils";

/** The sidebar's labelled Record control: Record starts now, the menu starts
 *  from earlier in the Rewind buffer or makes a note. A quiet line under it
 *  says how much Rewind is holding. */
export function RecordSplitButton() {
  const availableSeconds = useAppStore((s) =>
    Math.max(
      s.bufferInfo?.mic?.available_seconds ?? 0,
      s.bufferInfo?.system?.available_seconds ?? 0,
    ),
  );
  const createManualNote = useAppStore((s) => s.createManualNote);
  const newNoteShortcut = useAppStore((s) =>
    formatShortcutDisplay(getBinding("new-note", s.settings.shortcutBindings)),
  );
  const recording = useAppStore((s) => s.activeSessionId !== null);
  const { canCreate, creatingSession, handleNew } = useCreateSession();

  return (
    <div>
      <div className="flex">
        <Button
          size="sm"
          className="flex-1 justify-start rounded-r-none"
          disabled={!canCreate}
          onClick={() => handleNew()}
        >
          {creatingSession ? (
            <Loader2 className="animate-spin" />
          ) : (
            <span aria-hidden className="size-2 rounded-full bg-capture" />
          )}
          {creatingSession ? "Starting…" : recording ? "Recording" : "Record"}
        </Button>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              size="sm"
              aria-label="More ways to start"
              className="rounded-l-none border-l border-primary-foreground/20 px-2"
            >
              <ChevronDown />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="min-w-64">
            <StartFromEarlierItems
              availableSeconds={availableSeconds}
              disabled={!canCreate}
              onBackfill={handleNew}
            />
            <DropdownMenuSeparator />
            <DropdownMenuItem onClick={() => createManualNote()}>
              <PenLine />
              New note
              <span className="ml-auto pl-3 text-xs text-muted-foreground">
                {newNoteShortcut}
              </span>
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
      {availableSeconds > 0 && (
        <p className="px-1 pt-1 text-2xs text-muted-foreground">
          Rewind · <span className="tabular-nums">{formatTime(availableSeconds)}</span> kept
        </p>
      )}
    </div>
  );
}
