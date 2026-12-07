import { useEffect, useState } from "react";
import { YapStackIcon } from "@/components/YapStackIcon";
import { EVENTS, listenEvent, type BubbleState } from "@/lib/events";
import { useOverlayStyles } from "@/hooks/useOverlayStyles";
import { useShellPresence } from "@/hooks/useShellPresence";

// The text was delivered without its AI rewrite.
const AI_FAILED_STYLE = {
  ringColor: "ring-destructive",
  textColor: "text-destructive",
  glow: "shadow-[0_0_12px_color-mix(in_oklab,var(--destructive)_50%,transparent)]",
};

const stateConfig: Record<
  BubbleState,
  { label?: string; ringColor: string; textColor: string; animate?: string }
> = {
  // Labelled with the slot's name, else the presence words.
  recording: {
    ringColor: "ring-capture",
    textColor: "text-foreground",
    animate: "animate-pulse",
  },
  transcribing: {
    label: "Transcribing",
    ringColor: "ring-muted-foreground",
    textColor: "text-muted-foreground",
    animate: "animate-pulse",
  },
  processing: {
    label: "Processing",
    ringColor: "ring-muted-foreground",
    textColor: "text-muted-foreground",
    animate: "animate-pulse",
  },
  pasted: {
    label: "Pasted",
    ringColor: "ring-foreground/60",
    textColor: "text-foreground",
  },
  copied: {
    label: "Copied",
    ringColor: "ring-foreground/60",
    textColor: "text-foreground",
  },
  "note-created": {
    label: "Note Created",
    ringColor: "ring-foreground/60",
    textColor: "text-foreground",
  },
  "pasted-raw": { label: "AI failed · pasted as spoken", ...AI_FAILED_STYLE },
  "copied-raw": { label: "AI failed · copied as spoken", ...AI_FAILED_STYLE },
  "note-created-raw": { label: "AI failed · saved as spoken", ...AI_FAILED_STYLE },
  "paste-blocked": {
    label: "Paste needs permission · copied",
    ringColor: "ring-destructive",
    textColor: "text-destructive",
  },
  "no-speech": {
    label: "No Speech",
    ringColor: "ring-muted-foreground/50",
    textColor: "text-muted-foreground",
  },
  "no-input": {
    label: "No audio detected",
    ringColor: "ring-muted-foreground/50",
    textColor: "text-muted-foreground",
    animate: "animate-pulse",
  },
  error: {
    label: "Failed",
    ringColor: "ring-destructive",
    textColor: "text-destructive",
  },
  cancelled: {
    label: "Cancelled",
    ringColor: "ring-muted-foreground/50",
    textColor: "text-muted-foreground",
  },
};

export function DictationBubble() {
  const [state, setState] = useState<BubbleState>("recording");
  const [slotName, setSlotName] = useState<string>("");
  const presence = useShellPresence();
  useOverlayStyles();

  useEffect(() => {
    const unlisten = listenEvent(EVENTS.DICTATION_STATE, (payload) => {
      setState(payload.state);
      if (payload.slotName) {
        setSlotName(payload.slotName);
      }
    });

    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  const config = stateConfig[state];
  const label =
    state === "recording" ? slotName || presence?.title : config.label;

  return (
    <div className="flex h-screen w-screen items-center justify-center bg-transparent">
      <div className="flex items-center gap-2.5 rounded-full bg-background p-2 shadow-lg border border-border">
        <div
          className={`flex h-5 w-5 shrink-0 items-center justify-center rounded-full ring-2 ${config.ringColor} ${config.animate ?? ""} transition-colors duration-(--duration-state) ease-(--ease-state)`}
        >
          <YapStackIcon className="h-3.5 w-3.5 text-foreground translate-y-[0.5px]" />
        </div>
        <span
          className={`text-[11px] font-medium ${config.textColor} whitespace-nowrap pr-1 transition-colors duration-(--duration-state) ease-(--ease-state)`}
        >
          {label}
        </span>
      </div>
    </div>
  );
}
