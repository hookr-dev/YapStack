import type { ReactNode } from "react"

import { cn } from "@/lib/utils"

/// A row of mutually exclusive buttons; the pressed one is the value.
function SegmentedControl<T extends string>({
  value,
  onValueChange,
  options,
  disabled,
  className,
  "aria-label": ariaLabel,
}: {
  value: T
  onValueChange: (value: T) => void
  options: readonly { value: T; label: ReactNode }[]
  disabled?: boolean
  className?: string
  "aria-label"?: string
}) {
  return (
    <div
      role="group"
      aria-label={ariaLabel}
      aria-disabled={disabled || undefined}
      data-slot="segmented-control"
      className={cn(
        "inline-flex h-6 shrink-0 gap-0.5 rounded-sm bg-secondary p-0.5 text-xs aria-disabled:opacity-45",
        className
      )}
    >
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          aria-pressed={option.value === value}
          disabled={disabled}
          onClick={() => onValueChange(option.value)}
          className="rounded-[calc(var(--radius-sm)-2px)] px-2.25 whitespace-nowrap text-muted-foreground outline-none transition-colors duration-(--duration-state) ease-(--ease-state) hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 aria-pressed:bg-card aria-pressed:text-foreground aria-pressed:shadow-xs"
        >
          {option.label}
        </button>
      ))}
    </div>
  )
}

export { SegmentedControl }
