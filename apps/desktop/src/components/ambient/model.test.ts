import { describe, expect, it } from "vitest";
import type { AmbientDisplay, ShellPresence } from "@/lib/tauri";
import type { AmbientFlash } from "@/lib/events";
import {
  DRAWER_BODY_MAX,
  INITIAL,
  GLANCE_HOLD_MS,
  NO_SIZE,
  activityOf,
  closeDelay,
  drawsLevels,
  envelopeOf,
  faceOf,
  fixedEnvelope,
  fullHeight,
  hatOf,
  HAT_HEIGHT,
  nextDictation,
  notchPath,
  padsOf,
  reduce,
  shapeOf,
  shapeRect,
  transitionEnvelope,
  type Activity,
  type AmbientState,
} from "./model";

const NOTCH: AmbientDisplay = { kind: "notch", width: 191, height: 32 };
const MENU_BAR: AmbientDisplay = { kind: "pill", anchor: "top" };
const TASKBAR: AmbientDisplay = { kind: "pill", anchor: "bottom" };

const presence = (p: Partial<ShellPresence>): ShellPresence => ({
  seq: 1,
  state: "rewind_on",
  title: "Rewind on",
  detail: null,
  kept: "",
  action: null,
  ...p,
});

const IDLE: Activity = { kind: "idle", rewindOn: true };
const RECORDING: Activity = { kind: "recording", startedAt: 1000, title: "Standup" };
const DICTATING: Activity = { kind: "dictating", startedAt: 1000, slotName: "Email" };
const NO_SOUND: AmbientFlash = { kind: "dictation-issue", issue: "no-input", retry: null };
const SAVED: AmbientFlash = { kind: "saved", title: "Standup", seconds: 90 };
const PASTED: AmbientFlash = { kind: "delivered", delivery: "pasted", aiFailed: false, pasteBlocked: false };
const state = (s: Partial<AmbientState>): AmbientState => ({ ...INITIAL, ...s });

describe("activityOf", () => {
  const session = { title: "Standup", startedAt: 1000 };
  const dictation = { phase: "recording", slotName: "Email", startedAt: 2000 } as const;

  it("reads blocked over a live dictation, the dictation over a recording, then idle", () => {
    const action = { kind: "open_audio_settings", label: "Open settings" } as const;
    const blocked = presence({ state: "needs_you", title: "Microphone unavailable", action });
    expect(activityOf(blocked, session, dictation)).toEqual({
      kind: "blocked",
      title: "Microphone unavailable",
      action,
    });
    expect(activityOf(presence({ state: "capture" }), session, dictation)).toEqual({
      kind: "dictating",
      startedAt: 2000,
      slotName: "Email",
    });
    expect(activityOf(presence({ state: "capture" }), session)).toEqual({
      kind: "recording",
      title: "Standup",
      startedAt: 1000,
    });
    expect(activityOf(presence({ state: "idle" }), null)).toEqual({ kind: "idle", rewindOn: false });
    expect(activityOf(null, null)).toEqual({ kind: "idle", rewindOn: false });
  });

  it("tells a dictation's transcribing and processing apart", () => {
    expect(activityOf(null, null, { ...dictation, phase: "transcribing" })).toEqual({
      kind: "finishing",
      step: "transcribing",
      slotName: "Email",
    });
    expect(activityOf(null, null, { ...dictation, phase: "processing" })).toEqual({
      kind: "finishing",
      step: "processing",
      slotName: "Email",
    });
  });

  it("reads capture main hasn't given it, such as a dictation in the pill, as idle with the mic open", () => {
    expect(activityOf(presence({ state: "capture" }), null)).toEqual({ kind: "idle", rewindOn: true });
  });
});

