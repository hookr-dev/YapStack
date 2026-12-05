import type { AmbientDisplay, PresenceAction, ShellPresence, WindowRect } from "@/lib/tauri";
import type { AmbientFlash, AmbientSnapshot, DictationPhase } from "@/lib/events";

/** What the microphone is doing, as the ambient surface tells it. A
 *  dictation shown in the notch is `dictating` while it records and
 *  `finishing` while its words are transcribed or rewritten. */
export type Activity =
  | { kind: "idle"; rewindOn: boolean }
  | { kind: "recording"; startedAt: number | null; title: string }
  | { kind: "dictating"; startedAt: number; slotName: string | null }
  | { kind: "finishing"; step: "transcribing" | "processing"; slotName: string | null }
  | { kind: "blocked"; title: string; action: PresenceAction | null };

/** A dictation shown in the notch, as main last reported it. */
export interface LiveDictation {
  phase: Exclude<DictationPhase, "idle">;
  slotName: string | null;
  /** When it started recording. */
  startedAt: number;
}

export type Mode = "collapsed" | "glance" | "card";

/** Whether a docked drawer hangs open or is folded into the wings. */
export type Drawer = "open" | "collapsed";

export interface AmbientState {
  mode: Mode;
  /** The event borrowing the surface, until its timer clears it. */
  flash: AmbientFlash | null;
  drawer: Drawer;
  /** A new result landed while the drawer was folded away. */
  unseen: boolean;
}

export type AmbientEvent =
  /** The pointer rested on the surface long enough to ask for a glance. */
  | { type: "dwell" }
  /** The pointer left and its grace ran out, or a timed card ran out. */
  | { type: "dismiss" }
  | { type: "click" }
  /** Something needs the user: open the card unasked. */
  | { type: "blocked" }
  | { type: "flash"; flash: AmbientFlash }
  | { type: "expire"; flash: AmbientFlash }
  /** Open the drawer and keep it open. */
  | { type: "expand" }
  /** Fold the drawer into the wings. */
  | { type: "collapse" }
  /** The drawer's content changed. */
  | { type: "result" };

export const INITIAL: AmbientState = {
  mode: "collapsed",
  flash: null,
  drawer: "open",
  unseen: false,
};

export function reduce(state: AmbientState, event: AmbientEvent): AmbientState {
  switch (event.type) {
    case "dwell":
      return state.mode === "collapsed" ? { ...state, mode: "glance", unseen: false } : state;
    case "dismiss":
      return state.mode === "collapsed" ? state : { ...state, mode: "collapsed" };
    case "click":
      return { ...state, mode: state.mode === "card" ? "collapsed" : "card" };
    case "blocked":
      return { ...state, mode: "card" };
    case "flash":
      return { ...state, mode: "collapsed", flash: event.flash };
    case "expire":
      return state.flash === event.flash ? { ...state, flash: null } : state;
    case "expand":
      return { ...state, mode: "collapsed", drawer: "open", unseen: false };
    case "collapse":
      return { ...state, mode: "collapsed", drawer: "collapsed" };
    case "result":
      return state.drawer === "collapsed" && state.mode !== "glance"
        ? { ...state, unseen: true }
        : state;
  }
}

/**
 * What the surface tells, in precedence order: a blocked mic, a dictation
 * shown in the notch (the user is holding its key right now, so it shows
 * over a recording that runs on underneath), a recording, then idle.
 * Capture that main hasn't given the surface reads as idle with the mic
 * open: a dictation in the floating pill, or one whose runtime is still
 * stopping after it ended. The surface shows nothing for those.
 */
export function activityOf(
  presence: ShellPresence | null,
  session: AmbientSnapshot["session"],
  dictation: LiveDictation | null = null,
): Activity {
  if (presence?.state === "needs_you") {
    return { kind: "blocked", title: presence.title, action: presence.action };
  }
  if (dictation) {
    return dictation.phase === "recording"
      ? { kind: "dictating", startedAt: dictation.startedAt, slotName: dictation.slotName }
      : { kind: "finishing", step: dictation.phase, slotName: dictation.slotName };
  }
  if (session) return { kind: "recording", ...session };
  const open = presence?.state === "rewind_on" || presence?.state === "capture";
  return { kind: "idle", rewindOn: open };
}

/** The live dictation after main reports `phase`. It keeps its start while
 *  it carries on: a repeated `recording` (sound back after a no-sound toast)
 *  or a step past recording. */
export function nextDictation(
  prev: LiveDictation | null,
  phase: DictationPhase,
  slotName: string | null,
  now: number,
): LiveDictation | null {
  if (phase === "idle") return null;
  const carriesOn = prev !== null && (phase !== "recording" || prev.phase === "recording");
  return { phase, slotName, startedAt: carriesOn ? prev.startedAt : now };
}

