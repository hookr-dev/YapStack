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
  const micActive = useAppStore((s) => s.captureStatus?.mic_active ?? false);
  const systemActive = useAppStore((s) => s.captureStatus?.system_audio_active ?? false);
  const captureSource = useAppStore((s) => s.settings.captureSource);
  const hasDictated = useAppStore((s) => s.dictationHistory.length > 0);
  const aiConnected = useAppStore((s) => s.settings.aiConfig.providers.some((p) => p.enabled));
  const syncEnabled = useAppStore((s) => s.syncConfig.syncEnabled);

  return useMemo(
    () =>
      deriveSetupChecklist({
        platform: PLATFORM,
        enginePhase,
        micPermission: micActive ? "Granted" : "Unavailable",
        micHeard,
        captureSource,
        systemAudio: systemActive ? "Granted" : "Unavailable",
        hasDictated,
        aiConnected,
        syncEnabled,
      }),
    [enginePhase, micActive, micHeard, captureSource, systemActive, hasDictated, aiConnected, syncEnabled],
  );
}
