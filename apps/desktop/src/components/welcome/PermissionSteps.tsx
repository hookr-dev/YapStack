import { useEffect, useRef, useState } from "react";
import { Mic, MicOff, ShieldCheck, Volume2 } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { useCaptureLevels } from "@/hooks/useCaptureLevels";
import { openPrivacyPane } from "@/lib/os-permissions";
import { stepStatus } from "@/lib/setup-checklist";
import { cn, isMac } from "@/lib/utils";
import { DrawnCheck, Group, Note, Row, Spinner, Status, StepScreen } from "./SetupFrame";
import { useSetupFlow } from "./setup-flow";
import * as copy from "./welcome-copy";

/// RMS the mic check counts as a voice; the meter's own floor is lower.
const HEARD_RMS = 0.01;
/// Polls (100 ms each) above HEARD_RMS before the check says it heard you.
const HEARD_POLLS = 4;
const METER_BARS = 36;

export function MicStep({ heard, onHeard }: { heard: boolean; onHeard: () => void }) {
  const { next } = useSetupFlow();
  const permission = useAppStore((s) => s.osPermissions?.microphone ?? "Unavailable");
  const restartCapture = useAppStore((s) => s.restartCapture);
  const [asking, setAsking] = useState(false);
  const [waiting, setWaiting] = useState(false);

  // A mic turned on in System Settings reaches capture only when it reopens.
  const wasDenied = useRef(permission === "Denied");
  useEffect(() => {
    if (permission === "Granted" && wasDenied.current) void restartCapture();
    wasDenied.current = permission === "Denied";
  }, [permission, restartCapture]);

  // Only a Mac asks first; elsewhere the mic is either working or blocked
  // by the Windows step before this one.
  const allowed = !isMac || permission === "Granted";
  const title = isMac ? copy.MIC_TITLE : copy.MIC_TITLE_WINDOWS;
  const body = isMac ? copy.MIC_BODY : copy.MIC_BODY_WINDOWS;

  if (allowed) {
    return (
      <StepScreen
        glyph={<Mic aria-hidden />}
        title={title}
        body={body}
        primary={{ label: copy.CONTINUE, run: next, disabled: !heard }}
        secondary={heard ? null : { label: copy.SKIP, run: next }}
      >
        <Group>
          <Row>
            <LiveMeter onHeard={onHeard} />
          </Row>
          <Row end={<DevicePicker />}>
            {heard ? (
              <Status ok mark={<DrawnCheck />}>
                {copy.MIC_HEARD}
              </Status>
            ) : (
              <Status mark={<span className="size-1.5 shrink-0 animate-in fade-in rounded-full bg-capture duration-500" />}>
                {copy.MIC_SAY_SOMETHING}
              </Status>
            )}
          </Row>
        </Group>
      </StepScreen>
    );
  }

  if (permission === "Denied") {
    return (
      <StepScreen
        glyph={<Mic aria-hidden />}
        title={title}
        body={body}
        primary={{
          label: copy.OPEN_SYSTEM_SETTINGS,
          run: () => {
            setWaiting(true);
            void openPrivacyPane("Microphone");
          },
          disabled: waiting,
        }}
        secondary={{ label: copy.SKIP_FOR_NOW, run: next }}
      >
        <Group>
          <Row lead={<MicOff aria-hidden />} title={copy.MIC_OFF} detail={copy.MIC_OFF_HOW} />
          {waiting && (
            <Row>
              <Status mark={<Spinner />}>{copy.MIC_WAITING}</Status>
            </Row>
          )}
        </Group>
      </StepScreen>
    );
  }

  return (
    <StepScreen
      glyph={<Mic aria-hidden />}
      title={title}
      body={body}
      primary={{
        label: copy.MIC_ALLOW,
        run: () => {
          // Opening the mic is what makes macOS ask.
          setAsking(true);
          void restartCapture();
        },
        disabled: asking,
      }}
    >
      <Group>
        <Row>
          <Meter levels={null} />
        </Row>
        <Row end={<DevicePicker />}>
          <Status>{asking ? copy.MIC_ASKING : copy.MIC_NOTHING_RECORDED}</Status>
        </Row>
      </Group>
    </StepScreen>
  );
}

/// The mic's last few seconds as a moving row of bars, and the moment it
/// hears a voice.
function LiveMeter({ onHeard }: { onHeard: () => void }) {
  const sample = useCaptureLevels();
  const [levels, setLevels] = useState<number[]>(() => Array(METER_BARS).fill(0));
  const loud = useRef(0);

  useEffect(() => {
    const { mic } = sample;
    if (mic === null) return;
    setLevels((prev) => [...prev.slice(1), mic]);
    loud.current = mic > HEARD_RMS ? loud.current + 1 : loud.current;
    if (loud.current === HEARD_POLLS) onHeard();
  }, [sample, onHeard]);

  return <Meter levels={levels} />;
}

function Meter({ levels }: { levels: number[] | null }) {
  return (
    <div className="flex h-[26px] items-center gap-0.5" aria-hidden>
      {(levels ?? Array<number>(METER_BARS).fill(0)).map((rms, i) => (
        <i
          key={i}
          className={cn(
            "w-[3px] rounded-full transition-[height] duration-75 ease-linear",
            levels ? "bg-foreground" : "bg-foreground/15",
          )}
          // Square root, as the level meter does, so a speaking voice fills it.
          style={{ height: 3 + Math.min(1, Math.sqrt(rms) * 1.4) * 22 }}
        />
      ))}
    </div>
  );
}

