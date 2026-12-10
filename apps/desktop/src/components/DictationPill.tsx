import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { X } from "lucide-react";
import { EVENTS, listenEvent, type BubbleState, type DictationStateEvent } from "@/lib/events";
import { useOverlayStyles } from "@/hooks/useOverlayStyles";
import { HUD_DROP_SHADOW, HUD_OUTER_EDGE } from "@/lib/hud";
import { TAB_FILLET, tabSegments } from "@/lib/tab-path";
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

const CAPSULE_HEIGHT = 32;
const CAPSULE_RADIUS = 16;
const TAB_HEIGHT = 18;
/** The 360px-wide window less the shadow's reach at each side. */
const MAX_WIDTH = 336;
const BAR_COUNT = 7;
const CENTER = (BAR_COUNT - 1) / 2;
const BAR_HEIGHT = 18;
const BAR_WIDTH = 3;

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
    <span className="flex h-[18px] items-center gap-0.5" aria-hidden>
      {Array.from({ length: BAR_COUNT }, (_, i) => {
        const age = Math.abs(i - CENTER);
        const taper = 1 - (age / BAR_COUNT) * 0.9;
        // Silence rests as a round dot, as tall as the bar is wide.
        const height = Math.max(BAR_WIDTH, history[age] * taper * BAR_HEIGHT);
        return (
          <i
            key={i}
            data-testid="level-bar"
            className="w-[3px] rounded-full bg-hud-foreground transition-[height] duration-[95ms] ease-(--ease-state) motion-reduce:transition-none"
            style={{ height: `${height.toFixed(2)}px` }}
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
  return (
    <span aria-hidden className="tabular-nums text-hud-muted">
      {formatTime((now - since) / 1000)}
    </span>
  );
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

/** The pill's outline: a `w`-wide capsule, with a `tab`-wide name tab
 *  standing on its top edge when `tab` is not 0. */
function silhouette(w: number, tab: number): string {
  const top = tab ? TAB_HEIGHT : 0;
  const bottom = top + CAPSULE_HEIGHT;
  const r = CAPSULE_RADIUS;
  // Mid-spring the capsule can be narrower than the tab needs; keep the tab
  // clear of the left end so the outline never folds over itself.
  const x0 = Math.max(r + TAB_FILLET, (w - tab) / 2);
  return [
    `M${r} ${top}`,
    ...(tab ? tabSegments(x0, tab, top, TAB_HEIGHT, -1) : []),
    `L${w - r} ${top}`,
    `A${r} ${r} 0 0 1 ${w - r} ${bottom}`,
    `L${r} ${bottom}`,
    `A${r} ${r} 0 0 1 ${r} ${top}Z`,
  ].join(" ");
}

/** The floating dictation pill: a dark capsule that shows what the active
 *  dictation is doing, with the slot's name in a tab on top, drawn as one
 *  outlined shape. The capsule's width follows its content on a spring. */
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
    <span key={glyph} className="flex min-w-0 items-center gap-2 animate-in fade-in duration-(--duration-state)">
      <Glyph glyph={glyph} />
      {text ? (
        <span className="min-w-0 truncate">
          {text}
          {detail && <span className="text-hud-muted"> · {detail}</span>}
        </span>
      ) : (
        detail && <span className="min-w-0 truncate text-hud-muted">{detail}</span>
      )}
      {glyph === "live" && !note && <Elapsed since={startedAt} />}
    </span>
  );

  // The capsule fits its content up to the window's width, and stays wide
  // enough for the tab and its fillets to sit on its straight top edge. The
  // outline is redrawn at the capsule's actual width on every resize, so it
  // follows the width's spring frame by frame.
  const shapeRef = useRef<HTMLDivElement>(null);
  const outlineRef = useRef<SVGPathElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const tabRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState<number>();
  // Unique per pill, so several pills can share a document.
  const id = useId();
  const outlineId = `${id}-outline`;
  const insideId = `${id}-inside`;
  useLayoutEffect(() => {
    const layout = () => {
      const tab = tabRef.current?.getBoundingClientRect().width ?? 0;
      const content = contentRef.current?.getBoundingClientRect().width ?? 0;
      const fitsTab = tab ? tab + 2 * (CAPSULE_RADIUS + TAB_FILLET) : 0;
      setWidth(Math.min(MAX_WIDTH, Math.ceil(Math.max(content, fitsTab))));
      const shape = shapeRef.current?.getBoundingClientRect().width ?? 0;
      outlineRef.current?.setAttribute("d", silhouette(shape, tab));
    };
    const observer = new ResizeObserver(layout);
    for (const el of [contentRef.current, tabRef.current, shapeRef.current]) if (el) observer.observe(el);
    layout();
    return () => observer.disconnect();
  }, [event.slotName]);

  return (
    <div className="flex h-screen w-screen flex-col items-center justify-end bg-transparent pb-6 font-medium text-hud-foreground select-none">
      <div
        ref={shapeRef}
        className="relative flex flex-col items-center transition-[width] duration-(--duration-spring) ease-(--ease-spring)"
        style={{ width }}
      >
        {/* One fill, one shadow, and a two-part edge: a dark line outside
            (its inner half hidden under the fill) and a light line inside
            (clipped to the shape). */}
        <svg aria-hidden className="absolute inset-0 size-full overflow-visible" style={{ filter: HUD_DROP_SHADOW }}>
          <defs>
            <path id={outlineId} ref={outlineRef} />
            <clipPath id={insideId}>
              <use href={`#${outlineId}`} />
            </clipPath>
          </defs>
          <use href={`#${outlineId}`} fill="none" stroke={HUD_OUTER_EDGE} />
          <use href={`#${outlineId}`} className="fill-hud" />
          <use href={`#${outlineId}`} className="fill-none stroke-hud-edge" clipPath={`url(#${insideId})`} />
        </svg>
        {event.slotName && (
          <div ref={tabRef} className="relative flex h-[18px] w-max max-w-48 items-center px-2.5 text-2xs text-hud-muted">
            <span className="truncate">{event.slotName}</span>
          </div>
        )}
        <div role="status" className="relative h-8 w-full overflow-hidden rounded-full">
          <div
            ref={contentRef}
            className="mx-auto flex h-8 w-max items-center whitespace-nowrap pr-3 pl-2.5 text-xs leading-4"
            style={{ maxWidth: MAX_WIDTH }}
          >
            {content}
          </div>
        </div>
      </div>
    </div>
  );
}
