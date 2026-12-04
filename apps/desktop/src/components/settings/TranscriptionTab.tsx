import { useMemo, useState, type ReactNode } from "react";
import { ChevronRight, Info } from "lucide-react";
import {
  COREML_SWITCH_FAILED,
  useAppStore,
  type EnginePhase,
} from "@/stores/appStore";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { Separator } from "@/components/ui/separator";
import { Notice } from "@/components/Notice";
import { accelDisplayLabel } from "@/lib/accel";
import { cn } from "@/lib/utils";
import {
  PREPARING_MODEL_DETAIL,
  usePreparingModel,
} from "@/hooks/usePreparingModel";
import { SpeechDetails } from "./SpeechDetails";
import { formatModelSize, recommendedModel } from "./speech-model";
import {
  DOWNLOAD_DISCLOSURE,
  DOWNLOAD_FAILED_TITLE,
  FLOW_AI_DETAIL,
  FLOW_RECOGNITION_DETAIL,
  FLOW_SPEAK_DETAIL,
  FLOW_TITLE,
  FLOW_TRANSCRIPT_LOCAL,
  FLOW_TRANSCRIPT_SYNCED,
  LANGUAGES_SUMMARY,
  LANGUAGE_UNSUPPORTED_BODY,
  LANGUAGE_UNSUPPORTED_TITLE,
  RECOGNITION_STATUS,
  SETUP_FAILED_BODY,
  SETUP_FAILED_TITLE,
  SHEET_AI,
  SHEET_DOWNLOAD,
  SHEET_LEAD,
  SHEET_STAYS_LOCAL,
  SHEET_SYNCED,
  SPEECH_MODEL_NAME,
  SWITCH_FAILED_BODY,
} from "./transcription-copy";

/// Friendly display labels for the language codes the engine catalogue
/// returns. Codes not in this map fall back to displaying the raw code so
/// the list stays usable as the catalogue grows.
const LANGUAGE_LABELS: Record<string, string> = {
  en: "English",
  es: "Spanish",
  fr: "French",
  de: "German",
  ja: "Japanese",
  zh: "Chinese",
  ko: "Korean",
  pt: "Portuguese",
  it: "Italian",
  ru: "Russian",
  nl: "Dutch",
  pl: "Polish",
  sv: "Swedish",
  no: "Norwegian",
  da: "Danish",
  fi: "Finnish",
  cs: "Czech",
  sk: "Slovak",
  hu: "Hungarian",
  ro: "Romanian",
  bg: "Bulgarian",
  hr: "Croatian",
  sl: "Slovenian",
  el: "Greek",
  uk: "Ukrainian",
  et: "Estonian",
  lv: "Latvian",
  lt: "Lithuanian",
  ga: "Irish",
  mt: "Maltese",
  ar: "Arabic",
  hi: "Hindi",
  vi: "Vietnamese",
  th: "Thai",
  he: "Hebrew",
  tr: "Turkish",
  id: "Indonesian",
  ca: "Catalan",
};

function languageLabel(code: string): string {
  return LANGUAGE_LABELS[code] ?? code;
}

type StepDot = "step" | "on" | "working" | "error" | "off" | "optional";

const DOT_CLASS: Record<StepDot, string> = {
  step: "bg-muted-foreground/60",
  on: "bg-foreground",
  working: "bg-muted-foreground animate-pulse",
  error: "bg-destructive",
  off: "border border-muted-foreground bg-background",
  optional: "border border-dashed border-muted-foreground bg-background",
};

const RECOGNITION_DOT: Record<EnginePhase, StepDot> = {
  ready: "on",
  downloading: "working",
  initializing: "working",
  error: "error",
  idle: "off",
};

export function TranscriptionTab() {
  return (
    <div className="max-w-2xl space-y-5">
      <LanguagesSection />
      <Separator />
      <FlowSection />
      <Separator />
      <SpeechDetails />
    </div>
  );
}

function LanguagesSection() {
  const language = useAppStore((s) => s.settings.language);
  const descriptor = useAppStore((s) => s.engineCatalogue[0]);
  const languages = useMemo(
    () =>
      (descriptor?.languages ?? [])
        .map(languageLabel)
        .sort((a, b) => a.localeCompare(b)),
    [descriptor],
  );
  // The persisted language is kept (it becomes the primary-language input
  // for English-only model routing later); it only drives this notice today.
  const languageUnsupported =
    descriptor !== undefined &&
    !descriptor.languages.some(
      (code) => code.toLowerCase() === language.toLowerCase(),
    );

  return (
    <section className="space-y-2" aria-labelledby="languages-heading">
      <h3 id="languages-heading" className="text-xs font-medium text-muted-foreground">
        Languages
      </h3>
      <Collapsible className="space-y-2">
        <p className="text-xs leading-relaxed text-muted-foreground">
          {LANGUAGES_SUMMARY(languages.length || 25)}{" "}
          <CollapsibleTrigger className="group inline-flex items-center gap-0.5 text-foreground underline-offset-4 hover:underline">
            See the list
            <ChevronRight
              className="size-3 transition-transform duration-(--duration-state) ease-(--ease-state) group-data-[state=open]:rotate-90"
              aria-hidden
            />
          </CollapsibleTrigger>
        </p>
        <CollapsibleContent>
          <p className="text-xs leading-relaxed text-foreground">
            {languages.join(", ")}
          </p>
        </CollapsibleContent>
      </Collapsible>
      {languageUnsupported && (
        <Notice
          tone="neutral"
          title={LANGUAGE_UNSUPPORTED_TITLE(languageLabel(language))}
          body={LANGUAGE_UNSUPPORTED_BODY}
        />
      )}
    </section>
  );
}

