import { describe, expect, it } from "vitest";
import type { AmbientDisplay, ShellPresence } from "@/lib/tauri";
import type { AmbientFlash } from "@/lib/events";
import {
  INITIAL,
  activityOf,
  drawsLevels,
  envelopeOf,
  faceOf,
  notchPath,
  padsOf,
  reduce,
  shapeOf,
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
const SAVED: AmbientFlash = { kind: "saved", title: "Standup", seconds: 90 };
const state = (s: Partial<AmbientState>): AmbientState => ({ ...INITIAL, ...s });

describe("activityOf", () => {
  it("reads blocked over a recording, the recording over dictation, then idle", () => {
    const session = { title: "Standup", startedAt: 1000 };
    const action = { kind: "open_audio_settings", label: "Open settings" } as const;
    expect(
      activityOf(presence({ state: "needs_you", title: "Microphone unavailable", action }), session),
    ).toEqual({ kind: "blocked", title: "Microphone unavailable", action });
    expect(activityOf(presence({ state: "capture" }), session)).toEqual({
      kind: "recording",
      title: "Standup",
      startedAt: 1000,
    });
    expect(activityOf(presence({ state: "capture" }), null)).toEqual({ kind: "dictating" });
    expect(activityOf(presence({ state: "idle" }), null)).toEqual({ kind: "idle", rewindOn: false });
    expect(activityOf(null, null)).toEqual({ kind: "idle", rewindOn: false });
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
    expect(flashed).toEqual({ mode: "collapsed", flash: SAVED });
    const newer: AmbientFlash = { kind: "pasted" };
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
      "Pasted under the menu bar",
      IDLE,
      state({ flash: { kind: "pasted" } }),
      MENU_BAR,
      { kind: "wings", parts: "pasted", lifted: false },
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
    expect(shape).toEqual({ w: 191, h: 32, rt: 6, rb: 14, o: 1 });
    expect(envelopeOf(face, shape, padsOf(face, NOTCH))).toEqual({ width: 191, height: 32 });
  });

  it("grows wings of content plus 26 (at least 40) each side, at notch height", () => {
    const wings = shapeOf({ kind: "wings", parts: "recording", lifted: false }, NOTCH, m, true);
    expect(wings).toEqual({ w: 191 + 2 * 62, h: 32, rt: 6, rb: 14, o: 1 });
    const narrow = shapeOf({ kind: "wings", parts: "dictating", lifted: false }, NOTCH, { ...m, wing: 4 }, true);
    expect(narrow.w).toBe(191 + 2 * 40);
    const glance = shapeOf({ kind: "wings", parts: "rewind", lifted: true }, NOTCH, m, true);
    expect(glance).toEqual({ w: 191 + 2 * 62 + 16, h: 38, rt: 8, rb: 16, o: 1 });
  });

  it("opens a 460-wide card with room for its shadow", () => {
    const face = { kind: "card" } as const;
    const card = shapeOf(face, NOTCH, m, true);
    expect(card).toEqual({ w: 460, h: 112, rt: 16, rb: 22, o: 1 });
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
    expect(shape).toEqual({ w: 120, h: 32, rt: 0, rb: 16, o: 1 });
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

  it("draws a notch whose ears meet the top edge and whose bottom is flat", () => {
    expect(notchPath(191, 32, 6, 14)).toBe(
      "M0 0 L0 2 Q6 2 6 8 L6 18 Q6 32 20 32 L171 32 Q185 32 185 18 L185 8 Q185 2 191 2 L191 0Z",
    );
  });
});
