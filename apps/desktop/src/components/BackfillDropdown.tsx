import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import { useId } from "react";
import { Rewind } from "lucide-react";
import {
  BACKFILL_STEPS_SECONDS,
  START_FROM_EARLIER,
  START_FROM_EARLIEST,
  START_FROM_HEADING,
  formatClock,
  startFromEarlierTooltip,
  stepLabel,
} from "@/lib/backfill";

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
              aria-label={START_FROM_EARLIER}
              disabled={!canCreate || availableSeconds <= 0}
            >
              <Rewind className="h-3.5 w-3.5" />
            </Button>
          </DropdownMenuTrigger>
        </TooltipTrigger>
        <TooltipContent>{startFromEarlierTooltip(availableSeconds)}</TooltipContent>
      </Tooltip>
      <DropdownMenuContent align="start" aria-label={START_FROM_EARLIER}>
        <BackfillMenuItems availableSeconds={availableSeconds} onBackfill={onBackfill} />
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/// The "Start from …" choices under their heading, shortest first, then
/// everything Rewind holds. The heading names the group, so each item's
/// accessible name is its visible label.
export function BackfillMenuItems({
  availableSeconds,
  onBackfill,
}: {
  availableSeconds: number;
  onBackfill: (seconds: number) => void;
}) {
  const headingId = useId();
  const steps = BACKFILL_STEPS_SECONDS.filter((d) => d < availableSeconds);
  return (
    <div role="group" aria-labelledby={headingId}>
      <div id={headingId} className="px-2 pt-1 pb-0.5 text-2xs text-muted-foreground">
        {START_FROM_HEADING}
      </div>
      {steps.map((d) => (
        <DropdownMenuItem key={d} onClick={() => onBackfill(d)}>
          {stepLabel(d)}
        </DropdownMenuItem>
      ))}
      {steps.length > 0 && <DropdownMenuSeparator />}
      <DropdownMenuItem onClick={() => onBackfill(availableSeconds)}>
        {START_FROM_EARLIEST}
        <span className="ml-auto pl-4 tabular-nums text-muted-foreground">
          {formatClock(availableSeconds)}
        </span>
      </DropdownMenuItem>
    </div>
  );
}
