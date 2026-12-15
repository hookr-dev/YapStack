import type { ReactNode } from "react";
import { useAppStore } from "@/stores/appStore";
import { YapStackIcon } from "@/components/YapStackIcon";
import { cn } from "@/lib/utils";

/// The strip at the top of a sidebar: the YapStack mark, which goes home to
/// All Sessions, and the sidebar's own actions on the right.
export function SidebarHeader({ children }: { children?: ReactNode }) {
  const navigateTo = useAppStore((s) => s.navigateTo);
  const setListFilter = useAppStore((s) => s.setListFilter);
  return (
    <div className="flex min-h-10 flex-none items-center justify-between border-b border-sidebar-border py-2 pr-2 pl-4">
      <button
        className="cursor-pointer rounded-sm opacity-80 outline-none transition-opacity hover:opacity-100 focus-visible:ring-[3px] focus-visible:ring-ring/50"
        onClick={() => {
          setListFilter({ type: "all" });
          navigateTo("note-list");
        }}
        aria-label="All Sessions"
      >
        <YapStackIcon className="h-6 w-6 text-sidebar-foreground" />
      </button>
      {children && <div className="flex items-center gap-0.5">{children}</div>}
    </div>
  );
}

/// The small uppercase label over a run of sidebar rows ("Folders").
export function SidebarSectionLabel({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <span className={cn("text-2xs font-medium uppercase text-muted-foreground", className)}>
      {children}
    </span>
  );
}
