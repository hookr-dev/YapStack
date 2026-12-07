import { useCallback, useMemo, useState, type ReactNode } from "react";
import { dictationBinding } from "@/lib/shortcuts";
import { relaunch } from "@tauri-apps/plugin-process";
import {
  ChartColumn,
  CircleArrowDown,
  CircleCheck,
  CircleX,
  ClipboardPaste,
  Keyboard,
  PanelTop,
  Sparkles,
  Volume2,
} from "lucide-react";
import { useAppStore, type WelcomeVisibility } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { YapStackIcon } from "@/components/YapStackIcon";
import { ConnectFlow, type ConnectRequest } from "@/components/ai/ConnectFlow";
import { ProvidersList } from "@/components/ai/ProvidersList";
import { formatModelSize } from "@/components/settings/speech-model";
import { SPEECH_MODEL_HOST, SPEECH_MODEL_NAME } from "@/components/settings/transcription-copy";
import { ANALYTICS_LABEL, ANALYTICS_SUMMARY } from "@/components/settings/privacy-copy";
import { useSetupChecklist } from "@/hooks/useSetupChecklist";
import {
  entryStep,
  setupSteps,
  stepStatus,
  type SetupEntry,
  type SetupStepId,
} from "@/lib/setup-checklist";
import { cn, isMac, isWindows } from "@/lib/utils";
import { MicStep, SystemAudioStep, WindowsMicStep } from "./PermissionSteps";
import { PracticeStep } from "./PracticeStep";
import {
  DrawnCheck,
  Group,
  Note,
  ProgressBar,
  Row,
  SMALL_BUTTON,
  Spinner,
  Status,
  StepScreen,
} from "./SetupFrame";
import { SetupFlowContext, shortcutKeycaps, useSetupFlow, type SetupFlow } from "./setup-flow";
import * as copy from "./welcome-copy";

const ENTRY: Record<Exclude<WelcomeVisibility, "closed">, SetupEntry> = {
  auto: "resume",
  "open-at-start": "start",
  "open-at-blocked": "blocked",
};

/// The setup flow: on first launch until it's finished, or when About,
/// "Finish setup" or a stopped paste opens it for this launch.
export function WelcomePage() {
  const entry = useAppStore((s) => {
    if (s.welcomeVisibility === "closed") return null;
    if (s.welcomeVisibility === "auto" && s.settings.onboarding.completedFlows.initial) return null;
    return ENTRY[s.welcomeVisibility];
  });
  if (!entry) return null;
  return <Setup entry={entry} />;
}

function Setup({ entry }: { entry: SetupEntry }) {
  const [micHeard, setMicHeard] = useState(false);
  // The Screen Recording prompt was answered this launch; macOS applies a
  // grant only after a relaunch.
  const [askedSystemAudio, setAskedSystemAudio] = useState(false);
  const rows = useSetupChecklist(micHeard);
  const steps = useMemo(() => setupSteps(rows), [rows]);
  const [start] = useState(() => entryStep(rows, entry));
  const [{ step, wentBack }, setPosition] = useState({ step: start, wentBack: false });
  const setWelcomeVisibility = useAppStore((s) => s.setWelcomeVisibility);

  const flow = useMemo<SetupFlow>(() => {
    const index = steps.indexOf(step);
    const go = (target: SetupStepId) =>
      setPosition({ step: target, wentBack: steps.indexOf(target) < index });
    return {
      steps,
      step,
      rows,
      wentBack,
      resumed: entry === "resume" && step === start && start !== "welcome",
      go,
      next: () => go(steps[Math.min(index + 1, steps.length - 1)]),
      back: () => go(steps[Math.max(index - 1, 0)]),
    };
  }, [steps, step, rows, wentBack, entry, start]);

  const onMicHeard = useCallback(() => setMicHeard(true), []);

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={copy.SETUP_LABEL}
      className="fixed inset-0 z-50 grid grid-rows-[auto_1fr_auto] bg-background text-[13px] leading-[18px] view-enter"
    >
      <header data-tauri-drag-region className="flex h-10 items-center justify-end px-3.5">
        <Button
          variant="ghost"
          className="h-7 rounded-[7px] px-2.5 text-[13px] font-normal text-muted-foreground hover:text-foreground"
          onClick={() => setWelcomeVisibility("closed")}
        >
          {copy.NOT_NOW}
        </Button>
      </header>
      <SetupFlowContext.Provider value={flow}>
        <CurrentStep
          key={step}
          step={step}
          micHeard={micHeard}
          onMicHeard={onMicHeard}
          askedSystemAudio={askedSystemAudio}
          onAskSystemAudio={() => setAskedSystemAudio(true)}
        />
      </SetupFlowContext.Provider>
    </div>
  );
}

