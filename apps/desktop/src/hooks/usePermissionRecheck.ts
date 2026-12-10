import { useEffect } from "react";
import { useAppStore } from "@/stores/appStore";

/// Re-reads OS permissions when the window regains focus (someone coming back
/// from System Settings) and when capture reports a new error, so a turned-off
/// mic shows up as soon as capture fails. No timer polling.
export function usePermissionRecheck() {
  const refreshPermissions = useAppStore((s) => s.refreshPermissions);
  const captureError = useAppStore((s) => s.captureStatus?.error_message ?? null);

  useEffect(() => {
    void refreshPermissions();
  }, [refreshPermissions, captureError]);

  useEffect(() => {
    const onFocus = () => void refreshPermissions();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refreshPermissions]);
}
