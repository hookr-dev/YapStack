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
import { Rewind } from "lucide-react";
import {
  BACKFILL_STEPS_SECONDS,
  START_FROM_EARLIER,
  START_FROM_FULL,
  startFromEarlierTooltip,
  startFromStep,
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
      <DropdownMenuContent align="start">
        <BackfillMenuItems availableSeconds={availableSeconds} onBackfill={onBackfill} />
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/// The "Start from …" choices, shortest first, then everything Rewind holds.
export function BackfillMenuItems({
  availableSeconds,
  onBackfill,
}: {
  availableSeconds: number;
  onBackfill: (seconds: number) => void;
}) {
  const steps = BACKFILL_STEPS_SECONDS.filter((d) => d < availableSeconds);
  return (
    <>
      {steps.map((d) => (
        <DropdownMenuItem key={d} onClick={() => onBackfill(d)}>
          {startFromStep(d)}
        </DropdownMenuItem>
      ))}
      {steps.length > 0 && <DropdownMenuSeparator />}
      <DropdownMenuItem onClick={() => onBackfill(availableSeconds)}>
        {START_FROM_FULL}
      </DropdownMenuItem>
    </>
  );
}