describe("nextDictation", () => {
  it("starts the clock on recording and keeps it while the dictation carries on", () => {
    const rec = nextDictation(null, "recording", "Email", 1000);
    expect(rec).toEqual({ phase: "recording", slotName: "Email", startedAt: 1000 });
    expect(nextDictation(rec, "recording", "Email", 5000)?.startedAt).toBe(1000);
    const busy = nextDictation(rec, "transcribing", "Email", 6000);
    expect(busy).toEqual({ phase: "transcribing", slotName: "Email", startedAt: 1000 });
    expect(nextDictation(busy, "idle", null, 7000)).toBeNull();
    // A new recording after the last one finished starts fresh.
    expect(nextDictation(busy, "recording", "Email", 8000)?.startedAt).toBe(8000);
  });
});

describe("reduce", () => {
  it("glances only from collapsed, and a click toggles the card", () => {
    const glance = reduce(INITIAL, { type: "dwell" });
    expect(glance.mode).toBe("glance");
    const card = reduce(glance, { type: "click" });
    expect(card.mode).toBe("card");
    expect(reduce(card, { type: "dwell" }).mode).toBe("card");
    expect(reduce(card, { type: "click" }).mode).toBe("collapsed");
    expect(reduce(card, { type: "dismiss" }).mode).toBe("collapsed");
  });

  it("a flash collapses the card and expires only itself", () => {
    const flashed = reduce(state({ mode: "card" }), { type: "flash", flash: SAVED });
    expect(flashed).toEqual({ ...INITIAL, mode: "collapsed", flash: SAVED });
    const newer: AmbientFlash = PASTED;
    const replaced = reduce(flashed, { type: "flash", flash: newer });
    expect(reduce(replaced, { type: "expire", flash: SAVED }).flash).toBe(newer);
    expect(reduce(replaced, { type: "expire", flash: newer }).flash).toBeNull();
  });
});

describe("faceOf", () => {
  it.each([
    ["idle on a notch rests as bare hardware", IDLE, INITIAL, NOTCH, { kind: "rest" }],
    ["idle on a pill draws nothing", IDLE, INITIAL, MENU_BAR, { kind: "hidden" }],
    [
      "a glance shows Rewind",
      IDLE,
      state({ mode: "glance" }),
      NOTCH,
      { kind: "wings", parts: "rewind", lifted: true },
    ],
    [
      "recording shows its wings",
      RECORDING,
      INITIAL,
      TASKBAR,
      { kind: "wings", parts: "recording", lifted: false },
    ],
    [
      "a flash wins over live wings and a glance",
      RECORDING,
      state({ mode: "glance", flash: SAVED }),
      NOTCH,
      { kind: "wings", parts: "saved", lifted: false },
    ],
    ["the card wins over a flash", IDLE, state({ mode: "card", flash: SAVED }), NOTCH, { kind: "card" }],
    [
      "blocked holds a wing",
      { kind: "blocked", title: "Microphone unavailable", action: null },
      INITIAL,
      MENU_BAR,
      { kind: "wings", parts: "blocked", lifted: false },
    ],
    [
      "a dictation shows its live wings in the notch",
      DICTATING,
      INITIAL,
      NOTCH,
      { kind: "wings", parts: "dictating", lifted: false },
    ],
    [
      "a dictation being transcribed shows its own wings",
      { kind: "finishing", step: "transcribing", slotName: "Email" },
      INITIAL,
      NOTCH,
      { kind: "wings", parts: "finishing", lifted: false },
    ],
    [
      "a dictation toast wins over the dictation's live wings",
      DICTATING,
      state({ flash: NO_SOUND }),
      MENU_BAR,
      { kind: "wings", parts: "dictation-issue", lifted: false },
    ],
    [
      "Pasted under the menu bar",
      IDLE,
      state({ flash: PASTED }),
      MENU_BAR,
      { kind: "wings", parts: "delivered", lifted: false },
    ],
  ] as const)("%s", (_, activity, s, display, face) => {
    expect(faceOf(activity, s, display, false)).toEqual(face);
  });

  it("makes way for the dictation pill whatever it would draw", () => {
    expect(faceOf(RECORDING, state({ mode: "card" }), TASKBAR, true)).toEqual({ kind: "hidden" });
  });
});

