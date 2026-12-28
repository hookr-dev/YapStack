import type { ElementType } from "react";
import { History, Loader2, Mic, Speaker } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Notice } from "@/components/Notice";
import { PRESENCE_DOT } from "@/components/presence-dot";
import { useCaptureLevelHistory } from "@/hooks/useCaptureLevels";
import type { PresenceActionKind, ShellPresence } from "@/lib/tauri";
import { cn, isWindows } from "@/lib/utils";
import { openPrivacyPane } from "@/lib/os-permissions";
import {
  HELPER_STEP,
  OPEN_SYSTEM_SETTINGS,
  OPEN_WINDOWS_SETTINGS,
} from "@/components/welcome/welcome-copy";
import { rewindKeeping } from "@/lib/rewind-copy";
import {
  BACKGROUND_CATCHING_UP,
  backgroundDownloading,
  DIAGNOSTICS_LINK,
  MIC_FALLBACK_LABEL,
  REWIND_LABEL,
  rewindFill,
  SYSTEM_SOUND_LABEL,
} from "./status-card-copy";

export type StatusCardDestination = "audio" | "diagnostics";

/// Bars in each source's trace: 5.6 s of history at the 100 ms poll.
const TRACE_LENGTH = 56;

/// How a trace is inked: amber only while capture is in progress, neutral ink
/// while Rewind listens (green is for the status dot alone), faint when the
/// source isn't capturing.
type TraceTone = "capture" | "live" | "off";

/// The title-bar status card: one status line, a live trace per source, how
/// much Rewind holds, any background work, and the one action a problem
/// needs. The status words are the presence payload's; this only lays them
/// out.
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
          <StatusLine presence={presence} />
        ))}

      <div className="space-y-3 px-3.5 pt-2.5 pb-3">
        <Signals presence={presence} />
        <BackgroundWork />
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