function DevicePicker() {
  const selected = useAppStore((s) => s.settings.selectedMicDeviceId);
  const devices = useAppStore((s) => s.devices);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const inputs = devices.filter((d) => d.device_type === "Input");
  return (
    <Select
      value={selected ?? "__default"}
      onValueChange={(v) => updateSettings({ selectedMicDeviceId: v === "__default" ? null : v })}
    >
      <SelectTrigger aria-label={copy.DEVICE_LABEL} className="data-[size=default]:h-6 max-w-[240px] gap-1.5 rounded-md bg-card py-0 pr-1.5 pl-2.5 text-[13px] text-foreground">
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        <SelectItem value="__default" className="text-[13px]">
          {copy.DEFAULT_DEVICE}
        </SelectItem>
        {inputs.map((d) => (
          <SelectItem key={d.id ?? d.name} value={d.id ?? d.name} className="text-[13px]">
            {d.name}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

export function WindowsMicStep() {
  const { next, rows } = useSetupFlow();
  const status = stepStatus(rows, "windows-mic");
  const restartCapture = useAppStore((s) => s.restartCapture);
  const [opened, setOpened] = useState(false);

  // Windows reads the switch from capture, so coming back from Settings
  // reopens capture to read it again.
  const blocked = status === "blocked";
  useEffect(() => {
    if (!opened || !blocked) return;
    const onFocus = () => void restartCapture();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [opened, blocked, restartCapture]);

  const on = status === "done";
  const end = on ? (
    <Status ok mark={<DrawnCheck />}>
      {copy.WINDOWS_MIC_ON}
    </Status>
  ) : blocked && !opened ? (
    <span>{copy.WINDOWS_MIC_OFF}</span>
  ) : (
    <Spinner />
  );

  return (
    <StepScreen
      glyph={<ShieldCheck aria-hidden />}
      title={copy.WINDOWS_MIC_TITLE}
      body={copy.WINDOWS_MIC_BODY}
      primary={
        on
          ? { label: copy.CONTINUE, run: next }
          : {
              label: copy.OPEN_WINDOWS_SETTINGS,
              run: () => {
                setOpened(true);
                void openPrivacyPane("Microphone");
              },
              disabled: !blocked,
            }
      }
      secondary={on ? null : { label: copy.SKIP_FOR_NOW, run: next }}
    >
      <Group>
        <Row lead={<ShieldCheck aria-hidden />} title={copy.WINDOWS_MIC_SWITCH} detail={copy.WINDOWS_MIC_WHERE} end={end} />
        {blocked && (
          <Row detail={opened ? copy.WINDOWS_MIC_WAITING : copy.WINDOWS_MIC_BLOCKED} />
        )}
      </Group>
    </StepScreen>
  );
}

export function SystemAudioStep({ asked, onAsk }: { asked: boolean; onAsk: () => void }) {
  const { next, rows } = useSetupFlow();
  const status = stepStatus(rows, "system-audio");
  const micReady = stepStatus(rows, "mic") === "done";
  const captureSource = useAppStore((s) => s.settings.captureSource);
  const request = useAppStore((s) => s.requestScreenCaptureIfUndetermined);

  const end =
    status === "done" ? (
      <Status ok mark={<DrawnCheck />}>
        {copy.ALLOWED}
      </Status>
    ) : status === "blocked" ? (
      copy.OFF
    ) : (
      copy.NOT_SET_UP
    );
  // The store reads an answer given this launch as off until a relaunch.
  const note =
    status === "done"
      ? null
      : asked
        ? copy.SYSTEM_AUDIO_NOTE_ASKED
        : status === "blocked"
          ? copy.SYSTEM_AUDIO_NOTE_OFF
          : copy.SYSTEM_AUDIO_NOTE_OPEN;

  return (
    <StepScreen
      glyph={<Volume2 aria-hidden />}
      title={copy.SYSTEM_AUDIO_TITLE}
      body={copy.SYSTEM_AUDIO_BODY}
      primary={
        status === "open"
          ? {
              label: copy.SYSTEM_AUDIO_ALLOW,
              run: () => {
                onAsk();
                request(captureSource);
              },
            }
          : { label: copy.CONTINUE, run: next }
      }
      secondary={
        status === "open"
          ? { label: copy.SKIP, run: next }
          : status === "blocked" && !asked
            ? { label: copy.OPEN_SYSTEM_SETTINGS, run: () => void openPrivacyPane("ScreenRecording") }
            : null
      }
    >
      <Group>
        <Row
          lead={<Mic aria-hidden />}
          title={copy.SYSTEM_AUDIO_YOU}
          detail={copy.SYSTEM_AUDIO_YOU_FROM}
          end={micReady ? copy.READY : copy.NOT_SET_UP}
        />
        <Row
          lead={<Volume2 aria-hidden />}
          title={copy.SYSTEM_AUDIO_OTHERS}
          detail={copy.SYSTEM_AUDIO_OTHERS_FROM}
          end={end}
        />
      </Group>
      {note && <Note>{note}</Note>}
    </StepScreen>
  );
}