function CurrentStep({
  step,
  micHeard,
  onMicHeard,
  askedSystemAudio,
  onAskSystemAudio,
}: {
  step: SetupStepId;
  micHeard: boolean;
  onMicHeard: () => void;
  askedSystemAudio: boolean;
  onAskSystemAudio: () => void;
}) {
  switch (step) {
    case "welcome":
      return <WelcomeStep />;
    case "windows-mic":
      return <WindowsMicStep />;
    case "mic":
      return <MicStep heard={micHeard} onHeard={onMicHeard} />;
    case "system-audio":
      return <SystemAudioStep asked={askedSystemAudio} onAsk={onAskSystemAudio} />;
    case "speech":
      return <SpeechStep />;
    case "practice":
      return <PracticeStep />;
    case "ai":
      return <AIStep />;
    case "done":
      return <DoneStep askedSystemAudio={askedSystemAudio} />;
  }
}

function WelcomeStep() {
  const { next } = useSetupFlow();
  return (
    <StepScreen
      glyph={<YapStackIcon />}
      mark
      title={copy.WELCOME_TITLE}
      body={copy.WELCOME_BODY}
      primary={{ label: copy.GET_STARTED, run: next }}
    >
      <Note>{copy.WELCOME_NOTE}</Note>
    </StepScreen>
  );
}

function SpeechStep() {
  const { next } = useSetupFlow();
  const enginePhase = useAppStore((s) => s.enginePhase);
  const percent = useAppStore((s) => Math.round(s.modelDownloadProgress ?? 0));
  const engineError = useAppStore((s) => s.engineError);
  const autoSetup = useAppStore((s) => s.autoSetup);
  const model = useAppStore((s) =>
    s.parakeetModels.find((m) => m.variant === s.recommendedParakeetVariant),
  );
  const size = model ? formatModelSize(model.approximate_size_bytes) : null;

  let status = null;
  if (enginePhase === "downloading") {
    status = (
      <>
        <ProgressBar percent={percent} className="mt-0.5" />
        <span className="mt-2 block text-2xs text-muted-foreground tabular-nums">
          {copy.SPEECH_PROGRESS(percent, size)}
        </span>
      </>
    );
  } else if (enginePhase === "initializing") {
    status = <Status mark={<Spinner />}>{copy.SPEECH_PREPARING}</Status>;
  } else if (enginePhase === "ready") {
    status = (
      <Status ok mark={<DrawnCheck />}>
        {copy.SPEECH_READY(size)}
      </Status>
    );
  } else if (enginePhase === "error") {
    status = (
      <div className="flex items-center gap-2">
        <Status mark={<CircleX className="size-3.5 text-destructive" aria-hidden />}>
          {copy.SPEECH_FAILED} {engineError}
        </Status>
        <Button
          variant="outline"
          className={cn(SMALL_BUTTON, "ml-auto")}
          onClick={() => void autoSetup({ retry: true }).catch(() => {})}
        >
          {copy.TRY_AGAIN}
        </Button>
      </div>
    );
  }

  return (
    <StepScreen
      glyph={<CircleArrowDown aria-hidden />}
      title={copy.SPEECH_TITLE}
      body={copy.SPEECH_BODY}
      primary={{ label: copy.CONTINUE, run: next }}
    >
      <Group>
        <dl className="m-0 grid grid-cols-[96px_1fr] gap-y-1.5 p-3">
          <dt className="text-muted-foreground">{copy.SPEECH_MODEL}</dt>
          <dd>{SPEECH_MODEL_NAME}</dd>
          {size && (
            <>
              <dt className="text-muted-foreground">{copy.SPEECH_SIZE}</dt>
              <dd className="tabular-nums">{copy.SPEECH_SIZE_VALUE(size)}</dd>
            </>
          )}
          <dt className="text-muted-foreground">{copy.SPEECH_FROM}</dt>
          <dd>{SPEECH_MODEL_HOST}</dd>
          <dt className="text-muted-foreground">{copy.SPEECH_KEPT}</dt>
          <dd>{copy.SPEECH_KEPT_VALUE}</dd>
        </dl>
        {status && <Row>{status}</Row>}
      </Group>
      {enginePhase === "downloading" && <Note>{copy.SPEECH_BACKGROUND}</Note>}
    </StepScreen>
  );
}

