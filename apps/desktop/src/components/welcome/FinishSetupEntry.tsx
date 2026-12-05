import { useAppStore } from "@/stores/appStore";
import { useSetupChecklist } from "@/hooks/useSetupChecklist";
import { blockedRows } from "@/lib/setup-checklist";
import { FINISH_SETUP, FINISH_SETUP_LABEL } from "./welcome-copy";

/// A quiet sidebar entry back into setup, at the first step with something
/// off. Shown only while something is off and nothing is being captured.
export function FinishSetupEntry() {
  const broken = blockedRows(useSetupChecklist());
  const capturing = useAppStore((s) => s.liveTranscriptionActive || s.dictationSessionId !== null);
  const setWelcomeVisibility = useAppStore((s) => s.setWelcomeVisibility);
  if (broken === 0 || capturing) return null;

  return (
    <button
      type="button"
      aria-label={FINISH_SETUP_LABEL(broken)}
      className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-xs transition-colors hover:bg-sidebar-accent/50"
      onClick={() => setWelcomeVisibility("open-at-blocked")}
    >
      <span>{FINISH_SETUP}</span>
      <span className="ml-auto text-muted-foreground tabular-nums">{broken}</span>
    </button>
  );
}
