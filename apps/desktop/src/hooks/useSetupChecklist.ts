import { useMemo } from "react";
import { useAppStore } from "@/stores/appStore";
import { isMac, isWindows } from "@/lib/utils";
import {
  deriveSetupChecklist,
  type Platform,
  type SetupRow,
} from "@/lib/setup-checklist";

const PLATFORM: Platform = isMac ? "macos" : isWindows ? "windows" : "other";

/// The welcome checklist's rows, derived from live state. `micHeard` is the
/// caller's in-memory mic test result.
export function useSetupChecklist(micHeard = false): SetupRow[] {
  const enginePhase = useAppStore((s) => s.enginePhase);
  const micPermission = useAppStore((s) => s.osPermissions?.microphone ?? "Unavailable");
  const accessibility = useAppStore((s) => s.osPermissions?.accessibility ?? "Unavailable");
  const automation = useAppStore((s) => s.osPermissions?.automation ?? "Unavailable");
  const systemAudio = useAppStore((s) => s.screenCapturePermission ?? "Unavailable");
  const captureSource = useAppStore((s) => s.settings.captureSource);
  const pastes = useAppStore(
    (s) =>
      s.settings.dictation.enabled &&
      s.settings.dictation.slots.some((slot) => (slot.outputAction ?? "paste") === "paste"),
  );
  const pasteBlocked = useAppStore((s) => s.pasteBlocked);
  const hasDictated = useAppStore((s) => s.dictationHistory.length > 0);
  const aiConnected = useAppStore((s) => s.settings.aiConfig.providers.some((p) => p.enabled));
  const syncEnabled = useAppStore((s) => s.syncConfig.syncEnabled);

  return useMemo(
    () =>
      deriveSetupChecklist({
        platform: PLATFORM,
        enginePhase,
        micPermission,
        micHeard,
        captureSource,
        systemAudio,
        hasDictated,
        pastes,
        accessibility,
        automation,
        pasteBlocked,
        aiConnected,
        syncEnabled,
      }),
    [
      enginePhase,
      micPermission,
      micHeard,
      captureSource,
      systemAudio,
      hasDictated,
      pastes,
      accessibility,
      automation,
      pasteBlocked,
      aiConnected,
      syncEnabled,
    ],
  );
}
