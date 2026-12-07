import { useState } from "react";
import { ChevronsUpDown, Download, Trash2 } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { Progress } from "@/components/ui/progress";
import { Notice } from "@/components/Notice";
import { accelDisplayLabel } from "@/lib/accel";
import type { ParakeetVariantDto } from "@/lib/tauri";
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

/// Advanced › Speech details: the speech model's facts and its downloads.
/// Collapsed on every visit; the open state isn't persisted.
export function SpeechDetails() {
  const [open, setOpen] = useState(false);
  return (
    <Collapsible open={open} onOpenChange={setOpen}>
      <CollapsibleTrigger className="flex w-full items-center justify-between text-left text-xs text-muted-foreground hover:text-foreground">
        Advanced › Speech details
        <ChevronsUpDown className="size-3.5 text-muted-foreground/60" aria-hidden />
      </CollapsibleTrigger>
      <CollapsibleContent className="pt-3">
        <SpeechDetailsBody />
      </CollapsibleContent>
    </Collapsible>
  );
}

function SpeechDetailsBody() {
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
    <div className="space-y-3">
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-xs">
        <dt className="text-muted-foreground">Speech model</dt>
        <dd className="text-foreground">{SPEECH_MODEL_NAME}</dd>
        {loadedEngineInfo?.accel && (
          <>
            <dt className="text-muted-foreground">Runs on</dt>
            <dd className="text-foreground">
              {accelDisplayLabel(
                loadedEngineInfo.accel,
                loadedEngineInfo.accelFallback,
                loadedEngineInfo.accelPartial,
              )}
            </dd>
          </>
        )}
        <dt className="text-muted-foreground">Downloaded from</dt>
        <dd className="text-foreground">
          {SPEECH_MODEL_HOST}
          {bytesOnDisk > 0 && (
            <span className="text-muted-foreground">
              {" "}
              · {formatModelSize(bytesOnDisk)} on disk
            </span>
          )}
        </dd>
      </dl>

      <div className="space-y-0.5">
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
            <div
              key={model.variant}
              className="-mx-2 flex min-h-8 items-center justify-between gap-2 rounded-md px-2 py-1 hover:bg-muted/50"
            >
              <div className="flex min-w-0 items-center gap-2">
                <span
                  className={
                    isActive
                      ? "truncate text-xs font-medium text-foreground"
                      : "truncate text-xs text-muted-foreground"
                  }
                >
                  {model.display_name}
                </span>
                <span className="shrink-0 text-2xs text-muted-foreground tabular-nums">
                  {formatModelSize(model.approximate_size_bytes)}
                </span>
              </div>
              {showProgress ? (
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
              )}
            </div>
          );
        })}
      </div>

      {failure && (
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
      )}
    </div>
  );
}
