import { useEffect, useState, type ReactNode } from "react";
import { Copy, Mic, Speaker } from "lucide-react";
import { toast } from "sonner";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { LevelMeter } from "@/components/LevelMeter";
import { LogsPanel } from "@/components/LogsPanel";
import { RecordingLog } from "@/components/settings/RecordingLog";
import { DETAILS_COPIED, DETAILS_COPY_FAILED } from "@/components/Notice";
import { useCaptureLevels } from "@/hooks/useCaptureLevels";
import { usePreparingModel } from "@/hooks/usePreparingModel";
import { useShellPresence } from "@/hooks/useShellPresence";
import { accelDisplayLabel } from "@/lib/accel";
import {
  enginePhaseLine,
  formatDebugReport,
  MODEL_LABEL,
  modelDirName,
} from "@/lib/debug-report";
import { commands } from "@/lib/tauri";
import type { LiveTranscriptionStatus, RingBufferInfoDto } from "@/lib/tauri";
import { formatBytes, formatElapsed, SOURCE_LABELS_FULL } from "@/lib/utils";

/// Settings › Advanced › Diagnostics: what the status popover used to show,
/// in engineering words, for support.
export function Diagnostics() {
  const presence = useShellPresence();
  const preparingModel = usePreparingModel();
  const enginePhase = useAppStore((s) => s.enginePhase);
  const engineError = useAppStore((s) => s.engineError);
  const modelDownloadProgress = useAppStore((s) => s.modelDownloadProgress);
  const bufferInfo = useAppStore((s) => s.bufferInfo);
  const captureStatus = useAppStore((s) => s.captureStatus);
  const captureSource = useAppStore((s) => s.settings.captureSource);
  const selectedMicDeviceId = useAppStore((s) => s.settings.selectedMicDeviceId);
  const devices = useAppStore((s) => s.devices);
  const selectedEngine = useAppStore((s) => s.settings.selectedEngine);
  const diarizationEnabled = useAppStore((s) => s.settings.diarizationEnabled);
  const loadedEngineInfo = useAppStore((s) => s.loadedEngineInfo);
  const liveActive = useAppStore((s) => s.liveTranscriptionActive);
  const livePhase = useAppStore((s) => s.livePhase);
  const backfillActive = useAppStore((s) => s.backfillActive);
  const activeSessionId = useAppStore((s) => s.activeSessionId);
  const activeSessionStartTime = useAppStore((s) => s.activeSessionStartTime);
  const segmentCount = useAppStore((s) => s.activeSessionSegments.length);

  const levels = useCaptureLevels();
  const [liveStatus, setLiveStatus] = useState<LiveTranscriptionStatus | null>(
    null,
  );
  const [now, setNow] = useState(Date.now());

  useEffect(() => {
    let cancelled = false;
    const statusTimer = window.setInterval(async () => {
      try {
        const r = await commands.getLiveTranscriptionStatus("session");
        if (!cancelled && r.status === "ok") setLiveStatus(r.data);
      } catch {
        /* ignore */
      }
    }, 1000);
    const clockTimer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => {
      cancelled = true;
      window.clearInterval(statusTimer);
      window.clearInterval(clockTimer);
    };
  }, []);

  const deviceName = selectedMicDeviceId
    ? (devices.find((d) => d.id === selectedMicDeviceId) ??
        devices.find((d) => d.name === selectedMicDeviceId))?.name
    : null;
  const sourceLabel = SOURCE_LABELS_FULL[captureSource];
  const micActive = captureStatus?.mic_active ?? false;
  const systemActive = captureStatus?.system_audio_active ?? false;
  const elapsedMs = activeSessionStartTime
    ? Math.max(0, now - activeSessionStartTime)
    : 0;
  const phase = enginePhaseLine({
    enginePhase,
    preparingModel,
    engineError,
    modelDownloadProgress,
    captureStatus,
    liveActive,
  });

  const copyDebug = () => {
    const report = formatDebugReport({
      presence,
      enginePhase,
      preparingModel,
      engineError,
      modelDownloadProgress,
      captureStatus,
      selectedEngine,
      diarizationEnabled,
      loadedEngineInfo,
      sourceLabel,
      deviceName,
      bufferInfo,
      liveActive,
      livePhase,
      backfillActive,
      activeSessionId,
      elapsedMs,
      segmentCount,
      liveStatus,
    });
    navigator.clipboard
      .writeText(report)
      .then(() => toast.success(DETAILS_COPIED))
      .catch(() => toast.error(DETAILS_COPY_FAILED));
  };

  return (
    <section aria-labelledby="diagnostics-heading" className="space-y-4">
      <div className="flex items-start justify-between gap-4">
        <div className="space-y-0.5">
          <h3 id="diagnostics-heading" className="text-sm font-medium">
            Diagnostics
          </h3>
          <p className="text-xs text-muted-foreground">
            The technical view, for support. Copy it into a support message.
          </p>
        </div>
        <Button variant="outline" size="xs" onClick={copyDebug}>
          <Copy aria-hidden />
          Copy debug info
        </Button>
      </div>

      <div className="grid gap-x-8 gap-y-4 sm:grid-cols-2">
        <Group label="Speech">
          <Row
            label="Phase"
            value={`${phase.title} · ${phase.sub}`}
            title={phase.sub}
          />
          <Row
            label="Engine"
            value={`${selectedEngine} ${MODEL_LABEL}${
              selectedEngine === "Parakeet" && diarizationEnabled
                ? " + Diarization"
                : ""
            }`}
          />
          {loadedEngineInfo?.accel && (
            <Row
              label="Accelerator"
              value={accelDisplayLabel(
                loadedEngineInfo.accel,
                loadedEngineInfo.accelFallback,
                loadedEngineInfo.accelPartial,
              )}
              title={loadedEngineInfo.accelFallback ?? undefined}
            />
          )}
          {loadedEngineInfo?.modelDir && (
            <Row
              label="Model dir"
              value={modelDirName(loadedEngineInfo.modelDir) ?? "—"}
            />
          )}
        </Group>

        <Group label="Capture">
          <Row label="Source" value={sourceLabel} />
          {micActive && <Row label="Device" value={deviceName ?? "Default"} />}
          <div className="space-y-1 pt-1">
            <LevelMeter
              label="Mic"
              rms={levels.mic}
              Icon={Mic}
              active={micActive}
              showValue
            />
            <LevelMeter
              label="System"
              rms={levels.system}
              Icon={Speaker}
              active={systemActive}
              showValue
            />
          </div>
        </Group>

        <Group label="Audio memory">
          <BufferRow label="Microphone" info={bufferInfo?.mic ?? null} />
          <BufferRow label="System audio" info={bufferInfo?.system ?? null} />
        </Group>

        <Group label="Live session">
          <Row
            label="Phase"
            value={`${liveActive ? (livePhase ?? "—") : "inactive"}${
              backfillActive ? " · backfilling" : ""
            }`}
          />
          {liveActive && (
            <>
              <Row
                label="Elapsed"
                value={activeSessionStartTime ? formatElapsed(elapsedMs) : "—"}
              />
              <Row label="Segments" value={String(segmentCount)} />
              <Row
                label="Chunks"
                value={String(liveStatus?.chunks_processed ?? 0)}
              />
              <Row
                label="Audio processed"
                value={`${(liveStatus?.total_audio_seconds ?? 0).toFixed(1)}s`}
              />
              <Row
                label="Lag (live → real time)"
                value={
                  liveStatus?.lag_seconds == null
                    ? "—"
                    : `${liveStatus.lag_seconds.toFixed(1)}s`
                }
                strong={(liveStatus?.lag_seconds ?? 0) > 5}
              />
              {(liveStatus?.live_drain_backlog_chunks ?? 0) > 0 && (
                <Row
                  label="Live drain backlog"
                  value={`${liveStatus?.live_drain_backlog_chunks ?? 0}× · ${(
                    liveStatus?.live_drain_backlog_seconds ?? 0
                  ).toFixed(1)}s`}
                  strong
                />
              )}
              {activeSessionId && (
                <Row label="Session" value={activeSessionId.slice(0, 8)} />
              )}
            </>
          )}
        </Group>
      </div>

      <RecordingLog />

      <div className="space-y-2">
        <h4 className="text-xs font-medium text-muted-foreground">Logs</h4>
        <div className="overflow-hidden rounded-md border">
          <LogsPanel />
        </div>
      </div>
    </section>
  );
}