describe("drawsLevels", () => {
  it("streams only for live wings and a live card", () => {
    expect(drawsLevels({ kind: "wings", parts: "recording", lifted: false }, RECORDING)).toBe(true);
    expect(drawsLevels({ kind: "card" }, RECORDING)).toBe(true);
    expect(drawsLevels({ kind: "wings", parts: "dictating", lifted: false }, DICTATING)).toBe(true);
    const finishing: Activity = { kind: "finishing", step: "processing", slotName: "Email" };
    expect(drawsLevels({ kind: "wings", parts: "finishing", lifted: false }, finishing)).toBe(false);
    expect(drawsLevels({ kind: "card" }, finishing)).toBe(false);
    expect(drawsLevels({ kind: "card" }, IDLE)).toBe(false);
    expect(drawsLevels({ kind: "wings", parts: "saved", lifted: false }, IDLE)).toBe(false);
    expect(drawsLevels({ kind: "rest" }, IDLE)).toBe(false);
  });
});

describe("geometry", () => {
  const m = { wing: 36, row: 120, body: 80 };

  it("rests on exactly the hardware notch, with no room around it", () => {
    const face = { kind: "rest" } as const;
    const shape = shapeOf(face, NOTCH, m, true);
    expect(shape).toEqual({ w: 191, h: 32, rt: 6, rb: 14, o: 1, hw: 0, hh: 0 });
    expect(envelopeOf(face, shape, padsOf(face, NOTCH))).toEqual({ width: 191, height: 32 });
  });

  it("grows wings of content plus 26 (at least 40) each side, at notch height", () => {
    const wings = shapeOf({ kind: "wings", parts: "recording", lifted: false }, NOTCH, m, true);
    expect(wings).toEqual({ w: 191 + 2 * 62, h: 32, rt: 6, rb: 14, o: 1, hw: 0, hh: 0 });
    const narrow = shapeOf({ kind: "wings", parts: "dictating", lifted: false }, NOTCH, { ...m, wing: 4 }, true);
    expect(narrow.w).toBe(191 + 2 * 40);
    const glance = shapeOf({ kind: "wings", parts: "rewind", lifted: true }, NOTCH, m, true);
    expect(glance).toEqual({ w: 191 + 2 * 62 + 16, h: 38, rt: 8, rb: 16, o: 1, hw: 0, hh: 0 });
  });

  it("opens a 460-wide card with room for its shadow", () => {
    const face = { kind: "card" } as const;
    const card = shapeOf(face, NOTCH, m, true);
    expect(card).toEqual({ w: 460, h: 112, rt: 16, rb: 22, o: 1, hw: 0, hh: 0 });
    expect(envelopeOf(face, card, padsOf(face, NOTCH))).toEqual({ width: 508, height: 136 });
  });

  it("rounds the Windows card at 8 and the macOS one at 18", () => {
    expect(shapeOf({ kind: "card" }, TASKBAR, m, false).rb).toBe(8);
    expect(shapeOf({ kind: "card" }, MENU_BAR, m, true).rb).toBe(18);
  });

  it("keeps the pill's gap to its bar on the anchored side", () => {
    const face = { kind: "wings", parts: "recording", lifted: false } as const;
    expect(padsOf(face, MENU_BAR).near).toBe(6);
    expect(padsOf(face, TASKBAR).near).toBe(12);
    const shape = shapeOf(face, TASKBAR, m, false);
    expect(shape).toEqual({ w: 120, h: 32, rt: 0, rb: 16, o: 1, hw: 0, hh: 0 });
    expect(envelopeOf(face, shape, padsOf(face, TASKBAR))).toEqual({ width: 168, height: 68 });
  });

  it("hides the window for a hidden face", () => {
    const face = { kind: "hidden" } as const;
    expect(envelopeOf(face, shapeOf(face, MENU_BAR, m, true), padsOf(face, MENU_BAR))).toEqual({
      width: 0,
      height: 0,
    });
  });

  it("holds the old frame and the new shape, plus overshoot, while moving", () => {
    expect(transitionEnvelope({ width: 191, height: 32 }, { width: 508, height: 136 })).toEqual({
      width: 524,
      height: 144,
    });
    expect(transitionEnvelope({ width: 508, height: 136 }, { width: 191, height: 32 })).toEqual({
      width: 508,
      height: 136,
    });
    expect(transitionEnvelope({ width: 168, height: 68 }, { width: 0, height: 0 })).toEqual({
      width: 168,
      height: 68,
    });
  });

  it("sizes a notch's one window for the open card, before any face needs it", () => {
    // 14" MacBook Pro: a 224 × 38 notch.
    const notch = { kind: "notch", width: 224, height: 38 } as const;
    const stage = fixedEnvelope(notch, NO_SIZE, { width: 224, height: 38 });
    expect(stage).toEqual({ width: 524, height: 190 });
    // Every face the 1800-pt screen shows fits it: rest, lifted wings, card.
    const m = { wing: 60, row: 0, body: 86 };
    for (const face of [
      { kind: "rest" },
      { kind: "wings", parts: "recording", lifted: true },
      { kind: "card" },
    ] as const) {
      const need = envelopeOf(face, shapeOf(face, notch, m, true), padsOf(face, notch));
      expect(fixedEnvelope(notch, stage, need)).toEqual(stage);
    }
  });

  it("grows the notch's window for a face that outgrows it, and never shrinks it", () => {
    const grown = fixedEnvelope(NOTCH, { width: 524, height: 184 }, { width: 560, height: 38 });
    expect(grown).toEqual({ width: 576, height: 184 });
    expect(fixedEnvelope(NOTCH, grown, { width: 191, height: 32 })).toEqual(grown);
  });

  it("reports a fractional notch exactly, however the window rounds", () => {
    const notch = { kind: "notch", width: 224.5, height: 38 } as const;
    const face = { kind: "rest" } as const;
    const shape = shapeOf(face, notch, { wing: 0, row: 0, body: 0 }, true);
    const stage = fixedEnvelope(notch, NO_SIZE, envelopeOf(face, shape, padsOf(face, notch)));
    expect(Number.isInteger(stage.width)).toBe(true);
    expect(shapeRect(shape, stage, notch, 0)).toEqual({
      x: (stage.width - 224.5) / 2,
      y: 0,
      width: 224.5,
      height: 38,
    });
  });

  it("puts a pill's rect against its bar, past the gap", () => {
    const shape = { w: 200, h: 32 };
    expect(shapeRect(shape, { width: 248, height: 62 }, MENU_BAR, 6)).toEqual({
      x: 24,
      y: 6,
      width: 200,
      height: 32,
    });
    expect(shapeRect(shape, { width: 248, height: 68 }, TASKBAR, 12)).toEqual({
      x: 24,
      y: 24,
      width: 200,
      height: 32,
    });
    expect(shapeRect(shape, NO_SIZE, TASKBAR, 12)).toBeNull();
  });

  it("closes after the grace, or once a fresh glance has held long enough", () => {
    expect(closeDelay(1000, null, 400)).toBe(400);
    // Left 100 ms into a glance: it holds to its minimum.
    expect(closeDelay(1100, 1000, 400)).toBe(GLANCE_HOLD_MS - 100);
    // Left well after: just the grace.
    expect(closeDelay(5000, 1000, 400)).toBe(400);
  });

  it("draws a notch whose ears meet the top edge and whose bottom is flat", () => {
    expect(notchPath(191, 32, 6, 14)).toBe(
      "M0 0 L0 2 Q6 2 6 8 L6 18 Q6 32 20 32 L171 32 Q185 32 185 18 L185 8 Q185 2 191 2 L191 0Z",
    );
  });
});

