import { Loader2, Mic, Speaker } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { LevelMeter } from "@/components/LevelMeter";
import { Notice } from "@/components/Notice";
import { PRESENCE_DOT } from "@/components/presence-dot";
import { useCaptureLevels } from "@/hooks/useCaptureLevels";
import type { PresenceActionKind, ShellPresence } from "@/lib/tauri";
import { cn, isWindows } from "@/lib/utils";
import { openPrivacyPane } from "@/lib/os-permissions";
import {
  HELPER_STEP,
  OPEN_SYSTEM_SETTINGS,
  OPEN_WINDOWS_SETTINGS,
} from "@/components/welcome/welcome-copy";
import {
  BACKGROUND_CATCHING_UP,
  backgroundDownloading,
  DIAGNOSTICS_LINK,
  MIC_FALLBACK_LABEL,
  rewindReady,
  SYSTEM_SOUND_LABEL,
} from "./status-card-copy";

export type StatusCardDestination = "audio" | "diagnostics";

/// The title-bar status card: what the mic is doing, whether anything is
/// being saved, any background work, and the one action a problem needs.
/// The status words are the presence payload's; this only lays them out.
export function StatusCard({
  presence,
  onOpenSettings,
}: {
  presence: ShellPresence | null;
  onOpenSettings: (destination: StatusCardDestination) => void;
}) {
  return (
    <div className="w-80">
      {presence &&
        (presence.state === "needs_you" ? (
          <div className="p-2">
            <NeedsYou presence={presence} onOpenSettings={onOpenSettings} />
          </div>
        ) : (
          <div className="flex items-start gap-2.5 px-3.5 pt-3 pb-1">
            <span
              className={cn(
                "mt-1.5 size-2 shrink-0 rounded-full",
                PRESENCE_DOT[presence.state],
              )}
              aria-hidden
            />
            <div className="min-w-0">
              <p className="text-sm font-medium">{presence.title}</p>
              {presence.detail && (
                <p className="text-xs text-muted-foreground">{presence.detail}</p>
              )}
            </div>
          </div>
        ))}

      <div className="space-y-2.5 px-3.5 pt-2 pb-3">
        {presence && (
          <p className="text-xs text-muted-foreground">{presence.kept}</p>
        )}
        <BackgroundWork />
        <Levels showRewind={presence?.state === "rewind_on"} />
      </div>

      <button
        type="button"
        onClick={() => onOpenSettings("diagnostics")}
        className="w-full border-t px-3.5 py-2 text-left text-xs text-muted-foreground transition-colors duration-(--duration-state) ease-(--ease-state) hover:bg-muted/60 hover:text-foreground focus-visible:bg-muted/60 focus-visible:outline-none"
      >
        {DIAGNOSTICS_LINK}
      </button>
    </div>
  );
}

function NeedsYou({
  presence,
  onOpenSettings,
}: {
  presence: ShellPresence;
  onOpenSettings: (destination: StatusCardDestination) => void;
}) {
  const autoSetup = useAppStore((s) => s.autoSetup);
  const engineError = useAppStore((s) => s.engineError);
  const captureError = useAppStore((s) => s.captureStatus?.error_message ?? null);
  const micDenied = useAppStore((s) => s.osPermissions?.microphone === "Denied");
  const action = presence.action;

  // Audio settings can't fix a mic the OS has turned off: link to the OS
  // privacy page instead.
  if (action?.kind === "open_audio_settings" && micDenied) {
    return (
      <Notice
        tone="error"
        title={presence.title}
        body={HELPER_STEP}
        action={{
          label: isWindows ? OPEN_WINDOWS_SETTINGS : OPEN_SYSTEM_SETTINGS,
          run: () => openPrivacyPane("Microphone"),
        }}
        details={captureError}
      />
    );
  }

  const run: Record<PresenceActionKind, () => Promise<void>> = {
    // autoSetup records its own failure in enginePhase/engineError.
    retry_speech: () => autoSetup({ retry: true }).catch(() => {}),
    open_audio_settings: async () => onOpenSettings("audio"),
  };
  const details: Record<PresenceActionKind, string | null> = {
    retry_speech: engineError,
    open_audio_settings: captureError,
  };

  return (
    <Notice
      tone="error"
      title={presence.title}
      body={presence.detail ?? undefined}
      action={action ? { label: action.label, run: run[action.kind] } : undefined}
      details={action ? details[action.kind] : null}
    />
  );
}

function BackgroundWork() {
  const downloadPercent = useAppStore((s) =>
    s.enginePhase === "downloading"
      ? Math.round(s.modelDownloadProgress ?? 0)
      : null,
  );
  const catchingUp = useAppStore((s) => s.backfillActive);
  const line =
    downloadPercent !== null
      ? backgroundDownloading(downloadPercent)
      : catchingUp
        ? BACKGROUND_CATCHING_UP
        : null;
  if (!line) return null;
  return (
    <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
      <Loader2 className="size-3 shrink-0 animate-spin motion-reduce:animate-none" aria-hidden />
      {line}
    </p>
  );
}

function Levels({ showRewind }: { showRewind: boolean }) {
  const levels = useCaptureLevels();
  const captureSource = useAppStore((s) => s.settings.captureSource);
  const micActive = useAppStore((s) => s.captureStatus?.mic_active ?? false);
  const systemActive = useAppStore(
    (s) => s.captureStatus?.system_audio_active ?? false,
  );
  const micName = useAppStore((s) => {
    const id = s.settings.selectedMicDeviceId;
    if (!id) return null;
    return (
      s.devices.find((d) => d.id === id) ?? s.devices.find((d) => d.name === id)
    )?.name ?? null;
  });
  const rewindSeconds = useAppStore((s) =>
    Math.floor(
      Math.max(
        s.bufferInfo?.mic?.available_seconds ?? 0,
        s.bufferInfo?.system?.available_seconds ?? 0,
      ),
    ),
  );

  return (
    <div className="space-y-1.5">
      {captureSource !== "SystemOnly" && (
        <LevelMeter
          label={micName ?? MIC_FALLBACK_LABEL}
          rms={levels.mic}
          Icon={Mic}
          active={micActive}
        />
      )}
      {captureSource !== "MicOnly" && (
        <LevelMeter
          label={SYSTEM_SOUND_LABEL}
          rms={levels.system}
          Icon={Speaker}
          active={systemActive}
        />
      )}
      {showRewind && rewindSeconds > 0 && (
        <p className="text-2xs text-muted-foreground tabular-nums">
          {rewindReady(rewindSeconds)}
        </p>
      )}
    </div>
  );
}