/// The dot and the presence words. Ready also says what Rewind is keeping,
/// at the length set in Settings.
function StatusLine({ presence }: { presence: ShellPresence }) {
  const bufferSeconds = useAppStore((s) => s.settings.bufferMaxSeconds);
  return (
    <div className="px-3.5 pt-3 pb-1">
      <div className="flex items-center gap-2">
        <span
          className={cn(
            "size-2 shrink-0 rounded-full",
            PRESENCE_DOT[presence.state],
          )}
          aria-hidden
        />
        <p className="min-w-0 truncate text-sm">
          <span className="font-medium">{presence.title}</span>
          {presence.detail && (
            <span className="text-muted-foreground"> · {presence.detail}</span>
          )}
        </p>
      </div>
      {presence.state === "rewind_on" && (
        <p className="mt-0.5 pl-4 text-xs text-muted-foreground">
          {rewindKeeping(bufferSeconds)}
        </p>
      )}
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

/// One block per captured source, then Rewind's fill while it's on: a label
/// line over the drawn signal.
function Signals({ presence }: { presence: ShellPresence | null }) {
  const history = useCaptureLevelHistory(TRACE_LENGTH);
  const captureSource = useAppStore((s) => s.settings.captureSource);
  const micActive = useAppStore((s) => s.captureStatus?.mic_active ?? false);
  const systemActive = useAppStore(
    (s) => s.captureStatus?.system_audio_active ?? false,
  );
  // The mic actually recording comes first: it differs from the saved choice
  // when that couldn't be opened and the system default is in use.
  const micName = useAppStore((s) => {
    const bound = s.captureStatus?.mic_device_name;
    if (bound) return bound;
    const id = s.settings.selectedMicDeviceId;
    if (!id) return null;
    return (
      s.devices.find((d) => d.id === id) ?? s.devices.find((d) => d.name === id)
    )?.name ?? null;
  });
  // The fuller ring is what Rewind can reach back over; whole seconds keep
  // this from re-rendering on every buffer tick.
  const rewindSeconds = useAppStore((s) =>
    Math.floor(
      Math.max(
        s.bufferInfo?.mic?.available_seconds ?? 0,
        s.bufferInfo?.system?.available_seconds ?? 0,
      ),
    ),
  );
  const rewindCapacity = useAppStore((s) =>
    Math.max(
      s.bufferInfo?.mic?.capacity_seconds ?? 0,
      s.bufferInfo?.system?.capacity_seconds ?? 0,
    ),
  );

  const liveTone: TraceTone = presence?.state === "capture" ? "capture" : "live";
  const showRewind = presence?.state === "rewind_on" && rewindCapacity > 0;

  return (
    <div className="space-y-3">
      {captureSource !== "SystemOnly" && (
        <SourceRow
          label={micName ?? MIC_FALLBACK_LABEL}
          Icon={Mic}
          levels={history.mic}
          tone={micActive ? liveTone : "off"}
        />
      )}
      {captureSource !== "MicOnly" && (
        <SourceRow
          label={SYSTEM_SOUND_LABEL}
          Icon={Speaker}
          levels={history.system}
          tone={systemActive ? liveTone : "off"}
        />
      )}
      {showRewind && (
        <RewindRow seconds={rewindSeconds} capacity={rewindCapacity} />
      )}
    </div>
  );
}

/// RMS for speech sits around 0.01–0.5; a square-root curve lifts quiet
/// speech so the trace moves visibly for a normal voice.
const toFraction = (rms: number) => Math.min(1, Math.sqrt(rms) * 1.4);

const TRACE_INK: Record<TraceTone, string> = {
  capture: "bg-capture",
  live: "bg-listening",
  off: "bg-muted-foreground/25",
};

function SignalLabel({
  Icon,
  label,
  on,
  aside,
}: {
  Icon: ElementType;
  label: string;
  on: boolean;
  aside?: string;
}) {
  return (
    <div className="flex items-center gap-2 text-xs">
      <Icon
        className={cn(
          "size-3.5 shrink-0",
          on ? "text-foreground" : "text-muted-foreground/60",
        )}
        aria-hidden
      />
      <span
        className={cn(
          "min-w-0 flex-1 truncate",
          on ? "text-foreground" : "text-muted-foreground",
        )}
      >
        {label}
      </span>
      {aside && (
        <span className="shrink-0 text-2xs text-muted-foreground tabular-nums">
          {aside}
        </span>
      )}
    </div>
  );
}

function SourceRow({
  label,
  Icon,
  levels,
  tone,
}: {
  label: string;
  Icon: ElementType;
  levels: number[];
  tone: TraceTone;
}) {
  const on = tone !== "off";
  const fractions = levels.map((l) => (on ? toFraction(l) : 0));
  const now = fractions[fractions.length - 1] ?? 0;
  return (
    <div className="space-y-1.5">
      <SignalLabel Icon={Icon} label={label} on={on} />
      <div
        role="meter"
        aria-label={`${label} level`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(now * 100)}
        className="h-6"
      >
        {/* Rolling trace, newest on the right, fading out to the left. */}
        <div className="flex h-full items-center gap-0.5 mask-l-from-50% motion-reduce:hidden">
          {fractions.map((f, i) => (
            <span
              key={i}
              className={cn("min-w-px flex-1 rounded-full", TRACE_INK[tone])}
              style={{ height: `${Math.max(10, f * 100)}%` }}
            />
          ))}
        </div>
        {/* Reduced motion: a still bar holding the current level. */}
        <div className="hidden h-full items-center motion-reduce:flex">
          <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
            <div
              className={cn("h-full rounded-full", TRACE_INK[tone])}
              style={{ width: `${now * 100}%` }}
            />
          </div>
        </div>
      </div>
    </div>
  );
}

function RewindRow({ seconds, capacity }: { seconds: number; capacity: number }) {
  const fraction = Math.min(1, seconds / capacity);
  const fill = rewindFill(seconds, capacity);
  return (
    <div className="space-y-2">
      <SignalLabel Icon={History} label={REWIND_LABEL} on aside={fill} />
      <div
        role="meter"
        aria-label={REWIND_LABEL}
        aria-valuemin={0}
        aria-valuemax={Math.round(capacity)}
        aria-valuenow={Math.floor(seconds)}
        aria-valuetext={fill}
        className="h-1 overflow-hidden rounded-full bg-muted"
      >
        <div
          className="h-full rounded-full bg-listening transition-[width] duration-(--duration-state) ease-(--ease-state)"
          style={{ width: `${fraction * 100}%` }}
        />
      </div>
    </div>
  );
}
