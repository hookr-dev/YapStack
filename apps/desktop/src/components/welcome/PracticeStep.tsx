import { useCallback, useEffect, useMemo, useRef, useState, type PointerEvent, type ReactNode } from "react";
import { dictationBinding } from "@/lib/shortcuts";
import { Check, Keyboard } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { useCaptureLevels } from "@/hooks/useCaptureLevels";
import { setDictationTarget } from "@/lib/dictation-target";
import { EVENTS, listenEvent, type BubbleState } from "@/lib/events";
import { openPrivacyPane } from "@/lib/os-permissions";
import { stepStatus } from "@/lib/setup-checklist";
import { cn, isMac } from "@/lib/utils";
import { DrawnCheck, ProgressBar, SMALL_BUTTON, Spinner, Status, StepScreen } from "./SetupFrame";
import { shortcutKeycaps, useSetupFlow } from "./setup-flow";
import * as copy from "./welcome-copy";

/// How long the field's pill holds a finished or failed state.
const HUD_HOLD_MS = 1400;
/// The delay between typed words, so a dictation reads as being typed.
const WORD_MS = 55;

type Hud =
  | { kind: "idle" }
  | { kind: "recording"; since: number }
  | { kind: "busy" }
  | { kind: "message"; text: string; ok: boolean };

/// What the pill in the field shows for each state the dictation reports.
/// Delivery is shown when the words land, not from the state event.
const HUD_FOR: Partial<Record<BubbleState, (now: number) => Hud>> = {
  recording: (now) => ({ kind: "recording", since: now }),
  transcribing: () => ({ kind: "busy" }),
  processing: () => ({ kind: "busy" }),
  "no-speech": () => ({ kind: "message", text: copy.HUD_NO_SPEECH, ok: false }),
  "no-input": () => ({ kind: "message", text: copy.HUD_NO_INPUT, ok: false }),
  error: () => ({ kind: "message", text: copy.HUD_FAILED, ok: false }),
  cancelled: () => ({ kind: "idle" }),
};

