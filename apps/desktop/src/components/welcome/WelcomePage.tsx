import { useCallback, useEffect, useState, type ReactNode } from "react";
import { Check, CircleAlert, Loader2, Mic } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Notice } from "@/components/Notice";
import { LevelMeter } from "@/components/LevelMeter";
import { YapStackIcon } from "@/components/YapStackIcon";
import { ConnectFlow, type ConnectRequest } from "@/components/ai/ConnectFlow";
import { ProvidersList } from "@/components/ai/ProvidersList";
import { formatModelSize, recommendedModel } from "@/components/settings/speech-model";
import {
  DOWNLOAD_DISCLOSURE,
  DOWNLOAD_FAILED_TITLE,
  RECOGNITION_STATUS,
  SETUP_FAILED_BODY,
  SETUP_FAILED_TITLE,
} from "@/components/settings/transcription-copy";
import { ANALYTICS_DEFAULT, ANALYTICS_SUMMARY } from "@/components/settings/privacy-copy";
import { useCaptureLevels } from "@/hooks/useCaptureLevels";
import { useSetupChecklist } from "@/hooks/useSetupChecklist";
import {
  firstUnsatisfiedRow,
  requiredDone,
  type SetupRow,
  type SetupRowStatus,
} from "@/lib/setup-checklist";
import { getBinding } from "@/lib/shortcuts";
import { openPrivacyPane } from "@/lib/os-permissions";
import { PermissionHelper } from "./PermissionHelper";
import { cn, formatGlobalShortcutDisplay } from "@/lib/utils";
import * as copy from "./welcome-copy";

/// RMS the mic test counts as hearing a voice; the meter's own floor is lower.
const HEARD_RMS = 0.01;

/// Whether the welcome shows: on first launch until it's finished, or when
/// About or "Finish setup" opens it for this launch.
function useWelcomeOpen(): boolean {
  return useAppStore(
    (s) =>
      s.welcomeVisibility === "open" ||
      (s.welcomeVisibility === "auto" && !s.settings.onboarding.completedFlows.initial),
  );
}

/// The first-run welcome: one page, one checklist derived from live state.
export function WelcomePage() {
  const open = useWelcomeOpen();
  if (!open) return null;
  return <Welcome />;
}

function Welcome() {
  const [micHeard, setMicHeard] = useState(false);
  const rows = useSetupChecklist(micHeard);
  const current = firstUnsatisfiedRow(rows);
  const ready = requiredDone(rows);
  const completeFlow = useAppStore((s) => s.completeFlow);
  const setWelcomeVisibility = useAppStore((s) => s.setWelcomeVisibility);

  const finish = () => {
    completeFlow("initial");
    setWelcomeVisibility("closed");
  };
  const notNow = () => setWelcomeVisibility("closed");
  const onMicHeard = useCallback(() => setMicHeard(true), []);

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby="welcome-title"
      className="fixed inset-0 z-50 overflow-y-auto bg-background view-enter"
    >
      <div className="mx-auto flex min-h-full max-w-lg flex-col px-6 pt-14">
        <header className="mb-8 space-y-2">
          <YapStackIcon className="mb-4 size-10 text-foreground" />
          <h1 id="welcome-title" className="text-xl font-semibold text-balance">
            {copy.WELCOME_TITLE}
          </h1>
          <p className="text-sm text-muted-foreground">{copy.WELCOME_LEAD}</p>
        </header>

        <ol className="divide-y divide-border border-t">
          {rows.map((row) => (
            <ChecklistRow key={row.id} row={row} current={row.id === current} onMicHeard={onMicHeard} />
          ))}
        </ol>

        {ready && <YoureSet />}

        <footer className="sticky bottom-0 mt-auto space-y-4 border-t bg-background pt-5 pb-8">
          <div className="flex items-center gap-2">
            <Button className="flex-1" onClick={finish}>
              {ready ? copy.START : copy.FINISH_LATER}
            </Button>
            <Button variant="ghost" onClick={notNow}>
              {copy.NOT_NOW}
            </Button>
          </div>
          <AnalyticsLine onLeave={notNow} />
        </footer>
      </div>
    </div>
  );
}

