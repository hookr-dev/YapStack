import { useState, type ReactNode } from "react";
import { Download, Trash2 } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { Notice } from "@/components/Notice";
import { accelDisplayLabel } from "@/lib/accel";
import type { ParakeetVariantDto } from "@/lib/tauri";
import { SettingRow } from "./SettingRow";
import { formatModelSize } from "./speech-model";
import {
  MODEL_ACTION_FAILED_BODY,
  MODEL_DELETE_FAILED_TITLE,
  MODEL_DOWNLOAD_FAILED_TITLE,
  SPEECH_MODEL_HOST,
  SPEECH_MODEL_NAME,
} from "./transcription-copy";

interface ModelActionFailure {
  kind: "download" | "delete";
  variant: ParakeetVariantDto;
  message: string;
}

/// Settings › Advanced › Speech details: the speech model's facts and its downloads.
export function SpeechDetails() {
  const selectedVariant = useAppStore((s) => s.settings.selectedParakeetVariant);
  const parakeetModels = useAppStore((s) => s.parakeetModels);
  const recommendedVariant = useAppStore((s) => s.recommendedParakeetVariant);
  const modelDownloadProgress = useAppStore((s) => s.modelDownloadProgress);
  const enginePhase = useAppStore((s) => s.enginePhase);
  const loadedEngineInfo = useAppStore((s) => s.loadedEngineInfo);
  const downloadParakeet = useAppStore((s) => s.downloadParakeetModel);
  const deleteParakeet = useAppStore((s) => s.deleteParakeetModel);
  const [downloadingVariant, setDownloadingVariant] =
    useState<ParakeetVariantDto | null>(null);
  const [failure, setFailure] = useState<ModelActionFailure | null>(null);

  const isDownloading = modelDownloadProgress !== null;
  const recommended = parakeetModels.find(
    (m) => m.variant === recommendedVariant,
  );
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
                <span className="text-2xs text-muted-foreground">In use</span>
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
