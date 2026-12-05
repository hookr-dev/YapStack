import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import { Rewind } from "lucide-react";
import { BACKFILL_STEPS_SECONDS } from "@/lib/backfill";
import { formatTime } from "@/lib/utils";

const STEP_LABEL: Record<(typeof BACKFILL_STEPS_SECONDS)[number], string> = {
  30: "30 seconds ago",
  60: "1 minute ago",
  120: "2 minutes ago",
  300: "5 minutes ago",
};

/** The "Start from earlier" choices for whatever Rewind holds: each step
 *  shorter than the buffer, then all of it. */
function StartFromEarlierItems({
  availableSeconds,
  disabled,
  onBackfill,
}: {
  availableSeconds: number;
  disabled: boolean;
  onBackfill: (seconds: number) => void;
}) {
  if (availableSeconds <= 0) {
    return (
      <DropdownMenuItem disabled className="text-xs">
        Turn on Rewind to keep recent audio
      </DropdownMenuItem>
    );
  }
  return (
    <>
      {BACKFILL_STEPS_SECONDS.filter((s) => s < availableSeconds).map((s) => (
        <DropdownMenuItem key={s} disabled={disabled} onClick={() => onBackfill(s)}>
          Start from {STEP_LABEL[s]}
        </DropdownMenuItem>
      ))}
      <DropdownMenuItem disabled={disabled} onClick={() => onBackfill(availableSeconds)}>
        Start from as far back as possible
        <span className="ml-auto pl-3 text-xs tabular-nums text-muted-foreground">
          {formatTime(availableSeconds)}
        </span>
      </DropdownMenuItem>
    </>
  );
}

export function BackfillDropdown({
  availableSeconds,
  canCreate,
  onBackfill,
}: {
  availableSeconds: number;
  canCreate: boolean;
  onBackfill: (seconds?: number) => void;
}) {
  return (
    <DropdownMenu>
      <Tooltip>
        <TooltipTrigger asChild>
          <DropdownMenuTrigger asChild>
            <Button
              variant="ghost"
              size="icon-xs"
              disabled={!canCreate || availableSeconds <= 0}
            >
              <Rewind className="h-3.5 w-3.5" />
            </Button>
          </DropdownMenuTrigger>
        </TooltipTrigger>
        <TooltipContent>
          Start from earlier · Rewind{" "}
          <span className="tabular-nums">{formatTime(availableSeconds)}</span> kept
        </TooltipContent>
      </Tooltip>
      <DropdownMenuContent align="start">
        <StartFromEarlierItems
          availableSeconds={availableSeconds}
          disabled={!canCreate}
          onBackfill={onBackfill}
        />
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
