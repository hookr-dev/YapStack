import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { X } from "lucide-react";
import { EVENTS, listenEvent, type BubbleState, type DictationStateEvent } from "@/lib/events";
import { useOverlayStyles } from "@/hooks/useOverlayStyles";
import { formatTime, isMac } from "@/lib/utils";

type Glyph = "live" | "spinner" | "check" | "xmark" | "none";

/** Everything the pill shows for one dictation state. `retry` adds the
 *  slot's shortcut as the way to try again. */
const STATES: Record<BubbleState, { glyph: Glyph; text?: string; note?: string; retry?: boolean }> = {
  recording: { glyph: "live" },
  "no-input": { glyph: "live", note: "No sound from the mic" },
  transcribing: { glyph: "spinner", text: "Transcribing" },
  processing: { glyph: "spinner", text: "Processing" },
  pasted: { glyph: "check", text: "Pasted" },
  copied: { glyph: "check", text: "Copied", note: `paste with ${isMac ? "⌘V" : "Ctrl+V"}` },
  "note-created": { glyph: "check", text: "Saved as a note" },
  "no-speech": { glyph: "xmark", text: "Didn't catch that", retry: true },
  error: { glyph: "xmark", text: "Dictation failed", retry: true },
  cancelled: { glyph: "none", note: "Cancelled" },
};

const CAPSULE_RADIUS = 16;
const BAR_COUNT = 9;
const CENTER = (BAR_COUNT - 1) / 2;
const REST_SCALE = 0.18;

/** The mic level as a ripple: the newest level sits in the middle bar and
 *  older ones move outward, tapering toward the ends. */