describe("the live insights drawer", () => {
  const docked = (s: Partial<AmbientState>, display: AmbientDisplay = NOTCH, activity: Activity = RECORDING) =>
    faceOf(activity, state(s), display, false, true);

  it("hangs open under the wings while recording, and only while docked", () => {
    expect(docked({})).toEqual({ kind: "drawer", parts: "recording", peek: false });
    expect(faceOf(RECORDING, INITIAL, NOTCH, false, false).kind).toBe("wings");
    // The same drawer on a pill above the taskbar or under a menu bar.
    expect(docked({}, TASKBAR).kind).toBe("drawer");
    expect(docked({}, MENU_BAR).kind).toBe("drawer");
    // Not recording: no drawer, whatever is docked.
    expect(docked({}, NOTCH, IDLE).kind).toBe("rest");
    const blocked: Activity = { kind: "blocked", title: "Microphone unavailable", action: null };
    expect(docked({}, NOTCH, blocked)).toEqual({ kind: "wings", parts: "blocked", lifted: false });
  });

  it("gives way to the card, the dictation pill and a dictation, and keeps its place over a flash", () => {
    expect(docked({ mode: "card" })).toEqual({ kind: "card" });
    expect(faceOf(RECORDING, INITIAL, TASKBAR, true, true)).toEqual({ kind: "hidden" });
    expect(docked({}, NOTCH, DICTATING)).toEqual({ kind: "wings", parts: "dictating", lifted: false });
    expect(docked({ flash: PASTED }).kind).toBe("drawer");
  });

  it("folds into the wings, peeks on a glance, and a click on the peek pins it open", () => {
    const folded = reduce(INITIAL, { type: "collapse" });
    expect(folded.drawer).toBe("collapsed");
    expect(docked(folded)).toEqual({ kind: "wings", parts: "recording", lifted: false });
    const peeking = reduce(folded, { type: "dwell" });
    expect(docked(peeking)).toEqual({ kind: "drawer", parts: "recording", peek: true });
    // The pointer leaves: back into the wings.
    expect(docked(reduce(peeking, { type: "dismiss" })).kind).toBe("wings");
    const pinned = reduce(peeking, { type: "expand" });
    expect(pinned).toMatchObject({ mode: "collapsed", drawer: "open" });
    expect(docked(pinned)).toEqual({ kind: "drawer", parts: "recording", peek: false });
    // A pinned drawer stays open when the pointer leaves.
    expect(docked(reduce(reduce(pinned, { type: "dwell" }), { type: "dismiss" })).kind).toBe("drawer");
  });

  it("marks a new result only while folded and unseen, until a peek or expand", () => {
    expect(reduce(INITIAL, { type: "result" }).unseen).toBe(false);
    const folded = reduce(INITIAL, { type: "collapse" });
    const marked = reduce(folded, { type: "result" });
    expect(marked.unseen).toBe(true);
    expect(reduce(marked, { type: "dwell" }).unseen).toBe(false);
    expect(reduce(marked, { type: "expand" }).unseen).toBe(false);
    // Arriving during a peek, it is seen.
    expect(reduce(reduce(folded, { type: "dwell" }), { type: "result" }).unseen).toBe(false);
  });

  it("draws the level and shapes the drawer like an open card, 440 wide", () => {
    const face = { kind: "drawer", parts: "recording", peek: false } as const;
    expect(drawsLevels(face, RECORDING)).toBe(true);
    const m = { wing: 40, row: 200, body: 180 };
    expect(shapeOf(face, NOTCH, m, true)).toEqual({ w: 440, h: 32 + 180, rt: 16, rb: 22, o: 1, hw: 0, hh: 0 });
    expect(shapeOf(face, TASKBAR, m, false)).toEqual({ w: 440, h: 32 + 180, rt: 0, rb: 8, o: 1, hw: 0, hh: 0 });
    expect(padsOf(face, NOTCH)).toEqual({ near: 0, side: 24, far: 24 });
  });

  it("grows the notch's window once for the tallest drawer, pinned top-centre, and never back", () => {
    // 14" MacBook Pro: a 224 × 38 notch, whose window is 524 × 190.
    const notch = { kind: "notch", width: 224, height: 38 } as const;
    const stage = fixedEnvelope(notch, NO_SIZE, { width: 224, height: 38 });
    const room = fixedEnvelope(notch, stage, { width: 224, height: 38 }, true);
    expect(room).toEqual({ width: 524, height: 38 + DRAWER_BODY_MAX + 24 + 8 });
    // The tallest drawer the page lets grow fits it; the drawer's rect sits
    // top-centre, where the card's does.
    const face = { kind: "drawer", parts: "recording", peek: false } as const;
    const tallest = shapeOf(face, notch, { wing: 60, row: 0, body: DRAWER_BODY_MAX }, true);
    const need = envelopeOf(face, tallest, padsOf(face, notch));
    expect(fixedEnvelope(notch, room, need, true)).toEqual(room);
    expect(shapeRect(tallest, room, notch, 0)).toEqual({
      x: (524 - 440) / 2,
      y: 0,
      width: 440,
      height: 38 + DRAWER_BODY_MAX,
    });
    // Insights ending doesn't shrink it mid-use.
    expect(fixedEnvelope(notch, room, { width: 224, height: 38 }, false)).toEqual(room);
  });
});

