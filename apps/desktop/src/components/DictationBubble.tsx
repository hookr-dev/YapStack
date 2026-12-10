import { useEffect, useState } from "react";
import { Loader2 } from "lucide-react";
import { YapStackIcon } from "@/components/YapStackIcon";
import { EVENTS, listenEvent, type BubbleState } from "@/lib/events";
import { useOverlayStyles } from "@/hooks/useOverlayStyles";
import { useShellPresence } from "@/hooks/useShellPresence";
import { cn } from "@/lib/utils";

/** What a bubble state means, which picks its colours: amber only while
 *  capturing, neutral while working, ink for a brief good outcome, red
 *  only for a failure. */
type Tone = "capture" | "working" | "success" | "neutral" | "error";

const TONE: Record<Tone, { ring: string; text: string }> = {
  capture: { ring: "ring-capture animate-presence-pulse", text: "text-foreground" },
  working: { ring: "ring-muted-foreground", text: "text-muted-foreground" },
  success: { ring: "ring-foreground/60", text: "text-foreground" },
  neutral: { ring: "ring-muted-foreground/50", text: "text-muted-foreground" },
  error: { ring: "ring-destructive", text: "text-destructive" },
};

const STATES: Record<BubbleState, { label?: string; tone: Tone }> = {
  // Labelled with the slot's name, else the presence words.
  recording: { tone: "capture" },
  // Still capturing, just hearing nothing.
  "no-input": { label: "No audio detected", tone: "capture" },
  transcribing: { label: "Transcribing", tone: "working" },
  processing: { label: "Processing", tone: "working" },
  pasted: { label: "Pasted", tone: "success" },
  copied: { label: "Copied", tone: "success" },
  "note-created": { label: "Note Created", tone: "success" },
  "no-speech": { label: "No Speech", tone: "neutral" },
  cancelled: { label: "Cancelled", tone: "neutral" },
  error: { label: "Failed", tone: "error" },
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

  const { label: fixed, tone } = STATES[state];
  const label = state === "recording" ? slotName || presence?.title : fixed;

  return (
    <div className="flex h-screen w-screen items-center justify-center bg-transparent">
      <div className="flex items-center gap-2.5 rounded-full bg-background p-2 shadow-lg border border-border">
        <div
          data-tone={tone}
          className={cn(
            "flex h-5 w-5 shrink-0 items-center justify-center rounded-full ring-2 transition-colors duration-(--duration-state) ease-(--ease-state)",
            TONE[tone].ring,
          )}
        >
          {tone === "working" ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin text-muted-foreground motion-reduce:animate-none" />
          ) : (
            <YapStackIcon className="h-3.5 w-3.5 text-foreground translate-y-[0.5px]" />
          )}
        </div>
        <span
          className={cn(
            "text-2xs font-medium whitespace-nowrap pr-1 transition-colors duration-(--duration-state) ease-(--ease-state)",
            TONE[tone].text,
          )}
        >
          {label}
        </span>
      </div>
    </div>
  );
}
