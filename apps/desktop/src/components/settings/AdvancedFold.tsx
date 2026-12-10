import type { ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { cn } from "@/lib/utils";

/// The "Advanced" fold that holds a page's power-user rows. It is
/// uncontrolled, so it opens closed every time its page mounts and its state
/// is never persisted.
export function AdvancedFold({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <Collapsible className={cn("group/fold border-t pt-4", className)}>
      <CollapsibleTrigger className="inline-flex items-center gap-1 rounded-sm text-xs font-medium text-muted-foreground transition-colors duration-(--duration-state) ease-(--ease-state) hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none">
        Advanced
        <ChevronRight
          className="size-3.5 transition-transform duration-(--duration-state) ease-(--ease-state) group-data-[state=open]/fold:rotate-90"
          aria-hidden
        />
      </CollapsibleTrigger>
      <CollapsibleContent className="space-y-5 pt-4">{children}</CollapsibleContent>
    </Collapsible>
  );
}
