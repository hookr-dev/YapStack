import type { ElementType } from "react";
import { cn } from "@/lib/utils";

/// One source's live level: icon, label, bar and, when `showValue`, the RMS
/// as a number.
export function LevelMeter({
  label,
  rms,
  Icon,
  active,
  showValue = false,
}: {
  label: string;
  rms: number | null;
  Icon: ElementType;
  active: boolean;
  showValue?: boolean;
}) {
  // RMS for speech sits around 0.01–0.5. Square-root curve compresses the
  // dynamic range so the meter responds vividly to typical voice levels.
  const pct = !active || rms == null ? 0 : Math.min(100, Math.sqrt(rms) * 140);
  return (
    <div className="flex items-center gap-2">
      <Icon
        className={cn(
          "size-3 shrink-0",
          active ? "text-foreground" : "text-muted-foreground/50",
        )}
        aria-hidden
      />
      <span
        className={cn(
          "min-w-0 flex-1 truncate text-2xs",
          active ? "text-muted-foreground" : "text-muted-foreground/70",
        )}
      >
        {label}
      </span>
      <div
        role="meter"
        aria-label={`${label} level`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(pct)}
        className="relative h-1.5 w-24 shrink-0 overflow-hidden rounded-full bg-muted"
      >
        <div
          className={cn(
            "h-full transition-[width] duration-100",
            active ? "bg-listening/70" : "bg-muted-foreground/20",
          )}
          style={{ width: `${pct}%` }}
        />
      </div>
      {showValue && (
        <span className="w-9 shrink-0 text-right font-mono text-2xs tabular-nums text-muted-foreground">
          {active && rms != null ? (rms * 100).toFixed(1) : "—"}
        </span>
      )}
    </div>
  );
}
