import { CircleAlert } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { useSetupChecklist } from "@/hooks/useSetupChecklist";
import { brokenRequiredRows } from "@/lib/setup-checklist";
import { FINISH_SETUP } from "./welcome-copy";

/// A quiet sidebar entry back into the welcome, shown only while a required
/// setup row is broken and nothing is being captured.
export function FinishSetupEntry() {
  const broken = brokenRequiredRows(useSetupChecklist());
  const capturing = useAppStore((s) => s.liveTranscriptionActive || s.dictationSessionId !== null);
  const setWelcomeVisibility = useAppStore((s) => s.setWelcomeVisibility);
  if (broken === 0 || capturing) return null;

  return (
    <button
      type="button"
      className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-xs text-muted-foreground transition-colors hover:bg-sidebar-accent/50 hover:text-foreground"
      onClick={() => setWelcomeVisibility("open")}
    >
      <CircleAlert className="size-3.5 shrink-0 text-destructive" aria-hidden />
      {FINISH_SETUP(broken)}
    </button>
  );
}
