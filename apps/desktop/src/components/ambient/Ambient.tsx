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
  type WindowRect,
} from "@/lib/tauri";
import {
  EVENTS,
  WINDOWS,
  emitEvent,
  listenEvent,
  type AmbientFlash,
  type AmbientSnapshot,
  type InsightStateEvent,
} from "@/lib/events";
import { useShellPresence } from "@/hooks/useShellPresence";
import { useOverlayStyles } from "@/hooks/useOverlayStyles";
import { HUD_SHADOW } from "@/lib/hud";
import { cn, isMac } from "@/lib/utils";
import {
  INITIAL,
  NO_SIZE,
  activityOf,
  cardParts,
  closeDelay,
  drawsLevels,
  envelopeOf,
  faceOf,
  fixedEnvelope,
  fullHeight,
  hatOf,
  nextDictation,
  notchPath,
  opens,
  padsOf,
  reduce,
  shapeOf,
  shapeRect,
  sharesDictationSpot,
  transitionEnvelope,
  type Activity,
  type Face,
  type LiveDictation,
  type Measured,
  type Parts,
  type Shape,
  type Size,
} from "./model";
import { CardBody, type AmbientActions } from "./parts";
import { DrawerBody } from "./drawer";
import { wingParts } from "./wings";
import { SPRINGS, Spring } from "./spring";
import {
  flashDuration,
  pauseCountdown,
  resumeCountdown,
  startCountdown,
  type Countdown,
} from "./toast";

/** The pill's hud shadow and its hairline edge. */
const PILL_SHADOW = `${HUD_SHADOW}, inset 0 0 0 0.5px var(--hud-edge)`;

/** How long the card opens by itself when something needs the user. */
export const BLOCKED_CARD_MS = 3200;
/** How long the pointer rests before a hover becomes a glance, and how long
 *  the surface waits after it leaves before closing. */
export const DWELL_MS = 300;
export const GRACE_MS = 400;

const reducedMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

const sameSize = (a: Size, b: Size) => a.width === b.width && a.height === b.height;
const sameRect = (a: WindowRect | null, b: WindowRect | null) =>
  a === b ||
  (!!a && !!b && a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height);
const sameShape = (a: Shape, b: Shape) =>
  a.w === b.w &&
  a.h === b.h &&
  a.rt === b.rt &&
  a.rb === b.rb &&
  a.o === b.o &&
  a.hw === b.hw &&
  a.hh === b.hh;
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

/** The ambient window: presence from Rust, the recording, a dictation shown
 *  in the notch and events from the main window, and hover from Rust's hit
 *  test. It never loads the store or the database. */
