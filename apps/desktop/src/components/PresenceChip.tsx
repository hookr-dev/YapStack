import type { ComponentProps } from "react";
import type { PresenceState } from "@/lib/tauri";
import { useShellPresence } from "@/hooks/useShellPresence";
import { cn } from "@/lib/utils";

const DOT: Record<PresenceState, string> = {
  idle: "bg-muted-foreground/60",
  rewind_on: "bg-listening",
  capture: "bg-capture",
  needs_you: "bg-destructive",
};

/** Title-bar status: a dot plus the presence words from Rust. Amber only
 *  while capture is in progress; Rewind on stays neutral. */
export function PresenceChip({ className, ...props }: ComponentProps<"button">) {
  const presence = useShellPresence();
  const emphasis =
    presence?.state === "capture" || presence?.state === "needs_you";

  return (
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
              DOT[presence.state],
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
}