function ChecklistRow({
  row,
  current,
  onMicHeard,
}: {
  row: SetupRow;
  current: boolean;
  onMicHeard: () => void;
}) {
  switch (row.id) {
    case "speech":
      return <SpeechRow row={row} current={current} />;
    case "mic":
      return <MicRow row={row} current={current} onHeard={onMicHeard} />;
    case "windows-mic-privacy":
      return (
        <RowShell status={row.status} current={current} title={copy.WINDOWS_MIC_TITLE}>
          <p>{copy.WINDOWS_MIC_BODY}</p>
          <Button size="xs" variant="outline" onClick={() => void openPrivacyPane("Microphone")}>
            {copy.OPEN_WINDOWS_SETTINGS}
          </Button>
        </RowShell>
      );
    case "dictation":
      return <DictationRow row={row} current={current} />;
    case "system-audio":
      return <SystemAudioRow row={row} current={current} />;
    case "paste":
      return <PasteRow row={row} current={current} />;
    case "ai":
      return <AIRow row={row} current={current} />;
    case "sync":
      return <SyncRow row={row} current={current} />;
  }
}

const MARK: Record<SetupRowStatus, ReactNode> = {
  done: <Check className="size-3.5 text-foreground" aria-hidden />,
  working: <Loader2 className="size-3.5 animate-spin text-muted-foreground" aria-hidden />,
  open: <span className="size-3 rounded-full border border-muted-foreground/50" aria-hidden />,
  blocked: <CircleAlert className="size-3.5 text-destructive" aria-hidden />,
};

/// One checklist line. A done row collapses to its title and what happened;
/// every other row shows its explanation and action.
function RowShell({
  status,
  current,
  title,
  optional = false,
  done,
  aside,
  children,
}: {
  status: SetupRowStatus;
  current: boolean;
  title: string;
  optional?: boolean;
  done?: string;
  aside?: ReactNode;
  children?: ReactNode;
}) {
  const isDone = status === "done";
  return (
    <li aria-current={current ? "step" : undefined} className="flex gap-3 py-4">
      <span
        className={cn(
          "flex h-5 w-4 shrink-0 items-center justify-center",
          current && status === "open" && "[&>span]:border-foreground",
        )}
      >
        {MARK[status]}
      </span>
      <div className="min-w-0 flex-1 space-y-2">
        <div className="flex min-h-5 items-baseline gap-2">
          <h2 className={cn("text-sm font-medium", isDone && "text-muted-foreground")}>{title}</h2>
          {isDone && done && <span className="text-xs text-muted-foreground">{done}</span>}
          {!isDone && optional && <span className="text-2xs text-muted-foreground">{copy.OPTIONAL}</span>}
          {aside && <span className="ml-auto text-xs text-muted-foreground tabular-nums">{aside}</span>}
        </div>
        {!isDone && children && (
          <div className="space-y-3 text-xs leading-relaxed text-muted-foreground">{children}</div>
        )}
      </div>
    </li>
  );
}

function SpeechRow({ row, current }: { row: SetupRow; current: boolean }) {
  const enginePhase = useAppStore((s) => s.enginePhase);
  const progress = useAppStore((s) => s.modelDownloadProgress);
  const engineError = useAppStore((s) => s.engineError);
  const autoSetup = useAppStore((s) => s.autoSetup);
  const model = useAppStore((s) =>
    recommendedModel(s.parakeetModels, s.settings.selectedParakeetVariant),
  );
  const size = model ? formatModelSize(model.approximate_size_bytes) : null;
  const downloaded = model?.downloaded ?? false;

  const aside =
    enginePhase === "downloading"
      ? RECOGNITION_STATUS.downloading(Math.round(progress ?? 0))
      : enginePhase === "initializing"
        ? RECOGNITION_STATUS.preparing
        : undefined;

  return (
    <RowShell
      status={row.status}
      current={current}
      title={copy.SPEECH_TITLE}
      done={copy.SPEECH_DONE(size)}
      aside={aside}
    >
      <p>{DOWNLOAD_DISCLOSURE(size, downloaded)}</p>
      {row.status === "blocked" && (
        <Notice
          tone="error"
          title={downloaded ? SETUP_FAILED_TITLE : DOWNLOAD_FAILED_TITLE}
          body={SETUP_FAILED_BODY}
          action={{ label: "Retry", run: () => autoSetup({ retry: true }).catch(() => {}) }}
          details={engineError}
        />
      )}
    </RowShell>
  );
}