describe("the notch's bottom hat", () => {
  const wings = { kind: "wings", parts: "dictating", lifted: false } as const;
  const m = { wing: 40, row: 0, body: 0, hat: 64.4 };

  it("hangs the slot's name below a dictation's wings, on a notch only", () => {
    expect(hatOf(wings, DICTATING, NOTCH)).toBe("Email");
    const finishing: Activity = { kind: "finishing", step: "transcribing", slotName: "Email" };
    expect(hatOf({ ...wings, parts: "finishing" }, finishing, NOTCH)).toBe("Email");
    // Through a no-sound toast while it records.
    expect(hatOf({ ...wings, parts: "dictation-issue" }, DICTATING, NOTCH)).toBe("Email");
    expect(hatOf(wings, DICTATING, MENU_BAR)).toBeNull();
    expect(hatOf({ kind: "card" }, DICTATING, NOTCH)).toBeNull();
    expect(hatOf({ ...wings, parts: "recording" }, RECORDING, NOTCH)).toBeNull();
    expect(hatOf(wings, { ...DICTATING, slotName: null } as Activity, NOTCH)).toBeNull();
  });

  it("adds the hat to the shape, its window and its hit rect", () => {
    const shape = shapeOf(wings, NOTCH, m, true);
    expect(shape).toMatchObject({ hw: 65, hh: HAT_HEIGHT, h: 32 });
    expect(fullHeight(shape)).toBe(32 + HAT_HEIGHT);
    expect(shapeOf(wings, NOTCH, { ...m, hat: 0 }, true)).toMatchObject({ hw: 0, hh: 0 });
    expect(envelopeOf(wings, shape, padsOf(wings, NOTCH)).height).toBe(50);
    expect(shapeRect(shape, { width: 524, height: 184 }, NOTCH, 0)).toEqual({
      x: (524 - shape.w) / 2,
      y: 0,
      width: shape.w,
      height: 50,
    });
  });

  it("draws the hat into the notch's outline, filleted where it leaves it", () => {
    const plain = notchPath(191, 32, 6, 14);
    expect(notchPath(191, 32, 6, 14, 2, 0, 0)).toBe(plain);
    expect(notchPath(191, 32, 6, 14, 2, 61, 18)).toBe(
      "M0 0 L0 2 Q6 2 6 8 L6 18 Q6 32 20 32 L61 32 Q65 32 65 36 L65 40 Q65 50 75 50 L116 50 Q126 50 126 40 L126 36 Q126 32 130 32 L171 32 Q185 32 185 18 L185 8 Q185 2 191 2 L191 0Z",
    );
  });
});
