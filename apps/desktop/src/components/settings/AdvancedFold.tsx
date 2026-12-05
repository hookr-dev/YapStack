import { useContext, useState, type ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { cn } from "@/lib/utils";
import { OpenAdvancedFolds } from "./open-advanced-folds";

/// The "Advanced" fold that holds a page's power-user rows. It opens closed
/// every time its page mounts and its state is never persisted.
export function AdvancedFold({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  const forceOpen = useContext(OpenAdvancedFolds);
  const [open, setOpen] = useState(forceOpen);
  if (forceOpen && !open) setOpen(true);

  return (
    <Collapsible
      open={open}
      onOpenChange={setOpen}
      className={cn("group/fold mt-6.5", className)}
    >
      <CollapsibleTrigger className="-ml-0.5 inline-flex items-center gap-1 rounded-sm py-0.75 pr-1.5 pl-0.5 font-medium text-muted-foreground outline-none transition-colors duration-(--duration-state) ease-(--ease-state) hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50">
        <ChevronRight
          className="size-3 transition-transform duration-(--duration-state) ease-(--ease-state) group-data-[state=open]/fold:rotate-90"
          aria-hidden
        />
        Advanced
      </CollapsibleTrigger>
      {/* The bleed leaves room for a revealed row's highlight inside the
          content's overflow clip. */}
      <CollapsibleContent className="-mx-2 -mb-2 px-2 pt-0.5 pb-2">
        {children}
      </CollapsibleContent>
    </Collapsible>
  );
}