function Group({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="space-y-1.5">
      <h4 className="text-xs font-medium text-muted-foreground">{label}</h4>
      {children}
    </div>
  );
}

function Row({
  label,
  value,
  title,
  strong = false,
}: {
  label: string;
  value: string;
  title?: string;
  strong?: boolean;
}) {
  return (
    <div className="flex items-baseline justify-between gap-3 text-2xs">
      <span className="text-muted-foreground">{label}</span>
      <span
        className={
          strong
            ? "truncate font-mono font-medium tabular-nums text-foreground"
            : "truncate font-mono tabular-nums text-foreground/80"
        }
        title={title}
      >
        {value}
      </span>
    </div>
  );
}

function BufferRow({
  label,
  info,
}: {
  label: string;
  info: RingBufferInfoDto | null;
}) {
  if (!info) {
    return <Row label={label} value="inactive" />;
  }
  const pct =
    info.capacity_seconds > 0
      ? (info.available_seconds / info.capacity_seconds) * 100
      : 0;
  // The ring buffer stores f32 samples, 4 bytes each.
  const memBytes = info.capacity_samples * 4;
  return (
    <div className="space-y-1">
      <Row
        label={label}
        value={`${info.available_seconds.toFixed(1)}s / ${Math.floor(
          info.capacity_seconds,
        )}s`}
      />
      <Progress value={pct} className="h-1" />
      <p className="font-mono text-2xs tabular-nums text-muted-foreground">
        {(info.sample_rate / 1000).toFixed(1)}kHz · {info.channels}ch ·{" "}
        {formatBytes(memBytes)}
      </p>
    </div>
  );
}