export function PracticeStep() {
  const { next, go, rows } = useSetupFlow();
  const dictation = useAppStore((s) => s.settings.dictation);
  const bindings = useAppStore((s) => s.settings.shortcutBindings);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const enginePhase = useAppStore((s) => s.enginePhase);
  const percent = useAppStore((s) => Math.round(s.modelDownloadProgress ?? 0));
  const autoSetup = useAppStore((s) => s.autoSetup);
  const micPermission = useAppStore((s) => s.osPermissions?.microphone ?? "Unavailable");
  const hasDictated = stepStatus(rows, "practice") === "done";

  const slot = dictation.slots[0];
  const binding = slot ? dictationBinding(slot, bindings) : "";
  const keys = useMemo(() => shortcutKeycaps(binding), [binding]);

  const [text, setText] = useState("");
  const [delivered, setDelivered] = useState(false);
  const [hud, setHud] = useState<Hud>({ kind: "idle" });
  const [held, setHeld] = useState<ReadonlySet<number>>(new Set());
  const fieldRef = useRef<HTMLTextAreaElement>(null);
  const holdingRef = useRef(false);
  const typingRef = useRef<number | undefined>(undefined);

  const tried = delivered || hasDictated;
  // Only a Mac asks for the mic first; Windows' block shows as denied.
  const micReady = micPermission === "Granted" || (!isMac && micPermission !== "Denied");
  const ready = dictation.enabled && micReady && enginePhase === "ready";

  // Words dictated here are typed into the field rather than pasted.
  const typeIn = useCallback((dictated: string) => {
    const words = dictated.split(/\s+/).filter(Boolean);
    if (words.length === 0) return;
    window.clearInterval(typingRef.current);
    let i = 0;
    const timer = window.setInterval(() => {
      const word = words[i++];
      setText((t) => (t && !/\s$/.test(t) ? `${t} ${word}` : `${t}${word}`));
      if (i >= words.length) {
        window.clearInterval(timer);
        setDelivered(true);
        setHud({ kind: "message", text: copy.HUD_PASTED, ok: true });
      }
    }, WORD_MS);
    typingRef.current = timer;
  }, []);

  useEffect(
    () => () => {
      window.clearInterval(typingRef.current);
      setDictationTarget(null);
    },
    [],
  );

  useEffect(() => {
    const unlisten = listenEvent(EVENTS.DICTATION_STATE, ({ state }) => {
      const nextHud = HUD_FOR[state]?.(Date.now());
      if (nextHud) setHud(nextHud);
    });
    return () => void unlisten.then((fn) => fn());
  }, []);

  // A finished or failed pill clears itself.
  useEffect(() => {
    if (hud.kind !== "message") return;
    const timer = window.setTimeout(() => setHud({ kind: "idle" }), HUD_HOLD_MS);
    return () => window.clearTimeout(timer);
  }, [hud]);

  // The keycaps follow the keys. The OS keeps the shortcut's last key to
  // itself, so a running dictation lights them all.
  useEffect(() => {
    const press = (down: boolean) => (e: KeyboardEvent) => {
      const index = keys.findIndex((k) => k.matches(e));
      if (index < 0) return;
      setHeld((prev) => {
        const nextHeld = new Set(prev);
        if (down) nextHeld.add(index);
        else nextHeld.delete(index);
        return nextHeld;
      });
    };
    const onDown = press(true);
    const onUp = press(false);
    const onBlur = () => setHeld(new Set());
    window.addEventListener("keydown", onDown);
    window.addEventListener("keyup", onUp);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onDown);
      window.removeEventListener("keyup", onUp);
      window.removeEventListener("blur", onBlur);
    };
  }, [keys]);

  const holdToTalk = (e: PointerEvent) => {
    e.preventDefault();
    if (!slot || holdingRef.current) return;
    fieldRef.current?.focus();
    holdingRef.current = true;
    window.dispatchEvent(new CustomEvent("yapstack:dictation-start", { detail: { slotId: slot.id } }));
    window.addEventListener(
      "pointerup",
      () => {
        holdingRef.current = false;
        window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
      },
      { once: true },
    );
  };

  let below: ReactNode;
  if (!dictation.enabled) {
    below = (
      <Status>
        {copy.PRACTICE_OFF}
        <Button
          variant="ghost"
          className={cn(SMALL_BUTTON, "ml-1 text-foreground")}
          onClick={() => updateSettings({ dictation: { ...dictation, enabled: true } })}
        >
          {copy.TURN_ON}
        </Button>
      </Status>
    );
  } else if (!micReady) {
    below = (
      <Status>
        {copy.PRACTICE_NEEDS_MIC}
        <Button variant="ghost" className={cn(SMALL_BUTTON, "ml-1 text-foreground")} onClick={() => go("mic")}>
          {copy.SET_UP_MIC}
        </Button>
      </Status>
    );
  } else if (enginePhase === "error") {
    below = (
      <Status>
        {copy.SPEECH_FAILED}
        <Button
          variant="ghost"
          className={cn(SMALL_BUTTON, "ml-1 text-foreground")}
          onClick={() => void autoSetup({ retry: true }).catch(() => {})}
        >
          {copy.TRY_AGAIN}
        </Button>
      </Status>
    );
  } else if (enginePhase !== "ready") {
    below = (
      <div className="flex items-center gap-2.5 text-2xs text-muted-foreground tabular-nums">
        <span>{copy.PRACTICE_WAITING}</span>
        {enginePhase === "downloading" && (
          <>
            <ProgressBar percent={percent} className="w-[120px]" />
            <span>{percent}%</span>
          </>
        )}
      </div>
    );
  } else if (tried) {
    below = (
      <Status ok big mark={<DrawnCheck className="size-4" />}>
        {copy.PRACTICE_DONE}
      </Status>
    );
  } else {
    below = (
      <>
        <Status>{copy.PRACTICE_HINT}</Status>
        <Button variant="outline" className={SMALL_BUTTON} onPointerDown={holdToTalk}>
          {copy.HOLD_TO_TALK}
        </Button>
      </>
    );
  }

  const recording = hud.kind === "recording";
  return (
    <StepScreen
      glyph={<Keyboard aria-hidden />}
      title={copy.PRACTICE_TITLE}
      body={dictation.activationMode === "toggle" ? copy.PRACTICE_TOGGLE_BODY : copy.PRACTICE_BODY}
      primary={{ label: copy.CONTINUE, run: next, disabled: !tried }}
      secondary={tried ? null : { label: copy.SKIP, run: next }}
    >
      <div className="mt-5 flex gap-2" aria-label={binding} role="img">
        {keys.map((k, i) => (
          <div key={i} className="flex items-center gap-2">
            {i > 0 && <span className="text-muted-foreground" aria-hidden>+</span>}
            <Keycap glyph={k.glyph} word={k.word} down={recording || held.has(i)} />
          </div>
        ))}
      </div>
      <div className="relative mt-3.5">
        <textarea
          ref={fieldRef}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onFocus={() => setDictationTarget(typeIn)}
          onBlur={() => setDictationTarget(null)}
          disabled={!ready}
          aria-label={copy.PRACTICE_FIELD}
          placeholder={ready ? copy.PRACTICE_PLACEHOLDER : copy.PRACTICE_FIELD}
          className="block h-[68px] w-full resize-none rounded-lg bg-card px-3 py-2.5 ring-[0.5px] ring-foreground/15 outline-none placeholder:text-muted-foreground focus:ring-2 focus:ring-foreground/40 disabled:opacity-55"
        />
        <FieldPill hud={hud} />
      </div>
      <div className="mt-2.5 flex min-h-6 items-center gap-2.5">{below}</div>
      {tried && isMac && <PasteAsk />}
    </StepScreen>
  );
}