export function Ambient() {
  useOverlayStyles();
  const presence = useShellPresence();
  const [session, setSession] = useState<AmbientSnapshot["session"]>(null);
  const [insight, setInsight] = useState<InsightStateEvent | null>(null);
  const [display, setDisplay] = useState<AmbientDisplay | null>(null);
  // Counts moves to another display, so even a move between two alike
  // displays remounts the surface.
  const [moves, setMoves] = useState(0);
  const [dictationUp, setDictationUp] = useState(false);
  const [dictation, setDictation] = useState<LiveDictation | null>(null);
  const [state, dispatch] = useReducer(reduce, INITIAL);
  const timers = useTimers();
  const activity = activityOf(presence, session, dictation);

  // When the open glance opened. It holds a moment even if the pointer
  // leaves at once, so a brush past the notch doesn't flick it.
  const glancedAt = useRef<number | null>(null);
  const glancing = state.mode === "glance";
  useEffect(() => {
    glancedAt.current = glancing ? Date.now() : null;
  }, [glancing]);

  // A flash runs out on its countdown, which stops while the pointer rests
  // on the surface, so a toast being read or pressed never closes under it.
  const hovered = useRef(false);
  const flashing = useRef<{ flash: AmbientFlash; countdown: Countdown } | null>(null);
  const runFlash = useCallback(
    (flash: AmbientFlash, countdown: Countdown) => {
      flashing.current = { flash, countdown };
      if (countdown.since === null) {
        timers.clear("flash");
        return;
      }
      timers.after("flash", countdown.left, () => {
        flashing.current = null;
        dispatch({ type: "expire", flash });
      });
    },
    [timers],
  );
  /** Takes the surface back from the flash on it, before its time. */
  const endFlash = useCallback(() => {
    const done = flashing.current?.flash;
    flashing.current = null;
    timers.clear("flash");
    if (done) dispatch({ type: "expire", flash: done });
  }, [timers]);

  const hover = useCallback(
    (inside: boolean) => {
      hovered.current = inside;
      const now = Date.now();
      if (flashing.current) {
        const { flash, countdown } = flashing.current;
        runFlash(flash, inside ? pauseCountdown(countdown, now) : resumeCountdown(countdown, now));
      }
      if (inside) {
        timers.clear("grace");
        timers.after("dwell", DWELL_MS, () => dispatch({ type: "dwell" }));
      } else {
        timers.clear("dwell");
        timers.after("grace", closeDelay(Date.now(), glancedAt.current, GRACE_MS), () =>
          dispatch({ type: "dismiss" }),
        );
      }
    },
    [timers, runFlash],
  );

  useEffect(() => {
    const flash = (next: AmbientFlash) => {
      dispatch({ type: "flash", flash: next });
      const now = Date.now();
      const countdown = startCountdown(flashDuration(next), now);
      runFlash(next, hovered.current ? pauseCountdown(countdown, now) : countdown);
    };
    const unlisteners = [
      listenEvent(EVENTS.AMBIENT_SNAPSHOT, (s) => {
        setSession(s.session);
        setInsight(s.insight);
      }),
      listenEvent(EVENTS.AMBIENT_FLASH, flash),
      listenEvent(EVENTS.OVERLAY_PANEL_VISIBILITY, (v) => {
        if (v.label !== WINDOWS.DICTATION) return;
        setDictationUp(v.visible);
        // A new dictation makes the last one's delivery toast stale, so it
        // must not come back when this pill closes.
        if (v.visible && flashing.current?.flash.kind === "delivered") endFlash();
      }),
      listenEvent(EVENTS.AMBIENT_DICTATION, ({ state: phase, slotName }) => {
        setDictation((prev) => nextDictation(prev, phase, slotName ?? null, Date.now()));
        // The user is dictating right now: what they are doing outranks a
        // toast about what just happened, a no-sound one included.
        if (phase !== "idle") endFlash();
      }),
      listenEvent(EVENTS.AMBIENT_HOVER, hover),
    ];
    void Promise.all(unlisteners).then(() => emitEvent(EVENTS.AMBIENT_REQUEST_SNAPSHOT));
    // Learn the display. The window starts hidden, and an empty fit keeps it so.
    void commands.fitAmbient(0, 0, false, null).then((r) => {
      if (r.status === "ok") setDisplay(r.data);
    });
    return () => {
      for (const unlisten of unlisteners) void unlisten.then((fn) => fn());
    };
  }, [runFlash, hover, endFlash]);

  // A blocked mic opens the card once, then leaves a red wing until fixed.
  const blocked = activity.kind === "blocked";
  useEffect(() => {
    if (!blocked) return;
    dispatch({ type: "blocked" });
    timers.after("blocked", BLOCKED_CARD_MS, () => dispatch({ type: "dismiss" }));
  }, [blocked, timers]);

  // Live insights docked here: a drawer under the wings while recording.
  // Docking (a new recording, or a card put back) opens it; a new result
  // under a folded drawer marks the wings.
  const docked = insight !== null;
  useEffect(() => {
    if (docked) dispatch({ type: "expand" });
  }, [docked]);
  const resultAt = insight?.generatedAt ?? null;
  useEffect(() => {
    if (resultAt) dispatch({ type: "result" });
  }, [resultAt]);

  const actions = useMemo<AmbientActions>(
    () => ({
      stop: () => {
        dispatch({ type: "dismiss" });
        void emitEvent(EVENTS.TRAY_STOP_SESSION);
      },
      fix: (kind) => {
        dispatch({ type: "dismiss" });
        void emitEvent(EVENTS.SHELL_RUN, kind);
      },
      open: () => {
        dispatch({ type: "dismiss" });
        void emitEvent(EVENTS.SHELL_OPEN_MAIN, "app");
      },
      installUpdate: () => void emitEvent(EVENTS.SHELL_RUN, "install_update"),
      // The toast has done its job once its fix is under way.
      openAISettings: () => {
        void emitEvent(EVENTS.DICTATION_OPEN_AI_SETTINGS);
        endFlash();
      },
      collapse: () => dispatch({ type: "collapse" }),
      tearOff: () => void emitEvent(EVENTS.INSIGHT_PLACE, "torn"),
      pick: (insightId) => void emitEvent(EVENTS.INSIGHT_CHANGE_ACTIVE, { insightId }),
      off: () => void emitEvent(EVENTS.INSIGHT_HIDE_REQUEST),
      openSettings: () => void emitEvent(EVENTS.SHELL_OPEN_MAIN, "settings"),
    }),
    [endFlash],
  );

  const face: Face = display
    ? faceOf(activity, state, display, sharesDictationSpot(display) && dictationUp, docked)
    : { kind: "hidden" };
  const showsRewind =
    (face.kind === "wings" && face.parts === "rewind") ||
    (face.kind === "card" && activity.kind === "idle");
  const rewindSeconds = useRewindSeconds(showsRewind);
  // The pointer settled on another display: hide, learn the display, and
  // let a fresh surface appear there. An open card holds it until it closes,
  // and so does a dictation, which stays in the notch it started in.
  const card = face.kind === "card" || dictation !== null;
  const moveDue = useRef(false);
  useEffect(() => {
    const move = () => {
      moveDue.current = false;
      // The pointer is on another display, so it is off the shape: a held
      // toast runs on.
      if (hovered.current) hover(false);
      void commands.fitAmbient(0, 0, false, null).then((r) => {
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
  }, [card, hover]);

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
      insight={insight}
      unseen={state.unseen}
      rewindSeconds={rewindSeconds}
      actions={actions}
      onClick={() =>
        dispatch(face.kind === "drawer" && face.peek ? { type: "expand" } : { type: "click" })
      }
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
  /** Docked live insights; while set, a notch's window keeps room for the
   *  drawer. */
  insight: InsightStateEvent | null;
  unseen: boolean;
  rewindSeconds: number;
  actions: AmbientActions;
  onClick: () => void;
  /** The display the last fit read. */
  onDisplay: (display: AmbientDisplay) => void;
}

function hatAt(face: Face, activity: Activity, display: AmbientDisplay): Layer["hat"] {
  const name = hatOf(face, activity, display);
  if (!name) return null;
  const band = shapeOf(face, display, { wing: 0, row: 0, body: 0 }, isMac).h;
  return { name, top: band };
}

/** What a content layer draws. The outgoing one keeps the values it had
 *  when it appeared, so it can fade out after its face is gone. */
interface Layer {
  key: string;
  parts: Parts;
  card: boolean;
  drawer: { insight: InsightStateEvent; peek: boolean } | null;
  unseen: boolean;
  activity: Activity;
  presence: ShellPresence | null;
  flash: AmbientFlash | null;
  rewindSeconds: number;
  /** The slot name in a notch's bottom hat, and where the hat hangs: from
   *  the bottom of the face's band. */
  hat: { name: string; top: number } | null;
}

/**
 * Draws a face and morphs between faces. The frame never changes mid-
 * spring, because resizing a webview every frame tears, and every resize
 * shows a stale frame offset from the new one. So a notch draws every face
 * in one fixed window; a pill's window grows to hold both the old and the
 * new shape before a move and shrinks once the spring settles. Each fit
 * also reports where the shape is, the only part of the window that takes
 * the pointer on macOS.
 */
export function AmbientSurface({
  display,
  face,
  activity,
  presence,
  flash,
  insight,
  unseen,
  rewindSeconds,
  actions,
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
  const hatRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);

  const spring = useMemo(() => {
    const restHeight = notch ? display.height : 0;
    const draw = (v: Shape) => {
      const el = shapeRef.current;
      if (!el) return;
      el.style.width = `${v.w}px`;
      el.style.height = `${notch ? fullHeight(v) : v.h}px`;
      if (!notch) {
        el.style.borderRadius = `${v.rb}px`;
        el.style.opacity = String(Math.min(1, Math.max(0, v.o)));
        return;
      }
      svgRef.current?.setAttribute("viewBox", `0 0 ${v.w} ${fullHeight(v)}`);
      pathRef.current?.setAttribute("d", notchPath(v.w, v.h, v.rt, v.rb, v.hw, v.hh));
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

  const parts =
    face.kind === "card"
      ? cardParts(activity)
      : face.kind === "wings" || face.kind === "drawer"
        ? face.parts
        : null;
  const drawer = face.kind === "drawer" && insight ? { insight, peek: face.peek } : null;
  const layer: Layer | null = parts
    ? {
        key: face.kind === "wings" ? `wings-${parts}` : `${face.kind}-${activity.kind}`,
        parts,
        card: face.kind === "card",
        drawer,
        unseen,
        activity,
        presence,
        flash,
        rewindSeconds,
        hat: hatAt(face, activity, display),
      }
    : null;
  // The layer on screen and the one fading out. A changed layer keeps the
  // old one mounted, fading, until the spring settles and the fade is done.
  const [shown, setShown] = useState(layer);
  const [outgoing, setOutgoing] = useState<Layer | null>(null);
  if ((shown?.key ?? null) !== (layer?.key ?? null)) {
    setShown(layer);
    setOutgoing(shown);
  }
  const faded = useRef(false);
  useLayoutEffect(() => {
    faded.current = false;
  }, [outgoing]);
  const onFaded = useCallback(() => {
    faded.current = true;
    if (!spring.moving) setOutgoing(null);
  }, [spring]);

  const frame = useRef<Size>(NO_SIZE);
  const levelsOn = useRef(false);
  const hitOn = useRef<WindowRect | null>(null);
  const fit = useCallback(
    (size: Size, levels: boolean, hit: WindowRect | null) => {
      if (sameSize(size, frame.current) && levels === levelsOn.current && sameRect(hit, hitOn.current)) {
        return Promise.resolve();
      }
      frame.current = size;
      levelsOn.current = levels;
      hitOn.current = hit;
      return commands.fitAmbient(size.width, size.height, levels, hit).then((r) => {
        if (r.status === "ok") onDisplay(r.data);
      });
    },
    [onDisplay],
  );

  const generation = useRef(0);
  const lastTarget = useRef("");
  const lastFace = useRef<Face["kind"]>("hidden");
  const levels = drawsLevels(face, activity);
  const drawerRoom = insight !== null;

  const sync = useCallback(() => {
    const content: Measured = {
      wing: Math.max(leadRef.current?.offsetWidth ?? 0, trailRef.current?.offsetWidth ?? 0),
      row: rowRef.current?.offsetWidth ?? 0,
      body: 0,
      hat: hatRef.current?.offsetWidth ?? 0,
    };
    const layerWidth = (s: Shape) => `${notch ? s.w - 2 * s.rt : s.w}px`;
    // The card's width doesn't depend on its body: set it first, so the
    // body is measured wrapped at the width it will show at.
    if (layerRef.current && opens(face)) {
      layerRef.current.style.width = layerWidth(shapeOf(face, display, content, isMac));
    }
    const measured = { ...content, body: bodyRef.current?.offsetHeight ?? 0 };
    const shape = shapeOf(face, display, measured, isMac);
    if (layerRef.current) layerRef.current.style.width = layerWidth(shape);
    const pads = padsOf(face, display);
    const rest = envelopeOf(face, shape, pads);
    const target = JSON.stringify([shape, rest, levels, drawerRoom]);
    if (target === lastTarget.current) return;
    lastTarget.current = target;

    const from = lastFace.current;
    lastFace.current = face.kind;
    const params = opens(face)
      ? SPRINGS.open
      : from === "card" || from === "drawer"
        ? SPRINGS.close
        : SPRINGS.lift;
    const gen = ++generation.current;
    const fixed = display.kind === "notch" && face.kind !== "hidden";
    const moving = fixed
      ? fixedEnvelope(display, frame.current, rest, drawerRoom)
      : transitionEnvelope(frame.current, rest);
    const settled = fixed ? moving : rest;
    const at = (s: { w: number; h: number }, window: Size) =>
      shapeRect(s, window, display, pads.near);
    if (sameShape(spring.current, shape)) {
      void fit(settled, levels, at(shape, settled));
      return;
    }
    // While it moves, the shape may be anywhere between where it is and
    // where it is going.
    const now = spring.current;
    const sweep = { w: Math.max(now.w, shape.w), h: Math.max(fullHeight(now), fullHeight(shape)) };
    void fit(moving, levels, at(sweep, moving)).then(() => {
      if (gen !== generation.current) return;
      spring.to(
        shape,
        params,
        () => {
          if (gen !== generation.current) return;
          void fit(settled, levels, at(shape, settled));
          if (faded.current) setOutgoing(null);
        },
        reducedMotion(),
      );
    });
  }, [face, display, notch, levels, drawerRoom, spring, fit]);

  useLayoutEffect(sync);

  // Content can change width without a new face (a timer gaining a digit).
  useEffect(() => {
    const observer = new ResizeObserver(() => sync());
    for (const el of [leadRef.current, trailRef.current, rowRef.current, bodyRef.current, hatRef.current]) {
      if (el) observer.observe(el);
    }
    return () => observer.disconnect();
  }, [sync]);

  const top = notch || display.anchor === "top";
  const near = padsOf(face, display).near;

  const surfaceProps = {
    ref: shapeRef,
    role: "status",
    "aria-label": "YapStack",
    onClick,
  } as const;

  const edge = top ? "top-0" : "bottom-0";
  /** The live layer takes the refs the spring measures; the outgoing one is
   *  inert and fades out across the clip, riding the collapse. */
  const renderLayer = (l: Layer, live: boolean) => {
    const [lead, trail] = wingParts(l.parts, {
      activity: l.activity,
      flash: l.flash,
      rewindSeconds: l.rewindSeconds,
      actions,
      inCard: l.card,
      unseen: l.unseen,
    });
    const body = l.card ? (
      <div ref={live ? bodyRef : undefined}>
        <CardBody activity={l.activity} presence={l.presence} actions={actions} />
      </div>
    ) : l.drawer ? (
      <div ref={live ? bodyRef : undefined}>
        <DrawerBody insight={l.drawer.insight} bottom={!top} peek={l.drawer.peek} actions={actions} />
      </div>
    ) : null;
    // Above a taskbar the drawer hangs upward: its body over the wings.
    const order = l.drawer && !top ? "flex flex-col-reverse" : null;
    const props = live
      ? {
          ref: layerRef,
          className: cn(
            "absolute left-1/2 -translate-x-1/2 animate-morph-in motion-reduce:animate-morph-in-reduced",
            edge,
            order,
          ),
        }
      : {
          inert: true,
          "aria-hidden": true,
          "data-outgoing": true,
          onAnimationEnd: onFaded,
          className: cn("pointer-events-none absolute inset-x-0 animate-morph-out", edge, order),
        };
    // A flash is news, so its wings are announced; live parts (levels, a
    // ticking timer) are not.
    const announce = live && l.flash ? ({ role: "status", "aria-live": "polite" } as const) : {};
    if (notch) {
      return (
        <div key={live ? l.key : `out-${l.key}`} {...props}>
          <div
            {...announce}
            className="flex items-center justify-between px-[13px] whitespace-nowrap"
            style={{ height: display.height }}
          >
            <span ref={live ? leadRef : undefined} className="flex w-max items-center gap-[7px]">
              {lead}
            </span>
            <span ref={live ? trailRef : undefined} className="flex w-max items-center gap-[7px]">
              {trail}
            </span>
          </div>
          {l.hat && (
            // The dictation pill's name tab, turned over to hang below the
            // notch; the notch's path draws its black.
            <div
              ref={live ? hatRef : undefined}
              style={{ top: l.hat.top }}
              className="absolute left-1/2 flex h-[18px] w-max max-w-48 -translate-x-1/2 items-center px-2.5 text-2xs font-medium text-hud-muted"
            >
              <span className="truncate">{l.hat.name}</span>
            </div>
          )}
          {body}
        </div>
      );
    }
    return (
      <div key={live ? l.key : `out-${l.key}`} {...props}>
        <div
          ref={live ? rowRef : undefined}
          {...announce}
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
    );
  };
  const layers = (
    <>
      {outgoing && outgoing.key !== layer?.key && renderLayer(outgoing, false)}
      {layer && renderLayer(layer, true)}
    </>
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
          {layers}
        </div>
      </div>
    );
  }

  return (
    <div
      {...surfaceProps}
      style={{ ...(top ? { top: near } : { bottom: near }), boxShadow: PILL_SHADOW }}
      className="absolute left-1/2 -translate-x-1/2 overflow-hidden bg-hud text-xs font-semibold text-hud-foreground select-none"
    >
      {layers}
    </div>
  );
}