/** The content a pair of wings (or the pill's two halves) carries. */
export type Parts = Exclude<Activity["kind"], "idle"> | "rewind" | AmbientFlash["kind"];

/** What the surface draws. `rest` is the bare hardware notch. A `drawer`
 *  hangs content under the wings; `peek` is a folded drawer shown while the
 *  pointer rests on it. */
export type Face =
  | { kind: "hidden" }
  | { kind: "rest" }
  | { kind: "wings"; parts: Parts; lifted: boolean }
  | { kind: "drawer"; parts: Parts; peek: boolean }
  | { kind: "card" };

/** A face that opens below its top band. */
export function opens(face: Face): face is Extract<Face, { kind: "drawer" | "card" }> {
  return face.kind === "drawer" || face.kind === "card";
}

/**
 * The one table that picks what the surface draws. In precedence order:
 * making way for the dictation pill, the card, a docked drawer while
 * recording, an event, live activity, a glance, and then rest (a notch) or
 * nothing (a pill). `docked` says a drawer has content to hang.
 */
export function faceOf(
  activity: Activity,
  { mode, flash, drawer }: AmbientState,
  display: AmbientDisplay,
  yielded: boolean,
  docked = false,
): Face {
  if (yielded) return { kind: "hidden" };
  if (mode === "card") return { kind: "card" };
  if (docked && activity.kind === "recording" && (drawer === "open" || mode === "glance")) {
    return { kind: "drawer", parts: activity.kind, peek: drawer !== "open" };
  }
  if (flash) return { kind: "wings", parts: flash.kind, lifted: false };
  const lifted = mode === "glance";
  if (activity.kind !== "idle") return { kind: "wings", parts: activity.kind, lifted };
  if (lifted) return { kind: "wings", parts: "rewind", lifted };
  return display.kind === "notch" ? { kind: "rest" } : { kind: "hidden" };
}

/** A pill above the taskbar sits where the dictation pill does. */
export function sharesDictationSpot(display: AmbientDisplay): boolean {
  return display.kind === "pill" && display.anchor === "bottom";
}

/** The slot name a notch hangs in its bottom hat: through a dictation's
 *  wings, its toasts while it records included, and not in the card. */
export function hatOf(face: Face, activity: Activity, display: AmbientDisplay): string | null {
  if (display.kind !== "notch" || face.kind !== "wings") return null;
  if (activity.kind !== "dictating" && activity.kind !== "finishing") return null;
  return activity.slotName || null;
}

/** Whether a face draws the live level, which then streams. */
export function drawsLevels(face: Face, activity: Activity): boolean {
  if (face.kind === "drawer") return true;
  if (face.kind === "card") return activity.kind === "recording" || activity.kind === "dictating";
  return face.kind === "wings" && (face.parts === "recording" || face.parts === "dictating");
}

/** The parts the card's top band carries for an activity. */
export function cardParts(activity: Activity): Parts {
  return activity.kind === "idle" ? "rewind" : activity.kind;
}

// --- Geometry ---------------------------------------------------------------

/** One springable shape. A notch uses both radii (concave ear on top,
 *  convex corner below); a pill uses `rb` as its corner radius. `o` fades a
 *  pill in and out; a notch stays opaque. `hw` × `hh` is a notch's bottom
 *  hat, a tab hung centred below it (0 × 0 without one). */
export type Shape = {
  w: number;
  h: number;
  rt: number;
  rb: number;
  o: number;
  hw: number;
  hh: number;
};

/** The bottom hat's height, the dictation pill's name tab turned over. */
export const HAT_HEIGHT = 18;

/** How tall a shape is with its hat. */
export function fullHeight(s: { h: number; hh?: number }): number {
  return s.h + (s.hh ?? 0);
}

/** Transparent room around the shape, as `near` (the anchored side, which
 *  also holds the gap to the menu bar or taskbar), `side` and `far`. */
export interface Pads {
  near: number;
  side: number;
  far: number;
}

/** Content sizes the page measured, in points. */
export interface Measured {
  /** The wider of the two wing contents. */
  wing: number;
  /** The pill's single row. */
  row: number;
  /** The card's body below its top band. */
  body: number;
  /** The notch's bottom hat, padding included; 0 without one. */
  hat?: number;
}

export const NOTCH_CARD_WIDTH = 460;
export const PILL_CARD_WIDTH = 380;
export const DRAWER_WIDTH = 440;
/** The tallest a drawer's body grows before it scrolls: its header and
 *  about a dozen lines of text. */