/// Hosts the same Providers list and Connect flow as Settings › AI.
function AIStep() {
  const { next, rows } = useSetupFlow();
  const [connecting, setConnecting] = useState<ConnectRequest | null>(null);
  const connected = stepStatus(rows, "ai") === "done";
  return (
    <StepScreen
      glyph={<Sparkles aria-hidden />}
      title={copy.AI_TITLE}
      body={copy.AI_BODY}
      primary={{ label: connected ? copy.CONTINUE : copy.AI_SKIP, run: next }}
    >
      <div className="mt-[22px] text-sm">
        {connecting ? (
          <ConnectFlow
            request={connecting}
            onDone={() => setConnecting(null)}
            onCancel={() => setConnecting(null)}
          />
        ) : (
          <ProvidersList onConnect={setConnecting} />
        )}
      </div>
      <Note>{copy.AI_NOTE}</Note>
    </StepScreen>
  );
}

function DoneStep({ askedSystemAudio }: { askedSystemAudio: boolean }) {
  const { rows } = useSetupFlow();
  const completeFlow = useAppStore((s) => s.completeFlow);
  const setWelcomeVisibility = useAppStore((s) => s.setWelcomeVisibility);
  const analyticsEnabled = useAppStore((s) => s.settings.analyticsEnabled);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const bindings = useAppStore((s) => s.settings.shortcutBindings);
  const slot = useAppStore((s) => s.settings.dictation.slots[0]);
  const dictate = slot ? dictationBinding(slot, bindings) || null : null;
  const paste = rows.find((r) => r.id === "paste")?.status;

  return (
    <StepScreen
      glyph={<CircleCheck aria-hidden />}
      title={copy.DONE_TITLE}
      primary={{
        label: copy.START,
        run: () => {
          completeFlow("initial");
          setWelcomeVisibility("closed");
        },
      }}
    >
      <ul className="mt-[22px] grid gap-[18px]">
        <DoneItem
          icon={<PanelTop aria-hidden />}
          title={copy.DONE_WHERE(isWindows ? copy.DONE_WHERE_WINDOWS : copy.DONE_WHERE_MAC)}
          note={copy.DONE_WHERE_NOTE}
        />
        {dictate && (
          <DoneItem
            icon={<Keyboard aria-hidden />}
            title={
              <>
                <span className="mr-1 inline-flex gap-[3px] align-[-3px]">
                  {shortcutKeycaps(dictate).map((k, i) => (
                    <kbd
                      key={i}
                      className="inline-flex h-5 min-w-5 items-center justify-center rounded-[5px] bg-card px-[5px] font-sans text-2xs font-medium shadow-[0_0_0_0.5px_var(--border),0_1px_0_var(--border)]"
                    >
                      {k.glyph}
                    </kbd>
                  ))}
                </span>
                {copy.DONE_DICTATES}
              </>
            }
            note={copy.DONE_DICTATES_NOTE}
          />
        )}
        {paste && (
          <DoneItem
            icon={<ClipboardPaste aria-hidden />}
            title={paste === "done" ? copy.DONE_PASTES : copy.DONE_COPIES}
            note={paste === "done" ? copy.DONE_PASTES_NOTE : copy.DONE_COPIES_NOTE}
          />
        )}
        {isMac && askedSystemAudio && (
          <DoneItem
            icon={<Volume2 aria-hidden />}
            title={copy.DONE_REOPEN}
            note={copy.DONE_REOPEN_NOTE}
            end={
              <Button variant="outline" className={SMALL_BUTTON} onClick={() => void relaunch()}>
                {copy.QUIT_AND_REOPEN}
              </Button>
            }
          />
        )}
        <DoneItem
          icon={<ChartColumn aria-hidden />}
          title={ANALYTICS_LABEL}
          note={ANALYTICS_SUMMARY}
          end={
            <Switch
              aria-label={ANALYTICS_LABEL}
              checked={analyticsEnabled}
              onCheckedChange={(on) => updateSettings({ analyticsEnabled: on })}
            />
          }
        />
      </ul>
    </StepScreen>
  );
}

function DoneItem({
  icon,
  title,
  note,
  end,
}: {
  icon: ReactNode;
  title: ReactNode;
  note: string;
  end?: ReactNode;
}) {
  return (
    <li className="grid grid-cols-[28px_1fr_auto] items-start gap-x-3">
      <span className="pt-px text-muted-foreground [&>svg]:size-[18px]">{icon}</span>
      <div>
        <div>{title}</div>
        <div className="mt-0.5 text-2xs leading-[14px] text-muted-foreground">{note}</div>
      </div>
      {end && <span className="self-center">{end}</span>}
    </li>
  );
}
