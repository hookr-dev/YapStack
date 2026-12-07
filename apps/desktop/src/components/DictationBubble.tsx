import { useEffect, useState } from "react";
import { YapStackIcon } from "@/components/YapStackIcon";
import { EVENTS, emitEvent, listenEvent, type BubbleState } from "@/lib/events";
import { useOverlayStyles } from "@/hooks/useOverlayStyles";

// The text was delivered without its AI rewrite.
const AI_FAILED_STYLE = {
  ringColor: "ring-destructive",
  textColor: "text-destructive",
  glow: "shadow-[0_0_12px_color-mix(in_oklab,var(--destructive)_50%,transparent)]",
};

const stateConfig: Record<
  BubbleState,
  { label: string; ringColor: string; textColor: string; glow: string; animate?: string }
> = {
  recording: {
    label: "Listening",
    ringColor: "ring-red-500",
    textColor: "text-red-400",
    glow: "shadow-[0_0_12px_rgba(239,68,68,0.5)]",
    animate: "animate-pulse",
  },
  transcribing: {
    label: "Transcribing",
    ringColor: "ring-blue-500",
    textColor: "text-blue-400",
    glow: "shadow-[0_0_12px_rgba(59,130,246,0.5)]",
    animate: "animate-pulse",
  },
  processing: {
    label: "Processing",
    ringColor: "ring-amber-500",
    textColor: "text-amber-400",
    glow: "shadow-[0_0_12px_rgba(245,158,11,0.5)]",
    animate: "animate-pulse",
  },
  pasted: {
    label: "Pasted",
    ringColor: "ring-green-500",
    textColor: "text-green-400",
    glow: "shadow-[0_0_12px_rgba(34,197,94,0.5)]",
  },
  copied: {
    label: "Copied",
    ringColor: "ring-green-500",
    textColor: "text-green-400",
    glow: "shadow-[0_0_12px_rgba(34,197,94,0.5)]",
  },
  "note-created": {
    label: "Note Created",
    ringColor: "ring-green-500",
    textColor: "text-green-400",
    glow: "shadow-[0_0_12px_rgba(34,197,94,0.5)]",
  },
  "pasted-raw": { label: "AI failed · pasted as spoken", ...AI_FAILED_STYLE },
  "copied-raw": { label: "AI failed · copied as spoken", ...AI_FAILED_STYLE },
  "note-created-raw": { label: "AI failed · saved as spoken", ...AI_FAILED_STYLE },
  "no-speech": {
    label: "No Speech",
    ringColor: "ring-yellow-500",
    textColor: "text-yellow-400",
    glow: "shadow-[0_0_12px_rgba(234,179,8,0.5)]",
  },
  "no-input": {
    label: "No audio detected",
    ringColor: "ring-yellow-500",
    textColor: "text-yellow-400",
    glow: "shadow-[0_0_12px_rgba(234,179,8,0.5)]",
    animate: "animate-pulse",
  },
  error: {
    label: "Failed",
    ringColor: "ring-red-500",
    textColor: "text-red-400",
    glow: "shadow-[0_0_12px_rgba(239,68,68,0.5)]",
  },
  cancelled: {
    label: "Cancelled",
    ringColor: "ring-zinc-500",
    textColor: "text-zinc-400",
    glow: "shadow-[0_0_12px_rgba(113,113,122,0.4)]",
  },
};

export function DictationBubble() {
  const [state, setState] = useState<BubbleState>("recording");
  const [slotName, setSlotName] = useState<string>("");
  const [reason, setReason] = useState<string | null>(null);
  useOverlayStyles();

  useEffect(() => {
    const unlisten = listenEvent(EVENTS.DICTATION_STATE, (payload) => {
      setState(payload.state);
      setReason(payload.reason ?? null);
      if (payload.slotName) {
        setSlotName(payload.slotName);
      }
    });

    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  const config = stateConfig[state];
  const label = state === "recording" && slotName ? slotName : config.label;

  const status = (
    <div className="flex items-center gap-2.5">
      <div
        className={`flex h-5 w-5 shrink-0 items-center justify-center rounded-full ring-2 ${config.ringColor} ${config.glow} ${config.animate ?? ""} transition-colors duration-300`}
      >
        <YapStackIcon className="h-3.5 w-3.5 text-white translate-y-[0.5px]" />
      </div>
      <span
        className={`text-[11px] font-medium ${config.textColor} whitespace-nowrap pr-1 transition-colors duration-300`}
      >
        {label}
      </span>
    </div>
  );

  return (
    <div className="flex h-screen w-screen items-center justify-center bg-transparent">
      {reason === null ? (
        <div className="rounded-full bg-background p-2 shadow-lg border border-white/[0.08]">
          {status}
        </div>
      ) : (
        <div className="flex max-w-[212px] flex-col items-start gap-1 rounded-2xl bg-background p-2 shadow-lg border border-white/[0.08]">
          {status}
          <p
            role="status"
            aria-live="polite"
            className="line-clamp-2 w-full min-w-0 break-words px-0.5 text-[11px] leading-snug text-muted-foreground"
          >
            {reason}
          </p>
          <button
            type="button"
            className="h-5 rounded-full bg-secondary px-2 text-[11px] font-medium text-secondary-foreground hover:bg-secondary/80"
            onClick={() => emitEvent(EVENTS.DICTATION_OPEN_AI_SETTINGS)}
          >
            Open provider
          </button>
        </div>
      )}
    </div>
  );
}
