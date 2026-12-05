import { describe, expect, it } from "vitest";
import type { DeliveryFlash, DictationIssueFlash } from "@/lib/events";
import {
  ATTENTION_MS,
  FLASH_MS,
  RESUME_MIN_MS,
  deliveryToast,
  flashDuration,
  issueToast,
  pauseCountdown,
  resumeCountdown,
  startCountdown,
} from "./toast";

const delivered = (d: Partial<DeliveryFlash> = {}): DeliveryFlash => ({
  kind: "delivered",
  delivery: "pasted",
  aiFailed: false,
  pasteBlocked: false,
  ...d,
});

describe("deliveryToast", () => {
  it.each([
    [delivered(), "Pasted", null, []],
    [delivered({ delivery: "copied" }), "Copied", "⌘V to paste", []],
    [delivered({ delivery: "note-created" }), "Saved as a note", null, []],
    [delivered({ aiFailed: true }), "Pasted as spoken", null, ["AI settings"]],
    [delivered({ delivery: "note-created", aiFailed: true }), "Saved as spoken", null, ["AI settings"]],
    [delivered({ delivery: "copied", aiFailed: true }), "Copied as spoken", null, ["AI settings"]],
    [delivered({ delivery: "copied", pasteBlocked: true }), "Copied, not pasted", null, ["Allow paste"]],
    [
      delivered({ delivery: "copied", pasteBlocked: true, aiFailed: true }),
      "Copied as spoken",
      null,
      ["Allow paste", "AI settings"],
    ],
  ] as const)("says %j as %s", (flash, title, detail, labels) => {
    const toast = deliveryToast(flash, "⌘V");
    expect(toast.title).toBe(title);
    expect(toast.detail).toBe(detail);
    expect(toast.actions.map((a) => a.label)).toEqual(labels);
    expect(toast.attention).toBe(labels.length > 0);
  });

  it("names each fix by the action main carries out", () => {
    const toast = deliveryToast(delivered({ pasteBlocked: true, aiFailed: true }), "⌘V");
    expect(toast.actions.map((a) => a.action)).toEqual(["paste-permission", "ai-settings"]);
  });
});

describe("flashDuration", () => {
  it("keeps what needs the user up longer", () => {
    expect(flashDuration(delivered())).toBe(FLASH_MS);
    expect(flashDuration({ kind: "update" })).toBe(FLASH_MS);
    expect(flashDuration({ kind: "saved", title: "", seconds: 1 })).toBe(FLASH_MS);
    expect(flashDuration(delivered({ aiFailed: true }))).toBe(ATTENTION_MS);
    expect(flashDuration(delivered({ pasteBlocked: true }))).toBe(ATTENTION_MS);
    expect(FLASH_MS).toBe(2500);
    expect(ATTENTION_MS).toBe(5000);
  });
});

describe("countdown", () => {
  it("stops while paused and keeps what was left", () => {
    const running = startCountdown(2500, 1000);
    const paused = pauseCountdown(running, 2000);
    expect(paused).toEqual({ left: 1500, since: null });
    // Pausing again changes nothing.
    expect(pauseCountdown(paused, 9000)).toBe(paused);
    expect(resumeCountdown(paused, 9000)).toEqual({ left: 1500, since: 9000 });
  });

  it("resumes with at least the floor left", () => {
    const paused = pauseCountdown(startCountdown(2500, 0), 2400);
    expect(resumeCountdown(paused, 5000)).toEqual({ left: RESUME_MIN_MS, since: 5000 });
  });

  it("never runs below zero, and a running countdown ignores a resume", () => {
    const running = startCountdown(1000, 0);
    expect(pauseCountdown(running, 5000).left).toBe(0);
    expect(resumeCountdown(running, 5000)).toBe(running);
  });
});

describe("issueToast", () => {
  const issue = (d: Partial<DictationIssueFlash> = {}): DictationIssueFlash => ({
    kind: "dictation-issue",
    issue: "no-speech",
    retry: { keys: "⌃⇧D", hold: true },
    ...d,
  });

  it.each([
    [issue({ issue: "no-input", retry: null }), "No sound from the mic", null, FLASH_MS],
    [issue(), "Didn't catch that", "hold ⌃⇧D to try again", ATTENTION_MS],
    [issue({ issue: "error" }), "Dictation failed", "hold ⌃⇧D to try again", ATTENTION_MS],
    [issue({ issue: "error", retry: { keys: "Ctrl+Shift+D", hold: false } }), "Dictation failed", "press Ctrl+Shift+D to try again", ATTENTION_MS],
    [issue({ retry: null }), "Didn't catch that", null, ATTENTION_MS],
  ] as const)("says %j as %s", (flash, title, detail, ms) => {
    expect(issueToast(flash)).toEqual({ title, detail });
    expect(flashDuration(flash)).toBe(ms);
  });
});
