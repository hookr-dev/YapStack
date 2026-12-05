import * as React from "react"

import { cn } from "@/lib/utils"

function Input({
  className,
  type,
  density = "default",
  ...props
}: React.ComponentProps<"input"> & { density?: "default" | "compact" }) {
  return (
    <input
      type={type}
      data-slot="input"
      data-density={density}
      className={cn(
        "flex h-9 w-full rounded-md border border-input bg-transparent px-3 py-1 text-sm shadow-xs transition-colors file:border-0 file:bg-transparent file:text-sm file:font-medium file:text-foreground placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50 data-[density=compact]:h-6.5 data-[density=compact]:rounded-sm data-[density=compact]:bg-card data-[density=compact]:px-2 data-[density=compact]:text-body data-[density=compact]:shadow-none data-[density=compact]:focus-visible:border-foreground/35 data-[density=compact]:focus-visible:ring-0",
        className,
      )}
      {...props}
    />
  )
}

export { Input }
