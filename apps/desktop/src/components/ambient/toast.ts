import type { AmbientFlash, DeliveryFlash, DictationIssueFlash } from "@/lib/events";

/** How long an event borrows the surface. */
export const FLASH_MS = 2500;
/** How long an event that needs the user stays up. */
export const ATTENTION_MS = 6000;
/** The least a paused flash keeps once the pointer leaves, so it never
 *  vanishes the moment the user looks away from it. */
export const RESUME_MIN_MS = 1200;

/** Whether a flash asks the user to do something. */
export function needsAttention(flash: AmbientFlash): boolean {
  if (flash.kind === "dictation-issue") return flash.issue !== "no-input";
  return flash.kind === "delivered" && flash.reason !== null;
}

export function flashDuration(flash: AmbientFlash): number {
  return needsAttention(flash) ? ATTENTION_MS : FLASH_MS;
}

/** What a delivery toast says: a title on the leading wing, and a detail on
 *  the trailing one. `attention`: the AI rewrite failed, so the detail is
 *  the reason and the trailing wing also offers Open provider. */
export interface DeliveryToast {
  title: string;
  detail: string | null;
  attention: boolean;
}

const DONE = { pasted: "Pasted", copied: "Copied", "note-created": "Saved as a note" } as const;
const AS_SPOKEN = {
  pasted: "Pasted as spoken",
  copied: "Copied as spoken",
  "note-created": "Saved as spoken",
} as const;

export function deliveryToast(flash: DeliveryFlash, pasteKeys: string): DeliveryToast {
  const { delivery, reason } = flash;
  if (reason !== null) return { title: AS_SPOKEN[delivery], detail: reason, attention: true };
  return {
    title: DONE[delivery],
    detail: delivery === "copied" ? `${pasteKeys} to paste` : null,
    attention: false,
  };
}

/**
 * A flash's remaining time, which stops while the pointer rests on it.
 * `since` is when it last started running, null while paused.
 */
export interface Countdown {
  left: number;
  since: number | null;
}

export function startCountdown(ms: number, now: number): Countdown {
  return { left: ms, since: now };
}

export function pauseCountdown(c: Countdown, now: number): Countdown {
  if (c.since === null) return c;
  return { left: Math.max(0, c.left - (now - c.since)), since: null };
}

/** Runs a paused countdown again, with at least {@link RESUME_MIN_MS} left. */
export function resumeCountdown(c: Countdown, now: number): Countdown {
  if (c.since !== null) return c;
  return { left: Math.max(c.left, RESUME_MIN_MS), since: now };
}

/** What a dictation issue toast says: a title on the leading wing and the
 *  way to try again on the trailing one. No sound from the mic comes while
 *  the dictation still records, so it has nothing to retry. */
export interface IssueToast {
  title: string;
  detail: string | null;
}

/** Said by the notch and the pill. */
export const FAILED_AUDIO_KEPT = "Dictation failed, audio kept";

const ISSUE_TITLES = {
  "no-input": "No sound from the mic",
  "no-speech": "Didn't catch that",
  error: "Dictation failed",
} as const;

export function issueToast({ issue, retry, reason, audioKept }: DictationIssueFlash): IssueToast {
  return {
    title: audioKept ? FAILED_AUDIO_KEPT : ISSUE_TITLES[issue],
    // One wing holds one detail: an AI failure's reason outranks the hint.
    detail: reason ?? (retry ? `${retry.hold ? "hold" : "press"} ${retry.keys} to try again` : null),
  };
}