function FlowSection() {
  const captureSource = useAppStore((s) => s.settings.captureSource);
  const syncEnabled = useAppStore((s) => s.syncConfig.syncEnabled);
  const enginePhase = useAppStore((s) => s.enginePhase);
  const progress = useAppStore((s) => s.modelDownloadProgress);
  const recommended = useAppStore((s) =>
    recommendedModel(s.parakeetModels, s.settings.selectedParakeetVariant),
  );
  const preparingModel = usePreparingModel();

  const recognitionStatus =
    enginePhase === "downloading"
      ? RECOGNITION_STATUS.downloading(Math.round(progress ?? 0))
      : enginePhase === "initializing"
        ? RECOGNITION_STATUS.preparing
        : RECOGNITION_STATUS[enginePhase];

  return (
    <section className="space-y-3" aria-labelledby="flow-heading">
      <div className="flex items-center gap-1.5">
        <h3 id="flow-heading" className="text-xs font-medium text-muted-foreground">
          {FLOW_TITLE}
        </h3>
        <PrivacySheet syncEnabled={syncEnabled} />
      </div>
      <ol>
        <FlowStep
          dot="step"
          label="You speak"
          detail={FLOW_SPEAK_DETAIL[captureSource]}
        />
        <FlowStep
          dot={RECOGNITION_DOT[enginePhase]}
          label="Speech recognition"
          status={recognitionStatus}
          detail={FLOW_RECOGNITION_DETAIL}
          note={preparingModel ? PREPARING_MODEL_DETAIL : undefined}
        >
          <SetupNotices />
        </FlowStep>
        <FlowStep
          dot="step"
          label="Your transcript"
          detail={syncEnabled ? FLOW_TRANSCRIPT_SYNCED : FLOW_TRANSCRIPT_LOCAL}
        />
        <FlowStep
          dot="optional"
          label="AI rewrite"
          status="Optional"
          detail={FLOW_AI_DETAIL}
          last
        />
      </ol>
      <p className="text-2xs text-muted-foreground">
        {DOWNLOAD_DISCLOSURE(
          recommended
            ? formatModelSize(recommended.approximate_size_bytes)
            : null,
          recommended?.downloaded ?? false,
        )}
      </p>
    </section>
  );
}

interface FlowStepProps {
  dot: StepDot;
  label: string;
  status?: string;
  detail: string;
  note?: string;
  last?: boolean;
  children?: ReactNode;
}

function FlowStep({
  dot,
  label,
  status,
  detail,
  note,
  last,
  children,
}: FlowStepProps) {
  return (
    <li className="relative grid grid-cols-[0.75rem_1fr] gap-x-3 pb-3 last:pb-0">
      {!last && (
        <span
          className="absolute top-3.5 bottom-0 left-[0.3125rem] w-px bg-border"
          aria-hidden
        />
      )}
      <span
        className={cn(
          "mt-1 size-2.5 rounded-full transition-colors duration-(--duration-state) ease-(--ease-state)",
          DOT_CLASS[dot],
        )}
        aria-hidden
      />
      <div className="min-w-0 space-y-0.5">
        <p className="flex items-baseline gap-2 text-xs">
          <span className="font-medium text-foreground">{label}</span>
          {status && (
            <span
              className={cn(
                "text-2xs",
                dot === "error" ? "text-destructive" : "text-muted-foreground",
              )}
            >
              {status}
            </span>
          )}
        </p>
        <p className="text-xs leading-relaxed text-muted-foreground">{detail}</p>
        {note && (
          <p role="status" className="text-xs leading-relaxed text-muted-foreground">
            {note}
          </p>
        )}
        {children && <div className="pt-1.5">{children}</div>}
      </div>
    </li>
  );
}

/// The (i) sheet: what stays on this computer, and the one place outside
/// Speech details that names the speech model and where it runs (O-6).
function PrivacySheet({ syncEnabled }: { syncEnabled: boolean }) {
  const loadedEngineInfo = useAppStore((s) => s.loadedEngineInfo);
  const runsOn = loadedEngineInfo?.accel
    ? accelDisplayLabel(
        loadedEngineInfo.accel,
        loadedEngineInfo.accelFallback,
        loadedEngineInfo.accelPartial,
      )
    : null;

  return (
    <Popover>
      <PopoverTrigger
        aria-label={`About ${FLOW_TITLE.toLowerCase()}`}
        className="rounded-full p-0.5 text-muted-foreground hover:text-foreground"
      >
        <Info className="size-3.5" aria-hidden />
      </PopoverTrigger>
      <PopoverContent align="start" className="w-80 space-y-3 text-xs">
        <p className="leading-relaxed text-foreground">{SHEET_LEAD}</p>
        <ul className="list-disc space-y-1.5 pl-4 leading-relaxed text-muted-foreground">
          <li>{syncEnabled ? SHEET_SYNCED : SHEET_STAYS_LOCAL}</li>
          <li>{SHEET_DOWNLOAD}</li>
          <li>{SHEET_AI}</li>
        </ul>
        <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5 border-t pt-2.5 text-2xs">
          <dt className="text-muted-foreground">Speech model</dt>
          <dd className="text-foreground">{SPEECH_MODEL_NAME}</dd>
          {runsOn && (
            <>
              <dt className="text-muted-foreground">Runs on</dt>
              <dd className="text-foreground">{runsOn}</dd>
            </>
          )}
        </dl>
      </PopoverContent>
    </Popover>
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
    );
  }

  if (coreMlSwitchFailed && enginePhase === "ready") {
    return (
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
    );
  }

  return null;
}
