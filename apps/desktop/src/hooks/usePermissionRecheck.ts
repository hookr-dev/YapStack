import { useEffect } from "react";
import { useAppStore } from "@/stores/appStore";

/// Re-reads OS permissions when the window regains focus (someone coming back
/// from System Settings) and when capture opens the mic or reports a new
/// error. A turned-off mic shows up as soon as capture fails, and Windows,
/// which reads the mic from capture, updates once capture opens it. No timer
/// polling.
export function usePermissionRecheck() {
  const refreshPermissions = useAppStore((s) => s.refreshPermissions);
  const captureError = useAppStore((s) => s.captureStatus?.error_message ?? null);
  const micActive = useAppStore((s) => s.captureStatus?.mic_active ?? false);

  useEffect(() => {
    void refreshPermissions();
  }, [refreshPermissions, captureError, micActive]);

  useEffect(() => {
    const onFocus = () => void refreshPermissions();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refreshPermissions]);
}