export const DRAWER_BODY_MAX = 280;
export const PILL_HEIGHT = 32;
/** The open shadow's reach, kept inside the window so it never clips. */
const SHADOW_PAD = 24;
/** Gap between the pill and the macOS menu bar or the Windows taskbar. */
const MENU_BAR_GAP = 6;
const TASKBAR_GAP = 12;

/** Each wing is at least this wide, and this much wider than its content. */
const WING_MIN = 40;
const WING_INSET = 26;

export function wingWidth(content: number): number {
  return Math.max(WING_MIN, Math.ceil(content) + WING_INSET);
}

const NO_HAT = { hw: 0, hh: 0 } as const;

export function shapeOf(face: Face, display: AmbientDisplay, m: Measured, isMac: boolean): Shape {
  if (display.kind === "notch") {
    const { width, height } = display;
    switch (face.kind) {
      case "hidden":
      case "rest":
        return { w: width, h: height, rt: 6, rb: 14, o: 1, ...NO_HAT };
      case "wings": {
        const w = width + 2 * wingWidth(m.wing);
        const hat = m.hat ? { hw: Math.ceil(m.hat), hh: HAT_HEIGHT } : NO_HAT;
        return face.lifted
          ? { w: w + 16, h: Math.max(38, height + 4), rt: 8, rb: 16, o: 1, ...hat }
          : { w, h: height, rt: 6, rb: 14, o: 1, ...hat };
      }
      case "card":
        return { w: NOTCH_CARD_WIDTH, h: height + m.body, rt: 16, rb: 22, o: 1, ...NO_HAT };
      case "drawer":
        return { w: DRAWER_WIDTH, h: height + m.body, rt: 16, rb: 22, o: 1, ...NO_HAT };
    }
  }
  const row = Math.ceil(m.row);
  switch (face.kind) {
    case "hidden":
    case "rest":
      return { w: Math.max(60, Math.round(row * 0.6)), h: 28, rt: 0, rb: 14, o: 0, ...NO_HAT };
    case "wings":
      return face.lifted
        ? { w: row + 10, h: 36, rt: 0, rb: 18, o: 1, ...NO_HAT }
        : { w: row, h: PILL_HEIGHT, rt: 0, rb: 16, o: 1, ...NO_HAT };
    case "card":
      return { w: PILL_CARD_WIDTH, h: PILL_HEIGHT + m.body, rt: 0, rb: isMac ? 18 : 8, o: 1, ...NO_HAT };
    case "drawer":
      return { w: DRAWER_WIDTH, h: PILL_HEIGHT + m.body, rt: 0, rb: isMac ? 18 : 8, o: 1, ...NO_HAT };
  }
}

export function padsOf(face: Face, display: AmbientDisplay): Pads {
  if (display.kind === "notch") {
    return opens(face)
      ? { near: 0, side: SHADOW_PAD, far: SHADOW_PAD }
      : { near: 0, side: 0, far: 0 };
  }
  const near = display.anchor === "top" ? MENU_BAR_GAP : TASKBAR_GAP;
  return { near, side: SHADOW_PAD, far: SHADOW_PAD };
}

export interface Size {
  width: number;
  height: number;
}

export const NO_SIZE: Size = { width: 0, height: 0 };

/** The window a face rests in: exactly its shape plus pads, or nothing. */
export function envelopeOf(face: Face, shape: Shape, pads: Pads): Size {
  if (face.kind === "hidden") return NO_SIZE;
  return {
    width: Math.ceil(shape.w + 2 * pads.side),
    height: Math.ceil(fullHeight(shape) + pads.near + pads.far),
  };
}

/** Room past the target an underdamped spring may overshoot into. */
const OVERSHOOT = 8;

/** The window a transition runs in: big enough for where the shape is and
 *  where it is going, so the frame never has to move mid-spring. */
export function transitionEnvelope(from: Size, to: Size): Size {
  if (to.width === 0) return from;
  return {
    width: Math.max(from.width, to.width + 2 * OVERSHOOT),
    height: Math.max(from.height, to.height + OVERSHOOT),
  };
}

/** Room a fixed window keeps below the notch for the card's body, which is
 *  at most a title, a detail line and a row of buttons. */
const CARD_BODY_ROOM = 120;

/**
 * The one window a notch surface draws every face in. A resize shows a
 * stale frame of the old layer, offset from the new one, so the window is
 * sized once for the open card and grows only if a face ever outgrows it.
 * While a drawer can hang (`drawerRoom`) it grows once more, before the
 * drawer opens, to the tallest drawer; the frame stays pinned top-centre,
 * so what it draws never moves. It never shrinks while the display lasts;
 * the area around the shape lets the pointer through.
 */
