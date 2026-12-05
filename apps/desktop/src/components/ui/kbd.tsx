import * as React from "react"

import { cn } from "@/lib/utils"

function Kbd({ className, ...props }: React.ComponentProps<"kbd">) {
  return (
    <kbd
      data-slot="kbd"
      className={cn(
        "inline-flex h-5 min-w-5 items-center justify-center rounded-[calc(var(--radius-sm)-2px)] bg-muted px-1.25 font-sans text-2xs font-medium text-foreground",
        className
      )}
      {...props}
    />
  )
}

/// One chip per key, read as a single shortcut.
function KbdKeys({
  keys,
  className,
  ...props
}: React.ComponentProps<"span"> & { keys: readonly string[] }) {
  return (
    <span
      data-slot="kbd-keys"
      className={cn("inline-flex items-center gap-0.75", className)}
      {...props}
    >
      {keys.map((key, i) => (
        <Kbd key={i}>{key}</Kbd>
      ))}
    </span>
  )
}

export { Kbd, KbdKeys }
