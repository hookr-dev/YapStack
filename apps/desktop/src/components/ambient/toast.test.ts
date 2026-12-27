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
  reason: null,
  ...d,
});

describe("deliveryToast", () => {
  it.each([
    [delivered(), "Pasted", null, false],
    [delivered({ delivery: "copied" }), "Copied", "⌘V to paste", false],
    [delivered({ delivery: "note-created" }), "Saved as a note", null, false],
    [delivered({ reason: "Key rejected." }), "Pasted as spoken", "Key rejected.", true],
    [delivered({ delivery: "note-created", reason: "Key rejected." }), "Saved as spoken", "Key rejected.", true],
    [delivered({ delivery: "copied", reason: "Key rejected." }), "Copied as spoken", "Key rejected.", true],
  ] as const)("says %j as %s", (flash, title, detail, attention) => {
    const toast = deliveryToast(flash, "⌘V");
    expect(toast.title).toBe(title);
    expect(toast.detail).toBe(detail);
    expect(toast.attention).toBe(attention);
  });
});

describe("flashDuration", () => {
  it("keeps what needs the user up longer", () => {
    expect(flashDuration(delivered())).toBe(FLASH_MS);
    expect(flashDuration({ kind: "update" })).toBe(FLASH_MS);
    expect(flashDuration({ kind: "saved", title: "", seconds: 1 })).toBe(FLASH_MS);
    expect(flashDuration(delivered({ reason: "Key rejected." }))).toBe(ATTENTION_MS);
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
    [issue({ issue: "error", reason: "The API key was rejected." }), "Dictation failed", "The API key was rejected.", ATTENTION_MS],
    [issue({ issue: "error", retry: { keys: "Ctrl+Shift+D", hold: false } }), "Dictation failed", "press Ctrl+Shift+D to try again", ATTENTION_MS],
    [issue({ issue: "error", audioKept: true }), "Dictation failed, audio kept", "hold ⌃⇧D to try again", ATTENTION_MS],
    [issue({ retry: null }), "Didn't catch that", null, ATTENTION_MS],
  ] as const)("says %j as %s", (flash, title, detail, ms) => {
    expect(issueToast(flash)).toEqual({ title, detail });
    expect(flashDuration(flash)).toBe(ms);
  });
});