export function fixedEnvelope(
  display: Extract<AmbientDisplay, { kind: "notch" }>,
  current: Size,
  needs: Size,
  drawerRoom = false,
): Size {
  const card = transitionEnvelope(NO_SIZE, {
    width: NOTCH_CARD_WIDTH + 2 * SHADOW_PAD,
    height: Math.ceil(display.height + CARD_BODY_ROOM + SHADOW_PAD),
  });
  const drawer = drawerRoom
    ? transitionEnvelope(NO_SIZE, {
        width: DRAWER_WIDTH + 2 * SHADOW_PAD,
        height: Math.ceil(display.height + DRAWER_BODY_MAX + SHADOW_PAD),
      })
    : NO_SIZE;
  const grown = transitionEnvelope(NO_SIZE, needs);
  return {
    width: Math.max(current.width, card.width, drawer.width, grown.width),
    height: Math.max(current.height, card.height, drawer.height, grown.height),
  };
}

/** Where a `w` × `h` shape sits in a `window`-sized frame: centred, against
 *  the anchored edge less its `near` pad. Null for a hidden window. */
export function shapeRect(
  shape: { w: number; h: number; hh?: number },
  window: Size,
  display: AmbientDisplay,
  near: number,
): WindowRect | null {
  if (window.width === 0) return null;
  const top = display.kind === "notch" || display.anchor === "top";
  const height = fullHeight(shape);
  return {
    x: (window.width - shape.w) / 2,
    y: top ? near : window.height - near - height,
    width: shape.w,
    height,
  };
}

/** How long a glance stays up at least, so a pointer that brushes the notch
 *  doesn't flick it open and shut. */
export const GLANCE_HOLD_MS = 600;

/** How long to wait after the pointer leaves before closing: the grace, or
 *  what remains of the glance's minimum hold if that is longer. */
export function closeDelay(now: number, glancedAt: number | null, grace: number): number {
  if (glancedAt === null) return grace;
  return Math.max(grace, glancedAt + GLANCE_HOLD_MS - now);
}

/** The bottom hat's corners: the name tab's radius below, and a small
 *  concave fillet where it leaves the notch, so the two read as one shape. */
const HAT_RADIUS = 10;
const HAT_FILLET = 4;

/**
 * The notch outline: a concave ear of radius `rt` flaring into the bezel at
 * each top corner, straight sides, and convex bottom corners of radius `rb`.
 * The top `bleed` runs the full width so the shape fuses with the bezel. A
 * `hw` × `hh` hat hangs centred from the bottom edge.
 */
export function notchPath(
  w: number,
  h: number,
  rt: number,
  rb: number,
  bleed = 2,
  hw = 0,
  hh = 0,
): string {
  const r = Math.max(0, Math.min(rb, (w - 2 * rt) / 2, h - rt - bleed));
  const y0 = bleed;
  const f = (n: number) => +n.toFixed(2);
  const hat: string[] = [];
  if (hw >= 1 && hh >= 1) {
    const x0 = (w - hw) / 2;
    const x1 = x0 + hw;
    const fl = Math.max(0, Math.min(HAT_FILLET, hh / 2, x0 - rt - r));
    const hr = Math.max(0, Math.min(HAT_RADIUS, hh - fl, hw / 2));
    const b = h + hh;
    hat.push(
      `L${f(x0 - fl)} ${f(h)}`,
      `Q${f(x0)} ${f(h)} ${f(x0)} ${f(h + fl)}`,
      `L${f(x0)} ${f(b - hr)}`,
      `Q${f(x0)} ${f(b)} ${f(x0 + hr)} ${f(b)}`,
      `L${f(x1 - hr)} ${f(b)}`,
      `Q${f(x1)} ${f(b)} ${f(x1)} ${f(b - hr)}`,
      `L${f(x1)} ${f(h + fl)}`,
      `Q${f(x1)} ${f(h)} ${f(x1 + fl)} ${f(h)}`,
    );
  }
  return [
    `M0 0`,
    `L0 ${f(y0)}`,
    `Q${f(rt)} ${f(y0)} ${f(rt)} ${f(y0 + rt)}`,
    `L${f(rt)} ${f(h - r)}`,
    `Q${f(rt)} ${f(h)} ${f(rt + r)} ${f(h)}`,
    ...hat,
    `L${f(w - rt - r)} ${f(h)}`,
    `Q${f(w - rt)} ${f(h)} ${f(w - rt)} ${f(h - r)}`,
    `L${f(w - rt)} ${f(y0 + rt)}`,
    `Q${f(w - rt)} ${f(y0)} ${f(w)} ${f(y0)}`,
    `L${f(w)} 0Z`,
  ].join(" ");
}
