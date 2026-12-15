import { useAppStore } from "@/stores/appStore";
import { pressUpdatePill, updatePillLabel } from "@/hooks/useUpdateCheck";
import { Check, RotateCw, X } from "lucide-react";

/** The sidebar's update pill, shown once an update has downloaded. */
export function UpdateBanner() {
  const label = useAppStore(updatePillLabel);
  const queued = useAppStore((s) => s.updateAfterRecording);
  const dismissUpdate = useAppStore((s) => s.dismissUpdate);

  if (!label) return null;

  return (
    <div className="group relative mb-1 flex items-center rounded-full border border-primary/25 text-xs text-foreground transition-colors hover:bg-sidebar-accent/50">
      <button
        type="button"
        title="The update has downloaded. Restarting installs it."
        className="flex min-w-0 flex-1 items-center gap-2 px-2.5 py-1.5 text-left"
        onClick={pressUpdatePill}
      >
        {queued ? (
          <Check className="h-3.5 w-3.5 shrink-0" />
        ) : (
          <RotateCw className="h-3.5 w-3.5 shrink-0" />
        )}
        <span className="min-w-0 truncate">{label}</span>
      </button>
      {!queued && (
        <button
          type="button"
          className="mr-1 shrink-0 rounded-full p-1 text-muted-foreground opacity-0 transition-opacity hover:text-foreground group-hover:opacity-100 focus-visible:opacity-100"
          onClick={dismissUpdate}
          aria-label="Dismiss update"
        >
          <X className="h-3 w-3" />
        </button>
      )}
    </div>
  );
}
