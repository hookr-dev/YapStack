import type {
  CaptureStatusDto,
  LiveTranscriptionStatus,
  ShellPresence,
} from "@/lib/tauri";
import type { useAppStore } from "@/stores/appStore";
import { formatElapsed } from "@/lib/utils";
import {
  PREPARING_MODEL_DETAIL,
  PREPARING_MODEL_TITLE,
} from "@/hooks/usePreparingModel";

type AppState = ReturnType<typeof useAppStore.getState>;

export interface DebugReportInput {
  presence: ShellPresence | null;
  enginePhase: AppState["enginePhase"];
  preparingModel: boolean;
  engineError: string | null;
  modelDownloadProgress: number | null;
  captureStatus: CaptureStatusDto | null;
  selectedEngine: string;
  diarizationEnabled: boolean;
  loadedEngineInfo: AppState["loadedEngineInfo"];
  sourceLabel: string;
  deviceName: string | null | undefined;
  bufferInfo: AppState["bufferInfo"];
  liveActive: boolean;
  livePhase: string | null;
  backfillActive: boolean;
  activeSessionId: string | null;
  elapsedMs: number;
  segmentCount: number;
  liveStatus: LiveTranscriptionStatus | null;
}

/// The engine-level phase in engineering words. Diagnostics only; the user
/// facing status is the presence payload's words.
export function enginePhaseLine(
  input: Pick<
    DebugReportInput,
    | "enginePhase"
    | "preparingModel"
    | "engineError"
    | "modelDownloadProgress"
    | "captureStatus"
    | "liveActive"
  >,
): { title: string; sub: string } {
  const { enginePhase, preparingModel, engineError, captureStatus } = input;
  if (enginePhase === "downloading") {
    return {
      title: "Downloading model",
      sub: `${Math.round(input.modelDownloadProgress ?? 0)}%`,
    };
  }
  if (enginePhase === "initializing") {
    return preparingModel
      ? { title: PREPARING_MODEL_TITLE, sub: PREPARING_MODEL_DETAIL }
      : { title: "Loading engine", sub: "Preparing transcription runtime" };
  }
  if (enginePhase === "error") {
    return { title: "Engine error", sub: engineError ?? "Unknown" };
  }
  if (enginePhase === "ready") {
    if (captureStatus?.state === "Capturing") {
      return {
        title: "Rewind on",
        sub: input.liveActive ? "Live transcription active" : "Capturing audio",
      };
    }
    if (captureStatus?.state === "Error") {
      return {
        title: "Capture error",
        sub: captureStatus.error_message ?? "Unknown capture fault",
      };
    }
    return { title: "Ready", sub: "Engine loaded, not capturing" };
  }
  return { title: "Setting up", sub: "Initializing…" };
}

/// The trailing directory of the loaded model, e.g. `parakeet-tdt-v3-int8`.
export function modelDirName(modelDir: string): string | undefined {
  return modelDir.split(/[/\\]/).filter(Boolean).pop();
}

export const MODEL_LABEL = "TDT v3";

/// "Copy debug info". Support scripts read these lines, so every line here
/// stays; new lines are only ever added (`debug-report.test.ts` pins this).
export function formatDebugReport(input: DebugReportInput): string {
  const {
    presence,
    engineError,
    captureStatus,
    selectedEngine,
    diarizationEnabled,
    loadedEngineInfo,
    bufferInfo,
    liveActive,
    livePhase,
    backfillActive,
    activeSessionId,
    liveStatus,
  } = input;
  const phase = enginePhaseLine(input);
  return [
    `Phase: ${phase.title} — ${phase.sub}`,
    presence
      ? `Status: ${presence.state} — ${presence.title}${
          presence.detail ? ` · ${presence.detail}` : ""
        } — ${presence.kept}`
      : `Status: n/a`,
    `Engine: ${selectedEngine} / ${MODEL_LABEL}${
      selectedEngine === "Parakeet" && diarizationEnabled
        ? " + Diarization"
        : ""
    }${
      loadedEngineInfo?.accel
        ? `   Accel: ${loadedEngineInfo.accel}${
            loadedEngineInfo.accelFallback
              ? ` [fallback: ${loadedEngineInfo.accelFallback}]`
              : ""
          }${loadedEngineInfo.accelPartial ? " [partial]" : ""}${
            loadedEngineInfo.modelDir
              ? ` (${modelDirName(loadedEngineInfo.modelDir)})`
              : ""
          }`
        : ""
    }`,
    `Capture source: ${input.sourceLabel}`,
    `Mic device: ${input.deviceName ?? "(default)"}`,
    `Mic active: ${captureStatus?.mic_active ?? false}   System active: ${
      captureStatus?.system_audio_active ?? false
    }`,
    ``,
    `Mic buffer: ${
      bufferInfo?.mic
        ? `${bufferInfo.mic.available_seconds.toFixed(1)}s / ${Math.floor(
            bufferInfo.mic.capacity_seconds,
          )}s @ ${bufferInfo.mic.sample_rate}Hz x${bufferInfo.mic.channels}`
        : "n/a"
    }`,
    `Sys buffer: ${
      bufferInfo?.system
        ? `${bufferInfo.system.available_seconds.toFixed(
            1,
          )}s / ${Math.floor(bufferInfo.system.capacity_seconds)}s @ ${bufferInfo.system.sample_rate}Hz x${bufferInfo.system.channels}`
        : "n/a"
    }`,
    ``,
    `Live: active=${liveActive} phase=${livePhase ?? "-"} backfill=${backfillActive}`,
    activeSessionId
      ? `Session: ${activeSessionId} (${formatElapsed(input.elapsedMs)}, ${input.segmentCount} segments)`
      : `Session: (none)`,
    liveStatus
      ? `Chunks: ${liveStatus.chunks_processed}   Audio: ${liveStatus.total_audio_seconds.toFixed(1)}s   Lag: ${
          liveStatus.lag_seconds == null
            ? "—"
            : `${liveStatus.lag_seconds.toFixed(1)}s`
        }   Drain backlog: ${liveStatus.live_drain_backlog_chunks}× / ${liveStatus.live_drain_backlog_seconds.toFixed(1)}s`
      : `Chunks: n/a`,
    engineError ? `Engine error: ${engineError}` : "",
    captureStatus?.error_message
      ? `Capture error: ${captureStatus.error_message}`
      : "",
  ]
    .filter(Boolean)
    .join("\n");
}