function Keycap({ glyph, word, down }: { glyph: string; word: string; down: boolean }) {
  return (
    <div
      className={cn(
        "flex h-[46px] min-w-[46px] flex-col items-center justify-center rounded-[9px] px-2.5 transition-[transform,background-color,color] duration-75",
        down
          ? "translate-y-0.5 bg-primary text-primary-foreground ring-[0.5px] ring-foreground/30"
          : "bg-card shadow-[0_0_0_0.5px_var(--border),0_2px_0_var(--border)] dark:bg-foreground/15",
      )}
    >
      <b className="text-[17px] leading-[18px] font-medium">{glyph}</b>
      {word && (
        <span className={cn("mt-0.5 text-2xs leading-3", down ? "opacity-70" : "text-muted-foreground")}>{word}</span>
      )}
    </div>
  );
}

/// The dictation pill, shown inside the field the words go to.
function FieldPill({ hud }: { hud: Hud }) {
  const shown = hud.kind !== "idle";
  return (
    <div
      role="status"
      aria-live="polite"
      className={cn(
        "pointer-events-none absolute right-2.5 bottom-3 flex h-8 items-center gap-2 rounded-full bg-black/80 px-3 text-xs font-medium text-white/90 shadow-lg backdrop-blur-xl backdrop-saturate-150 transition-[opacity,transform] duration-(--duration-state) ease-(--ease-state)",
        shown ? "opacity-100" : "translate-y-1 scale-95 opacity-0",
      )}
    >
      {hud.kind === "recording" && <Recording since={hud.since} />}
      {hud.kind === "busy" && (
        <>
          <Spinner className="text-white/90" />
          <span>{copy.HUD_TRANSCRIBING}</span>
        </>
      )}
      {hud.kind === "message" && (
        <>
          {hud.ok && <Check className="size-3.5" aria-hidden />}
          <span>{hud.text}</span>
        </>
      )}
    </div>
  );
}

function Recording({ since }: { since: number }) {
  const { mic } = useCaptureLevels();
  const [now, setNow] = useState(since);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 250);
    return () => window.clearInterval(timer);
  }, []);
  const seconds = Math.max(0, Math.floor((now - since) / 1000));
  const level = Math.min(1, Math.sqrt(mic ?? 0) * 1.4);
  return (
    <>
      <span className="size-1.5 rounded-full bg-capture" aria-hidden />
      <span className="flex h-3.5 items-center gap-[3px]" aria-hidden>
        {[0.6, 1, 0.8, 0.5, 0.7].map((weight, i) => (
          <i
            key={i}
            className="w-0.5 rounded-full bg-white/90 transition-[height] duration-100"
            style={{ height: 3 + level * weight * 11 }}
          />
        ))}
      </span>
      <span>{copy.HUD_DICTATING}</span>
      <span className="text-capture tabular-nums">
        {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, "0")}
      </span>
    </>
  );
}

/// Asked once the first dictation lands: paste into other apps needs a
/// permission our own field didn't.
function PasteAsk() {
  const { rows } = useSetupFlow();
  const status = rows.find((r) => r.id === "paste")?.status;
  const automationDenied = useAppStore((s) => s.osPermissions?.automation === "Denied");
  if (!status) return null;
  return (
    <div className="mt-3.5 flex items-center gap-3 rounded-lg bg-card px-3 py-2.5">
      <div className="flex-1">
        <span className="block">{copy.PASTE_ASK}</span>
        <span className="mt-0.5 block text-2xs leading-[14px] text-muted-foreground">
          {status === "blocked" ? copy.PASTE_ASK_OFF : copy.PASTE_ASK_OPEN}
        </span>
      </div>
      {status === "done" ? (
        <Status ok mark={<DrawnCheck />}>
          {copy.ALLOWED}
        </Status>
      ) : (
        <Button
          variant="outline"
          className={SMALL_BUTTON}
          onClick={() => void openPrivacyPane(automationDenied ? "Automation" : "Accessibility")}
        >
          {copy.OPEN_SYSTEM_SETTINGS}
        </Button>
      )}
    </div>
  );
}