function MicRow({
  row,
  current,
  onHeard,
}: {
  row: SetupRow;
  current: boolean;
  onHeard: () => void;
}) {
  const [testing, setTesting] = useState(false);
  return (
    <RowShell status={row.status} current={current} title={copy.MIC_TITLE} done={copy.MIC_DONE}>
      {row.status === "blocked" ? (
        <>
          <p>{copy.MIC_BLOCKED}</p>
          <PermissionHelper pane="Microphone" />
        </>
      ) : testing ? (
        <MicTest onHeard={onHeard} />
      ) : (
        <>
          <p>{copy.MIC_OPEN}</p>
          <Button size="xs" variant="outline" onClick={() => setTesting(true)}>
            <Mic aria-hidden />
            {copy.MIC_TEST}
          </Button>
        </>
      )}
    </RowShell>
  );
}

function MicTest({ onHeard }: { onHeard: () => void }) {
  const { mic } = useCaptureLevels();
  const micActive = useAppStore((s) => s.captureStatus?.mic_active ?? false);
  const heard = (mic ?? 0) > HEARD_RMS;
  useEffect(() => {
    if (heard) onHeard();
  }, [heard, onHeard]);
  return <LevelMeter label={copy.MIC_LISTENING} rms={mic} Icon={Mic} active={micActive} />;
}

function DictationRow({ row, current }: { row: SetupRow; current: boolean }) {
  const dictation = useAppStore((s) => s.settings.dictation);
  const bindings = useAppStore((s) => s.settings.shortcutBindings);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const slot = dictation.slots[0];
  const binding = slot ? (bindings[`global.dictation-${slot.id}`] ?? slot.defaultBinding ?? "") : "";
  const key = formatGlobalShortcutDisplay(binding);

  return (
    <RowShell status={row.status} current={current} title={copy.DICTATION_TITLE} optional done={copy.DICTATION_DONE}>
      {dictation.enabled ? (
        <p>{dictation.activationMode === "hold" ? copy.DICTATION_HOLD(key) : copy.DICTATION_TOGGLE(key)}</p>
      ) : (
        <>
          <p>{copy.DICTATION_OFF}</p>
          <Button
            size="xs"
            variant="outline"
            onClick={() => updateSettings({ dictation: { ...dictation, enabled: true } })}
          >
            {copy.DICTATION_TURN_ON}
          </Button>
        </>
      )}
    </RowShell>
  );
}

function SystemAudioRow({ row, current }: { row: SetupRow; current: boolean }) {
  const captureSource = useAppStore((s) => s.settings.captureSource);
  const requestScreenCapture = useAppStore((s) => s.requestScreenCaptureIfUndetermined);
  return (
    <RowShell
      status={row.status}
      current={current}
      title={copy.SYSTEM_AUDIO_TITLE}
      optional
      done={copy.SYSTEM_AUDIO_DONE}
    >
      {row.status === "blocked" ? (
        <>
          <p>{copy.SYSTEM_AUDIO_BLOCKED}</p>
          {/* macOS applies a Screen Recording grant only after a relaunch. */}
          <PermissionHelper pane="ScreenRecording" needsRelaunch />
        </>
      ) : (
        <>
          <p>{copy.SYSTEM_AUDIO_OPEN}</p>
          <Button size="xs" variant="outline" onClick={() => requestScreenCapture(captureSource)}>
            {copy.SYSTEM_AUDIO_ALLOW}
          </Button>
        </>
      )}
    </RowShell>
  );
}

