import { useState, type ReactNode } from "react";
import { Download, Trash2 } from "lucide-react";
import { COREML_SWITCH_FAILED, useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { Notice } from "@/components/Notice";
import { accelDisplayLabel } from "@/lib/accel";
import type { ParakeetVariantDto } from "@/lib/tauri";
import { SettingRow } from "./SettingRow";
import { formatModelSize, recommendedModel } from "./speech-model";
import {
  DOWNLOAD_FAILED_TITLE,
  MODEL_ACTION_FAILED_BODY,
  MODEL_DELETE_FAILED_TITLE,
  MODEL_DOWNLOAD_FAILED_TITLE,
  SETUP_FAILED_BODY,
  SETUP_FAILED_TITLE,
  SPEECH_MODEL_HOST,
  SPEECH_MODEL_NAME,
  SWITCH_FAILED_BODY,
} from "./speech-copy";

interface ModelActionFailure {
  kind: "download" | "delete";
  variant: ParakeetVariantDto;
  message: string;
}

/// Settings › Advanced › Speech details: the speech model's setup failures,
/// its facts and its downloads.
export function SpeechDetails() {
  const selectedVariant = useAppStore((s) => s.settings.selectedParakeetVariant);
  const parakeetModels = useAppStore((s) => s.parakeetModels);
  const modelDownloadProgress = useAppStore((s) => s.modelDownloadProgress);
  const enginePhase = useAppStore((s) => s.enginePhase);
  const loadedEngineInfo = useAppStore((s) => s.loadedEngineInfo);
  const downloadParakeet = useAppStore((s) => s.downloadParakeetModel);
  const deleteParakeet = useAppStore((s) => s.deleteParakeetModel);
  const [downloadingVariant, setDownloadingVariant] =
    useState<ParakeetVariantDto | null>(null);
  const [failure, setFailure] = useState<ModelActionFailure | null>(null);

  const isDownloading = modelDownloadProgress !== null;
  const recommended = recommendedModel(parakeetModels, selectedVariant);
  const models = parakeetModels.filter(
    (m) => m.downloaded || m.variant === recommended?.variant,
  );
  // autoSetup only ever downloads the recommended model.
  const progressVariant = downloadingVariant ?? recommended?.variant;
  const bytesOnDisk = parakeetModels
    .filter((m) => m.downloaded)
    .reduce((sum, m) => sum + m.approximate_size_bytes, 0);

  const run = async (
    kind: ModelActionFailure["kind"],
    variant: ParakeetVariantDto,
  ) => {
    setFailure(null);
    if (kind === "download") setDownloadingVariant(variant);
    try {
      await (kind === "download" ? downloadParakeet : deleteParakeet)(variant);
    } catch (e) {
      setFailure({
        kind,
        variant,
        message: e instanceof Error ? e.message : String(e),
      });
    } finally {
      if (kind === "download") setDownloadingVariant(null);
    }
  };

  return (
    <>
      <SetupNotices />
      <dl>
        <Fact term="Speech model">{SPEECH_MODEL_NAME}</Fact>
        {loadedEngineInfo?.accel && (
          <Fact term="Runs on">
            {accelDisplayLabel(
              loadedEngineInfo.accel,
              loadedEngineInfo.accelFallback,
              loadedEngineInfo.accelPartial,
            )}
          </Fact>
        )}
        <Fact term="Downloaded from">
          {SPEECH_MODEL_HOST}
          {bytesOnDisk > 0 && (
            <span>
              {" "}
              · {formatModelSize(bytesOnDisk)} on disk
            </span>
          )}
        </Fact>
      </dl>

      {models.map((model) => {
        const isActive =
          model.variant === selectedVariant &&
          model.downloaded &&
          enginePhase === "ready";
        const showProgress =
          isDownloading && model.variant === progressVariant;
        // Mirrors the store's guard: while autoSetup downloads or loads a
        // model it may fall back to any row. The selected model is in use
        // unless its setup failed.
        const canDelete =
          enginePhase !== "downloading" &&
          enginePhase !== "initializing" &&
          (model.variant !== selectedVariant || enginePhase === "error");
        return (
          <SettingRow
            key={model.variant}
            label={
              <span className={isActive ? undefined : "text-muted-foreground"}>
                {model.display_name}
              </span>
            }
            description={
              <span className="tabular-nums">
                {formatModelSize(model.approximate_size_bytes)}
              </span>
            }
            control={
              showProgress ? (
                <Progress
                  value={modelDownloadProgress ?? 0}
                  className="h-1.5 w-24"
                />
              ) : isActive ? (
                <span className="text-xs text-muted-foreground">In use</span>
              ) : model.downloaded ? (
                canDelete && (
                  <Button
                    variant="ghost"
                    size="icon-xs"
                    aria-label={`Delete ${model.display_name}`}
                    disabled={isDownloading}
                    onClick={() => run("delete", model.variant)}
                  >
                    <Trash2 />
                  </Button>
                )
              ) : (
                <Button
                  variant="ghost"
                  size="icon-xs"
                  aria-label={`Download ${model.display_name}`}
                  disabled={isDownloading}
                  onClick={() => run("download", model.variant)}
                >
                  <Download />
                </Button>
              )
            }
          />
        );
      })}

      {failure && (
        <div className="py-2">
          <Notice
            tone="error"
            title={
              failure.kind === "download"
                ? MODEL_DOWNLOAD_FAILED_TITLE
                : MODEL_DELETE_FAILED_TITLE
            }
            body={MODEL_ACTION_FAILED_BODY}
            action={{
              label: "Try again",
              run: () => run(failure.kind, failure.variant),
            }}
            details={failure.message}
          />
        </div>
      )}
    </>
  );
}

function Fact({ term, children }: { term: string; children: ReactNode }) {
  return (
    <div className="grid grid-cols-[140px_1fr] gap-4 py-2">
      <dt>{term}</dt>
      <dd className="text-muted-foreground">{children}</dd>
    </div>
  );
}

/// Download, setup and switch failures, each as one Notice with its single
/// action. Errors are surfaced, never silently retried.
function SetupNotices() {
  const enginePhase = useAppStore((s) => s.enginePhase);
  const engineError = useAppStore((s) => s.engineError);
  const hasDownloadedModel = useAppStore((s) =>
    s.parakeetModels.some((m) => m.downloaded),
  );
  const coreMlSwitchFailed = useAppStore(
    (s) => s.settings.coreMlSwitchFailure !== null,
  );
  const autoSetup = useAppStore((s) => s.autoSetup);
  const retryCoreMlSwitch = useAppStore((s) => s.retryCoreMlSwitch);
  const [switchRetryError, setSwitchRetryError] = useState<string | null>(null);

  if (enginePhase === "error") {
    return (
      <div className="py-2">
        <Notice
          key="setup-failed"
          tone="error"
          title={hasDownloadedModel ? SETUP_FAILED_TITLE : DOWNLOAD_FAILED_TITLE}
          body={SETUP_FAILED_BODY}
          action={{
            label: "Retry",
            // autoSetup records its own failure in enginePhase/engineError.
            run: () => autoSetup({ retry: true }).catch(() => {}),
          }}
          details={engineError}
        />
      </div>
    );
  }

  if (coreMlSwitchFailed && enginePhase === "ready") {
    return (
      <div className="py-2">
        <Notice
          key="switch-failed"
          tone="neutral"
          title={COREML_SWITCH_FAILED}
          body={SWITCH_FAILED_BODY}
          action={{
            label: "Try again",
            run: () => {
              setSwitchRetryError(null);
              return retryCoreMlSwitch().catch((e) =>
                setSwitchRetryError(e instanceof Error ? e.message : String(e)),
              );
            },
          }}
          details={switchRetryError}
        />
      </div>
    );
  }

  return null;
}
