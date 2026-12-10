import { cn } from "@/lib/utils";

/// A navigation row in a sidebar: the app's own sidebar and the settings
/// nav share it, so the two read as one family.
export function sidebarRowClass(active: boolean, className?: string | false) {
  return cn(
    "flex w-full min-w-0 items-center gap-2 rounded-md px-2 py-1.5 text-xs outline-none transition-all duration-150 focus-visible:ring-[3px] focus-visible:ring-ring/50 [&_svg]:size-3.5 [&_svg]:shrink-0",
    active
      ? "bg-sidebar-accent text-sidebar-accent-foreground"
      : "text-muted-foreground hover:bg-sidebar-accent/50 hover:text-foreground",
    className,
  );
}
