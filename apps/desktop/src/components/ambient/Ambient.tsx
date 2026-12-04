import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
} from "react";
import {
  commands,
  type AmbientDisplay,
  type BufferStatusDto,
  type ShellPresence,
} from "@/lib/tauri";
import {
  EVENTS,
  WINDOWS,
  emitEvent,
  listenEvent,
  type AmbientFlash,
  type AmbientSnapshot,
} from "@/lib/events";
import { useShellPresence } from "@/hooks/useShellPresence";
import { useOverlayStyles } from "@/hooks/useOverlayStyles";
import { cn, isMac } from "@/lib/utils";
import {
  INITIAL,
  NO_SIZE,
  activityOf,
  cardParts,
  drawsLevels,
  envelopeOf,
  faceOf,
  notchPath,
  padsOf,
  reduce,
  shapeOf,
  sharesDictationSpot,
  transitionEnvelope,
  type Activity,
  type Face,
  type Measured,
  type Shape,
  type Size,
} from "./model";
import { CardBody, type AmbientActions } from "./parts";
import { wingParts } from "./wings";
import { SPRINGS, Spring } from "./spring";

/** How long an event borrows the surface. */
export const FLASH_MS = 2400;
/** How long the card opens by itself when something needs the user. */
export const BLOCKED_CARD_MS = 3200;
/** How long the pointer rests before a hover becomes a glance, and how long
 *  the surface waits after it leaves before closing. */
export const DWELL_MS = 300;
export const GRACE_MS = 400;

const reducedMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

const sameSize = (a: Size, b: Size) => a.width === b.width && a.height === b.height;
const sameShape = (a: Shape, b: Shape) =>
  a.w === b.w && a.h === b.h && a.rt === b.rt && a.rb === b.rb && a.o === b.o;
const sameDisplay = (a: AmbientDisplay | null, b: AmbientDisplay) =>
  JSON.stringify(a) === JSON.stringify(b);

/** Named one-shot timers. Starting a name restarts it; all clear on unmount. */
function useTimers() {
  const timers = useRef(new Map<string, number>());
  useEffect(() => {
    const map = timers.current;
    return () => {
      for (const timer of map.values()) window.clearTimeout(timer);
    };
  }, []);
  return useMemo(() => {
    const map = timers.current;
    const clear = (name: string) => {
      window.clearTimeout(map.get(name));
      map.delete(name);
    };
    const after = (name: string, ms: number, run: () => void) => {
      clear(name);
      map.set(
        name,
        window.setTimeout(() => {
          map.delete(name);
          run();
        }, ms),
      );
    };
    return { after, clear };
  }, []);
}

/** Seconds of sound Rewind holds, read only while `active`. */
function useRewindSeconds(active: boolean): number {
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    if (!active) return;
    let live = true;
    const take = (buffer: BufferStatusDto) => {
      if (live) {
        setSeconds(
          Math.max(buffer.mic?.available_seconds ?? 0, buffer.system?.available_seconds ?? 0),
        );
      }
    };
    const unlisten = listenEvent(EVENTS.BUFFER_INFO, take);
    void commands.getBufferInfo().then((r) => {
      if (r.status === "ok") take(r.data);
    });
    return () => {
      live = false;
      void unlisten.then((fn) => fn());
    };
  }, [active]);
  return seconds;
}

/** The ambient window: presence from Rust, the recording and events from
 *  the main window, and hover from Rust (macOS) or the page (Windows). It
 *  never loads the store or the database. */
