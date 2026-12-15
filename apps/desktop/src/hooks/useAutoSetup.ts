import { useEffect, useRef } from "react";
import { useAppStore } from "@/stores/appStore";
import { trackAppLaunched } from "@/lib/analytics";
import { backfillChatContextModelRefs } from "@/lib/db";
import { log } from "@/lib/logger";

/** Runs one-time engine initialization (capture start, model load, transcription init). Mounted in AppLayout. */
export function useAutoSetup() {
  const autoSetup = useAppStore((s) => s.autoSetup);
  const ran = useRef(false);

  useEffect(() => {
    if (ran.current) return;
    ran.current = true;
    void finishChatOverrideBackfill();
    autoSetup().then(() => {
      const { settings } = useAppStore.getState();
      trackAppLaunched({
        capture_source: settings.captureSource,
        dictation_enabled: settings.dictation.enabled ? 1 : 0,
        dictation_slot_count: settings.dictation.slots.length,
        theme: settings.theme,
        ai_connection_count: settings.aiConfig.providers.length,
      });
    });
  }, [autoSetup]);
}

/**
 * The v35 settings migration leaves a keyless Profile → reference map for the
 * per-chat overrides in SQLite. Translate them, then drop the map. A failure
 * keeps the map, so the next launch retries.
 */
async function finishChatOverrideBackfill() {
  const refs = useAppStore.getState().settings.chatOverrideBackfill;
  if (!refs) return;
  try {
    await backfillChatContextModelRefs(refs);
    useAppStore.getState().updateSettings({ chatOverrideBackfill: undefined });
  } catch (e) {
    log.error(`chat override backfill failed: ${e instanceof Error ? e.message : String(e)}`, "ai");
  }
}