function LevelBars() {
  const [history, setHistory] = useState<number[]>(() => Array(CENTER + 1).fill(0));

  useEffect(() => {
    const unlisten = listenEvent(EVENTS.AUDIO_LEVEL, ({ source, level }) => {
      if (source === "mic") setHistory((h) => [level, ...h.slice(0, CENTER)]);
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  return (
    <span className="flex h-[18px] items-center gap-[2.5px]" aria-hidden>
      {Array.from({ length: BAR_COUNT }, (_, i) => {
        const age = Math.abs(i - CENTER);
        const taper = 1 - (age / BAR_COUNT) * 0.9;
        const scale = Math.max(REST_SCALE, history[age] * taper);
        return (
          <i
            key={i}
            data-testid="level-bar"
            className="h-full w-[2.5px] rounded-full bg-hud-foreground transition-transform duration-[70ms] ease-linear motion-reduce:transition-none"
            style={{ transform: `scaleY(${scale.toFixed(3)})` }}
          />
        );
      })}
    </span>
  );
}

function Elapsed({ since }: { since: number }) {
  const [now, setNow] = useState(since);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 250);
    return () => window.clearInterval(timer);
  }, []);
  return <span className="tabular-nums text-hud-muted">{formatTime((now - since) / 1000)}</span>;
}

function Spinner() {
  return (
    <svg
      viewBox="0 0 16 16"
      className="size-3.5 shrink-0 animate-spin fill-none stroke-current [stroke-linecap:round] [stroke-width:1.6] motion-reduce:[animation-duration:2.4s]"
      aria-hidden
    >
      <circle cx="8" cy="8" r="6" opacity="0.25" />
      <path d="M8 2a6 6 0 0 1 6 6" />
    </svg>
  );
}

function Check() {
  return (
    <svg
      viewBox="0 0 16 16"
      className="size-3.5 shrink-0 fill-none stroke-current [stroke-linecap:round] [stroke-linejoin:round] [stroke-width:1.8]"
      aria-hidden
    >
      <path d="M3.5 8.5l3 3 6-7" className="animate-stroke-draw [stroke-dasharray:16]" />
    </svg>
  );
}

function Glyph({ glyph }: { glyph: Glyph }) {
  switch (glyph) {
    case "live":
      return (
        <>
          <span className="size-[7px] shrink-0 rounded-full bg-hud-capture" aria-hidden />
          <LevelBars />
        </>
      );
    case "spinner":
      return <Spinner />;
    case "check":
      return <Check />;
    case "xmark":
      return <X className="size-3.5 shrink-0 text-hud-destructive" strokeWidth={2} aria-hidden />;
    case "none":
      return null;
  }
}

/** Retry wording for a slot's shortcut, e.g. "hold ⌃⇧D to try again". */
function retryNote(shortcut: DictationStateEvent["shortcut"]): string | undefined {
  if (!shortcut) return undefined;
  return `${shortcut.hold ? "hold" : "press"} ${shortcut.keys} to try again`;
}

/** The floating dictation pill: a dark capsule that shows what the active
 *  dictation is doing, with the slot's name in a small tab on top. The
 *  capsule's width follows its content on a spring. */
export function DictationPill() {
  const [event, setEvent] = useState<DictationStateEvent>({ state: "recording" });
  const [startedAt, setStartedAt] = useState(() => Date.now());
  const capturingRef = useRef(false);
  useOverlayStyles();

  useEffect(() => {
    const unlisten = listenEvent(EVENTS.DICTATION_STATE, (payload) => {
      const capturing = STATES[payload.state].glyph === "live";
      if (capturing && !capturingRef.current) setStartedAt(Date.now());
      capturingRef.current = capturing;
      setEvent(payload);
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  const { glyph, text, note, retry } = STATES[event.state];
  const detail = retry ? retryNote(event.shortcut) : note;
  // One key per glyph, so a new glyph fades in while a timer or label
  // update within the same glyph doesn't restart the fade.
  const content: ReactNode = (
    <span key={glyph} className="flex items-center gap-2 animate-in fade-in duration-(--duration-state)">
      <Glyph glyph={glyph} />
      {text ? (
        <span>
          {text}
          {detail && <span className="text-hud-muted"> · {detail}</span>}
        </span>
      ) : (
        detail && <span className="text-hud-muted">{detail}</span>
      )}
      {glyph === "live" && !note && <Elapsed since={startedAt} />}
    </span>
  );

  // The capsule fits its content, and stays wide enough for the tab to sit
  // on its straight top edge, clear of the rounded ends.
  const contentRef = useRef<HTMLDivElement>(null);
  const tabRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState<number>();
  useLayoutEffect(() => {
    const measure = () => {
      const content = contentRef.current?.scrollWidth ?? 0;
      const tab = tabRef.current ? tabRef.current.offsetWidth + CAPSULE_RADIUS * 2 : 0;
      setWidth(Math.ceil(Math.max(content, tab)));
    };
    const observer = new ResizeObserver(measure);
    for (const el of [contentRef.current, tabRef.current]) if (el) observer.observe(el);
    measure();
    return () => observer.disconnect();
  }, [event.slotName]);

  return (
    <div className="flex h-screen w-screen flex-col items-center justify-end bg-transparent pb-5 font-medium text-hud-foreground select-none">
      {event.slotName && (
        <div
          ref={tabRef}
          className="flex h-[18px] max-w-48 items-center rounded-t-lg bg-hud px-2.5 text-2xs text-hud-muted backdrop-blur-xl backdrop-saturate-150"
        >
          <span className="truncate">{event.slotName}</span>
        </div>
      )}
      <div
        role="status"
        className="h-8 overflow-hidden rounded-full bg-hud shadow-[0_4px_16px_oklch(0_0_0/25%),inset_0_0_0_0.5px_var(--hud-edge)] backdrop-blur-xl backdrop-saturate-150 transition-[width] duration-(--duration-spring) ease-(--ease-spring)"
        style={{ width }}
      >
        <div
          ref={contentRef}
          className="mx-auto flex h-8 w-max items-center whitespace-nowrap pr-3 pl-2.5 text-xs leading-4"
        >
          {content}
        </div>
      </div>
    </div>
  );
}