export function Ambient() {
  useOverlayStyles();
  const presence = useShellPresence();
  const [session, setSession] = useState<AmbientSnapshot["session"]>(null);
  const [display, setDisplay] = useState<AmbientDisplay | null>(null);
  // Counts moves to another display, so even a move between two alike
  // displays remounts the surface.
  const [moves, setMoves] = useState(0);
  const [dictationUp, setDictationUp] = useState(false);
  const [state, dispatch] = useReducer(reduce, INITIAL);
  const timers = useTimers();
  const activity = activityOf(presence, session);

  const hover = useCallback(
    (inside: boolean) => {
      if (inside) {
        timers.clear("grace");
        timers.after("dwell", DWELL_MS, () => dispatch({ type: "dwell" }));
      } else {
        timers.clear("dwell");
        timers.after("grace", GRACE_MS, () => dispatch({ type: "dismiss" }));
      }
    },
    [timers],
  );

  useEffect(() => {
    const flash = (next: AmbientFlash) => {
      dispatch({ type: "flash", flash: next });
      timers.after("flash", FLASH_MS, () => dispatch({ type: "expire", flash: next }));
    };
    const unlisteners = [
      listenEvent(EVENTS.AMBIENT_SNAPSHOT, (s) => setSession(s.session)),
      listenEvent(EVENTS.AMBIENT_FLASH, flash),
      listenEvent(EVENTS.DICTATION_STATE, (e) => {
        if (e.state === "pasted") flash({ kind: "pasted" });
      }),
      listenEvent(EVENTS.OVERLAY_PANEL_VISIBILITY, (v) => {
        if (v.label === WINDOWS.DICTATION) setDictationUp(v.visible);
      }),
      ...(isMac ? [listenEvent(EVENTS.AMBIENT_HOVER, hover)] : []),
    ];
    void Promise.all(unlisteners).then(() => emitEvent(EVENTS.AMBIENT_REQUEST_SNAPSHOT));
    // Learn the display. The window starts hidden, and an empty fit keeps it so.
    void commands.fitAmbient(0, 0, false).then((r) => {
      if (r.status === "ok") setDisplay(r.data);
    });
    return () => {
      for (const unlisten of unlisteners) void unlisten.then((fn) => fn());
    };
  }, [timers, hover]);

  // A blocked mic opens the card once, then leaves a red wing until fixed.
  const blocked = activity.kind === "blocked";
  useEffect(() => {
    if (!blocked) return;
    dispatch({ type: "blocked" });
    timers.after("blocked", BLOCKED_CARD_MS, () => dispatch({ type: "dismiss" }));
  }, [blocked, timers]);

  const actions = useMemo<AmbientActions>(
    () => ({
      stop: () => {
        dispatch({ type: "dismiss" });
        void emitEvent(EVENTS.TRAY_STOP_SESSION);
      },
      fix: (kind) => {
        dispatch({ type: "dismiss" });
        void emitEvent(EVENTS.TRAY_PANEL_RUN, kind);
      },
      open: () => {
        dispatch({ type: "dismiss" });
        void emitEvent(EVENTS.TRAY_PANEL_OPEN_MAIN, "app");
      },
      installUpdate: () => void emitEvent(EVENTS.TRAY_PANEL_RUN, "install_update"),
    }),
    [],
  );

  const face: Face = display
    ? faceOf(activity, state, display, sharesDictationSpot(display) && dictationUp)
    : { kind: "hidden" };
  const showsRewind =
    (face.kind === "wings" && face.parts === "rewind") ||
    (face.kind === "card" && activity.kind === "idle");
  const rewindSeconds = useRewindSeconds(showsRewind);
  // The pointer settled on another display: hide, learn the display, and
  // let a fresh surface appear there. An open card holds it until it closes.
  const card = face.kind === "card";
  const moveDue = useRef(false);
  useEffect(() => {
    const move = () => {
      moveDue.current = false;
      void commands.fitAmbient(0, 0, false).then((r) => {
        if (r.status !== "ok") return;
        setDisplay(r.data);
        setMoves((n) => n + 1);
      });
    };
    if (moveDue.current && !card) move();
    const unlisten = listenEvent(EVENTS.AMBIENT_DISPLAY_CHANGED, () => {
      if (card) moveDue.current = true;
      else move();
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [card]);

  const onDisplay = useCallback(
    (next: AmbientDisplay) => setDisplay((prev) => (sameDisplay(prev, next) ? prev : next)),
    [],
  );

  if (!display) return null;
  return (
    <AmbientSurface
      // A new display remounts the surface: a fresh spring in the new
      // geometry, starting from a hidden window.
      key={`${moves}:${JSON.stringify(display)}`}
      display={display}
      face={face}
      activity={activity}
      presence={presence}
      flash={state.flash}
      rewindSeconds={rewindSeconds}
      actions={actions}
      onHover={hover}
      onClick={() => dispatch({ type: "click" })}
      onDisplay={onDisplay}
    />
  );
}

export interface AmbientSurfaceProps {
  display: AmbientDisplay;
  face: Face;
  activity: Activity;
  presence: ShellPresence | null;
  flash: AmbientFlash | null;
  rewindSeconds: number;
  actions: AmbientActions;
  onHover: (inside: boolean) => void;
  onClick: () => void;
  /** The display the last fit read. */
  onDisplay: (display: AmbientDisplay) => void;
}

/**
 * Draws a face and morphs between faces. The window follows the face's
 * resting envelope: before a move it grows to hold both the old and new
 * shape, the shape springs inside it, and it shrinks once the spring
 * settles. The frame never changes mid-spring, because resizing a webview
 * every frame tears.
 */
export function AmbientSurface({
  display,
  face,
  activity,
  presence,
  flash,
  rewindSeconds,
  actions,
  onHover,
  onClick,
  onDisplay,
}: AmbientSurfaceProps) {
  const notch = display.kind === "notch";
  const shapeRef = useRef<HTMLDivElement>(null);
  const svgRef = useRef<SVGSVGElement>(null);
  const pathRef = useRef<SVGPathElement>(null);
  const clipRef = useRef<HTMLDivElement>(null);
  const layerRef = useRef<HTMLDivElement>(null);
  const leadRef = useRef<HTMLSpanElement>(null);
  const trailRef = useRef<HTMLSpanElement>(null);
  const rowRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);

  const spring = useMemo(() => {
    const restHeight = notch ? display.height : 0;
    const draw = (v: Shape) => {
      const el = shapeRef.current;
      if (!el) return;
      el.style.width = `${v.w}px`;
      el.style.height = `${v.h}px`;
      if (!notch) {
        el.style.borderRadius = `${v.rb}px`;
        el.style.opacity = String(Math.min(1, Math.max(0, v.o)));
        return;
      }
      svgRef.current?.setAttribute("viewBox", `0 0 ${v.w} ${v.h}`);
      pathRef.current?.setAttribute("d", notchPath(v.w, v.h, v.rt, v.rb));
      if (clipRef.current) {
        clipRef.current.style.left = `${v.rt}px`;
        clipRef.current.style.width = `${Math.max(0, v.w - 2 * v.rt)}px`;
      }
      // The shadow belongs to the open card only, and grows in with it.
      const open = Math.min(1, Math.max(0, (v.h - restHeight - 10) / 60));
      if (svgRef.current) {
        svgRef.current.style.filter =
          open > 0
            ? `drop-shadow(0 8px 24px oklch(0 0 0 / ${(0.35 * open).toFixed(3)})) drop-shadow(0 1px 3px oklch(0 0 0 / ${(0.3 * open).toFixed(3)}))`
            : "none";
      }
    };
    const start = shapeOf({ kind: "hidden" }, display, { wing: 0, row: 0, body: 0 }, isMac);
    return new Spring<Shape>(start, draw);
  }, [display, notch]);
  useEffect(() => () => spring.stop(), [spring]);
  // The spring drew its start before the shape mounted.
  useLayoutEffect(() => spring.set(spring.current), [spring]);

  const frame = useRef<Size>(NO_SIZE);
  const levelsOn = useRef(false);
  const fit = useCallback(
    (size: Size, levels: boolean) => {
      if (sameSize(size, frame.current) && levels === levelsOn.current) return Promise.resolve();
      frame.current = size;
      levelsOn.current = levels;
      return commands.fitAmbient(size.width, size.height, levels).then((r) => {
        if (r.status === "ok") onDisplay(r.data);
      });
    },
    [onDisplay],
  );

  const generation = useRef(0);
  const lastTarget = useRef("");
  const lastFace = useRef<Face["kind"]>("hidden");
  const levels = drawsLevels(face, activity);

  const sync = useCallback(() => {
    const measured: Measured = {
      wing: Math.max(leadRef.current?.offsetWidth ?? 0, trailRef.current?.offsetWidth ?? 0),
      row: rowRef.current?.offsetWidth ?? 0,
      body: bodyRef.current?.offsetHeight ?? 0,
    };
    const shape = shapeOf(face, display, measured, isMac);
    const rest = envelopeOf(face, shape, padsOf(face, display));
    if (layerRef.current) {
      layerRef.current.style.width = `${notch ? shape.w - 2 * shape.rt : shape.w}px`;
    }
    const target = JSON.stringify([shape, rest, levels]);
    if (target === lastTarget.current) return;
    lastTarget.current = target;

    const from = lastFace.current;
    lastFace.current = face.kind;
    const params =
      face.kind === "card"
        ? SPRINGS.open
        : from === "card" || face.kind === "rest" || face.kind === "hidden"
          ? SPRINGS.close
          : SPRINGS.slot;
    const gen = ++generation.current;
    if (sameShape(spring.current, shape)) {
      void fit(rest, levels);
      return;
    }
    void fit(transitionEnvelope(frame.current, rest), levels).then(() => {
      if (gen !== generation.current) return;
      spring.to(
        shape,
        params,
        () => {
          if (gen === generation.current) void fit(rest, levels);
        },
        reducedMotion(),
      );
    });
  }, [face, display, notch, levels, spring, fit]);

  useLayoutEffect(sync);

  // Content can change width without a new face (a timer gaining a digit).
  useEffect(() => {
    const observer = new ResizeObserver(() => sync());
    for (const el of [leadRef.current, trailRef.current, rowRef.current, bodyRef.current]) {
      if (el) observer.observe(el);
    }
    return () => observer.disconnect();
  }, [sync]);

  const parts =
    face.kind === "card" ? cardParts(activity) : face.kind === "wings" ? face.parts : null;
  const [lead, trail] = parts
    ? wingParts(parts, { activity, flash, rewindSeconds, actions, inCard: face.kind === "card" })
    : [null, null];
  const contentKey = face.kind === "card" ? `card-${activity.kind}` : `wings-${parts}`;
  const top = notch || display.anchor === "top";
  const near = padsOf(face, display).near;

  const body =
    face.kind === "card" ? (
      <div ref={bodyRef}>
        <CardBody activity={activity} presence={presence} actions={actions} />
      </div>
    ) : null;

  const surfaceProps = {
    ref: shapeRef,
    role: "status",
    "aria-label": "YapStack",
    onClick,
    onPointerEnter: isMac ? undefined : () => onHover(true),
    onPointerLeave: isMac ? undefined : () => onHover(false),
  } as const;

  const layerClass = cn(
    "absolute left-1/2 -translate-x-1/2 animate-morph-in motion-reduce:animate-morph-in-reduced",
    top ? "top-0" : "bottom-0",
  );

  if (notch) {
    return (
      <div
        {...surfaceProps}
        className="absolute top-0 left-1/2 -translate-x-1/2 text-xs font-semibold text-hud-foreground select-none"
      >
        <svg
          ref={svgRef}
          aria-hidden
          shapeRendering="geometricPrecision"
          className="absolute inset-0 size-full overflow-visible"
        >
          <path ref={pathRef} fill="var(--notch)" />
        </svg>
        <div ref={clipRef} className="absolute top-0 h-full overflow-hidden">
          {parts && (
            <div key={contentKey} ref={layerRef} className={layerClass}>
              <div
                className="flex items-center justify-between px-[13px] whitespace-nowrap"
                style={{ height: display.height }}
              >
                <span ref={leadRef} className="flex w-max items-center gap-[7px]">
                  {lead}
                </span>
                <span ref={trailRef} className="flex w-max items-center gap-[7px]">
                  {trail}
                </span>
              </div>
              {body}
            </div>
          )}
        </div>
      </div>
    );
  }

  return (
    <div
      {...surfaceProps}
      style={top ? { top: near } : { bottom: near }}
      className="absolute left-1/2 -translate-x-1/2 overflow-hidden bg-hud text-xs font-semibold text-hud-foreground shadow-[0_6px_18px_oklch(0_0_0/28%),inset_0_0_0_0.5px_var(--hud-edge)] select-none"
    >
      {parts && (
        <div key={contentKey} ref={layerRef} className={layerClass}>
          <div
            ref={rowRef}
            className="mx-auto flex h-8 w-max items-center gap-2 pr-[13px] pl-[11px] whitespace-nowrap"
          >
            <span className="flex items-center gap-[7px]">{lead}</span>
            {trail && (
              <>
                <span aria-hidden className="h-3 w-px bg-hud-foreground/20" />
                <span className="flex items-center gap-[7px]">{trail}</span>
              </>
            )}
          </div>
          {body}
        </div>
      )}
    </div>
  );
}
