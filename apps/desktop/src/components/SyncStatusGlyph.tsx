import { useEffect, useState, useSyncExternalStore } from "react";
import {
  Cloud,
  CloudCheck,
  CloudAlert,
  CloudOff,
  MonitorSmartphone,
  RefreshCw,
} from "lucide-react";
import { toast } from "sonner";
import { useAppStore } from "@/stores/appStore";
import { isCommandNotFound, pendingPeerDevices } from "@/lib/sync";
import {
  deriveSyncDisplay,
  type SyncDisplayIcon,
  type SyncDisplayTone,
} from "@/lib/syncDisplay";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

/**
 * App-wide ambient sync indicator that lives on the sidebar Settings row. It is
 * a *pure projection* of {@link deriveSyncDisplay} (plan §3: "recompute from
 * live status; never latch") — it derives NOTHING locally, so it can never
 * disagree with the Settings → Sync badge that renders from the same helper.
 *
 * Owns a light app-wide poll (§4): the T024 Sync-tab poll only runs while that
 * tab is open, but the glyph must stay live everywhere. Renders nothing until
 * the user has engaged sync, and self-disables on no-sync builds where the
 * `sync_status` command doesn't exist.
 */
export function SyncStatusGlyph() {
  const syncStatus = useAppStore((s) => s.syncStatus);
  const relayConn = useAppStore((s) => s.relayConn);
  const email = useAppStore((s) => s.syncConfig.email);
  const syncEnabled = useAppStore((s) => s.syncConfig.syncEnabled);
  const setSettingsRequest = useAppStore((s) => s.setSettingsRequest);
  const navigateTo = useAppStore((s) => s.navigateTo);

  const signedIn = email != null;
  // "Engaged" = the user has ever signed in OR turned on sync. A user who never
  // touched sync (and every no-sync build) never engages, so there is no dead
  // cloud icon and no poll for them.
  const engaged = signedIn || syncEnabled;

  const available = useAmbientSyncPoll(engaged);

  const openSyncSettings = () => {
    setSettingsRequest("sync");
    navigateTo("settings");
  };

  // A device requesting access is time-sensitive — someone is sitting at it, waiting —
  // and the request otherwise only shows inside Settings → Sync. Raise it wherever the
  // user is, once per count increase, with a jump straight to the approval.
  const pendingPeers = pendingPeerDevices(syncStatus).length;
  useEffect(() => {
    if (!engaged || pendingPeers === 0) return;
    toast("A new device is requesting access", {
      id: "sync-device-approval",
      description: "Approve only if you just signed in there.",
      duration: Infinity,
      action: { label: "Review", onClick: openSyncSettings },
    });
    return () => {
      toast.dismiss("sync-device-approval");
    };
    // Re-fire only when the COUNT changes (a second request while one is showing).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [engaged, pendingPeers]);

  if (!engaged || !available) return null;

  const display = deriveSyncDisplay({
    conn: relayConn,
    status: syncStatus,
    signedIn,
    syncEnabled,
  });

  // The `engaged` gate above admits a signed-in device whose sync is turned off; that
  // derives "off", and the glyph shows nothing for it (the Sync page owns that state).
  if (display.state === "off") return null;

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          onClick={openSyncSettings}
          aria-label={display.tooltip ?? display.label}
          className="flex shrink-0 items-center rounded-md p-1.5 text-muted-foreground transition-all duration-150 hover:bg-sidebar-accent/50 hover:text-foreground"
        >
          <SyncGlyphIcon
            icon={display.icon}
            tone={display.tone}
            motion={display.motion}
          />
        </button>
      </TooltipTrigger>
      <TooltipContent>{display.tooltip ?? display.label}</TooltipContent>
    </Tooltip>
  );
}

/** Tone → token class, mirroring the Sync-tab status line (T027) exactly so the
 *  two surfaces read identically. */
const TONE_CLASS: Record<SyncDisplayTone, string> = {
  muted: "text-muted-foreground",
  active: "text-primary",
  attention: "text-foreground",
  destructive: "text-destructive",
};

/**
 * The single agreed lucide icon map (plan §3). `CloudCheck` / `CloudAlert` both
 * exist in our lucide-react (0.563) so no composition is needed there; only
 * `cloud-dot` composes a base `Cloud` with a tiny tone-colored dot for the
 * idle-with-backlog state.
 */
export function SyncGlyphIcon({
  icon,
  tone,
  motion,
  className,
}: {
  icon: SyncDisplayIcon;
  tone: SyncDisplayTone;
  motion: boolean;
  className?: string;
}) {
  const toneClass = TONE_CLASS[tone];
  const size = cn("size-3.5 shrink-0", className);
  const reducedMotion = usePrefersReducedMotion();

  switch (icon) {
    case "cloud":
      return <Cloud className={cn(size, toneClass)} aria-hidden />;
    case "cloud-check":
      return <CloudCheck className={cn(size, toneClass)} aria-hidden />;
    case "cloud-alert":
      return <CloudAlert className={cn(size, toneClass)} aria-hidden />;
    case "cloud-off":
      return <CloudOff className={cn(size, toneClass)} aria-hidden />;
    case "device-alert":
      return <MonitorSmartphone className={cn(size, toneClass)} aria-hidden />;
    case "refresh":
      // One calm turn every 2s, linear so the speed never pulses. `motion` comes from
      // deriveSyncDisplay and is true only while data is moving; every other state is
      // still. Reduce Motion keeps it still too, and the status text says it instead.
      return (
        <RefreshCw
          className={cn(
            size,
            toneClass,
            motion &&
              !reducedMotion &&
              "animate-spin [animation-duration:2s] motion-reduce:animate-none",
          )}
          aria-hidden
        />
      );
    case "cloud-dot":
      return (
        <span className={cn("relative inline-flex", toneClass)} aria-hidden>
          <Cloud className={size} />
          <span className="absolute -right-0.5 -top-0.5 h-1.5 w-1.5 rounded-full bg-current" />
        </span>
      );
  }
}

const REDUCED_MOTION = "(prefers-reduced-motion: reduce)";

function subscribeReducedMotion(onChange: () => void): () => void {
  if (typeof window.matchMedia !== "function") return () => {};
  const query = window.matchMedia(REDUCED_MOTION);
  query.addEventListener("change", onChange);
  return () => query.removeEventListener("change", onChange);
}

/** Live Reduce Motion setting; follows the system setting as it changes. */
function usePrefersReducedMotion(): boolean {
  return useSyncExternalStore(subscribeReducedMotion, () =>
    typeof window.matchMedia === "function" && window.matchMedia(REDUCED_MOTION).matches,
  );
}

/**
 * Light app-wide poll for the ambient glyph. Returns whether sync is available
 * on this build; `false` permanently once we learn the `sync_status` command
 * isn't registered.
 *
 * No-sync-build guard (§4, critical): in a plain `tauri dev` (no `-f sync`) build
 * the command is unregistered and Tauri v2 rejects with `"Command sync_status not
 * found"`. `refreshSyncStatus` parks that rejection verbatim in `lastError`, so we
 * read the signal back off the store through the SAME `isCommandNotFound` full-equality
 * rule the Sync tab uses — never a substring test, which would mistake a real failure
 * raised *by* a registered command for "feature absent". We detect it once and stop for
 * good, so we never hot-loop or console-spam. Any *other* failure means the command
 * exists but failed at runtime (network/auth); the store surfaces it verbatim and we
 * keep polling.
 */
function useAmbientSyncPoll(engaged: boolean): boolean {
  const refreshSyncStatus = useAppStore((s) => s.refreshSyncStatus);
  const [available, setAvailable] = useState(true);

  useEffect(() => {
    if (!engaged) return;

    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const schedule = () => {
      const s = useAppStore.getState().syncStatus;
      const active =
        s?.phase === "syncing" ||
        s?.phase === "catching_up" ||
        (s != null && s.audioUploadOutstanding > s.audioBackfillOutstanding);
      timer = setTimeout(tick, active ? 2000 : 5000);
    };

    const tick = async () => {
      if (cancelled) return;
      await refreshSyncStatus();
      if (cancelled) return;

      const s = useAppStore.getState().syncStatus;
      if (s?.phase === "error" && isCommandNotFound(s.lastError, "sync_status")) {
        setAvailable(false);
        return; // never reschedule — permanently off for this session
      }

      schedule();
    };

    void tick();
    return () => {
      cancelled = true;
      if (timer) clearTimeout(timer);
    };
  }, [engaged, refreshSyncStatus]);

  return available;
}