function PasteRow({ row, current }: { row: SetupRow; current: boolean }) {
  const accessibility = useAppStore((s) => s.osPermissions?.accessibility);
  const automationDenied = useAppStore((s) => s.osPermissions?.automation === "Denied");
  return (
    <RowShell status={row.status} current={current} title={copy.PASTE_TITLE} optional done={copy.PASTE_DONE}>
      <p>{row.status === "blocked" ? copy.PASTE_ROW_BLOCKED : copy.PASTE_OPEN}</p>
      {(automationDenied || accessibility !== "Granted") && (
        <PermissionHelper pane={automationDenied ? "Automation" : "Accessibility"} />
      )}
    </RowShell>
  );
}

/// Hosts the same Providers list and Connect flow as Settings › AI.
function AIRow({ row, current }: { row: SetupRow; current: boolean }) {
  const [showProviders, setShowProviders] = useState(false);
  const [connecting, setConnecting] = useState<ConnectRequest | null>(null);

  return (
    // Connecting adds the provider before its "Use it" step, so the row stays
    // open until the flow finishes.
    <RowShell
      status={connecting ? "open" : row.status}
      current={current}
      title={copy.AI_TITLE}
      optional
      done={copy.AI_DONE}
    >
      {connecting ? (
        <div className="text-foreground">
          <ConnectFlow
            request={connecting}
            onDone={() => {
              setConnecting(null);
              setShowProviders(false);
            }}
            onCancel={() => setConnecting(null)}
          />
        </div>
      ) : showProviders ? (
        <div className="text-foreground">
          <ProvidersList onConnect={setConnecting} />
        </div>
      ) : (
        <>
          <p>{copy.AI_OPEN}</p>
          <Button size="xs" variant="outline" onClick={() => setShowProviders(true)}>
            {copy.AI_CONNECT}
          </Button>
        </>
      )}
    </RowShell>
  );
}

function SyncRow({ row, current }: { row: SetupRow; current: boolean }) {
  const setSettingsRequest = useAppStore((s) => s.setSettingsRequest);
  const navigateTo = useAppStore((s) => s.navigateTo);
  const setWelcomeVisibility = useAppStore((s) => s.setWelcomeVisibility);
  return (
    <RowShell status={row.status} current={current} title={copy.SYNC_TITLE} optional done={copy.SYNC_DONE}>
      <p>{copy.SYNC_OPEN}</p>
      <Button
        size="xs"
        variant="outline"
        onClick={() => {
          setWelcomeVisibility("closed");
          setSettingsRequest("sync-setup");
          navigateTo("settings");
        }}
      >
        {copy.SYNC_SET_UP}
      </Button>
    </RowShell>
  );
}

function YoureSet() {
  const bindings = useAppStore((s) => s.settings.shortcutBindings);
  const slot = useAppStore((s) => s.settings.dictation.slots[0]);
  const record = formatGlobalShortcutDisplay(getBinding("global.new-session", bindings));
  const dictate = slot
    ? formatGlobalShortcutDisplay(bindings[`global.dictation-${slot.id}`] ?? slot.defaultBinding ?? "")
    : "";
  return <p className="mt-6 text-xs text-muted-foreground">{copy.YOURE_SET(record, dictate)}</p>;
}

function AnalyticsLine({ onLeave }: { onLeave: () => void }) {
  const setSettingsRequest = useAppStore((s) => s.setSettingsRequest);
  const navigateTo = useAppStore((s) => s.navigateTo);
  return (
    <p className="text-2xs leading-relaxed text-muted-foreground">
      {ANALYTICS_SUMMARY} {ANALYTICS_DEFAULT}{" "}
      <Button
        variant="inline"
        size="inline"
        className="underline underline-offset-2"
        onClick={() => {
          onLeave();
          setSettingsRequest("about");
          navigateTo("settings");
        }}
      >
        {copy.WHAT_LEAVES_LINK}
      </Button>
    </p>
  );
}
