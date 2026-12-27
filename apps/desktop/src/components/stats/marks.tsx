import { cn } from "@/lib/utils";
import type { ComponentProps } from "react";

/// The outline stays full strength at every level, so the lightest mark is as
/// easy to see as the darkest.
const FILL = ["", "bg-chart-5/25", "bg-chart-5/60", "bg-chart-5"];

export function Mark({ level, className, ...props }: ComponentProps<"span"> & { level: number }) {
  return (
    <span
      data-level={level}
      className={cn("block h-2 rounded-full border border-chart-5", FILL[level], className)}
      {...props}
    />
  );
}

/// The user's share of the talking, filled from the left. The number is always
/// written next to it.
export function ShareBar({ share, className }: { share: number; className?: string }) {
  return (
    <span
      aria-hidden="true"
      className={cn("block h-2 overflow-hidden rounded-full border border-chart-5", className)}
    >
      <span className="block h-full bg-chart-5" style={{ width: `${share * 100}%` }} />
    </span>
  );
}
