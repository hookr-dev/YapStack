import type { ComponentProps } from "react";
import type { ShellPresence } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { rewindKeeping } from "@/lib/rewind-copy";
import { cn } from "@/lib/utils";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { PRESENCE_DOT } from "./presence-dot";

/** Title-bar status: a dot plus the presence words from Rust. Green while
 *  Rewind is on and nothing is wrong, amber only while capture is in
 *  progress. Hovering Ready says what Rewind is keeping. */
export function PresenceChip({
  presence,
  className,
  ...props
}: ComponentProps<"button"> & { presence: ShellPresence | null }) {
  const bufferSeconds = useAppStore((s) => s.settings.bufferMaxSeconds);
  const emphasis =
    presence?.state === "capture" || presence?.state === "needs_you";

  const chip = (
    <button
      className={cn(
        "flex items-center gap-1.5 rounded px-2 py-0.5 text-xs text-muted-foreground transition-colors duration-(--duration-state) ease-(--ease-state) hover:bg-muted",
        className,
      )}
      {...props}
    >
      {presence && (
        <>
          <span
            data-state={presence.state}
            className={cn(
              "inline-block h-2 w-2 shrink-0 rounded-full transition-colors duration-(--duration-state) ease-(--ease-state)",
              PRESENCE_DOT[presence.state],
            )}
            aria-hidden
          />
          <span className="max-w-[240px] truncate">
            <span className={cn(emphasis && "text-foreground")}>{presence.title}</span>
            {presence.detail && ` · ${presence.detail}`}
          </span>
        </>
      )}
    </button>
  );

  // Always wrapped, so the button doesn't remount when the state changes;
  // only Ready has something to say on hover.
  return (
    <Tooltip>
      <TooltipTrigger asChild>{chip}</TooltipTrigger>
      {presence?.state === "rewind_on" && (
        <TooltipContent>{rewindKeeping(bufferSeconds)}</TooltipContent>
      )}
    </Tooltip>
  );
}
