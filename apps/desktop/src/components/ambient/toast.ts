import type { AmbientFlash, DeliveryAction, DeliveryFlash, DictationIssueFlash } from "@/lib/events";

/** How long an event borrows the surface. */
export const FLASH_MS = 2500;
/** How long an event that needs the user stays up. */
export const ATTENTION_MS = 5000;
/** The least a paused flash keeps once the pointer leaves, so it never
 *  vanishes the moment the user looks away from it. */
export const RESUME_MIN_MS = 1200;

/** Whether a flash asks the user to do something. */
export function needsAttention(flash: AmbientFlash): boolean {
  if (flash.kind === "dictation-issue") return flash.issue !== "no-input";
  return flash.kind === "delivered" && (flash.aiFailed || flash.pasteBlocked);
}

export function flashDuration(flash: AmbientFlash): number {
  return needsAttention(flash) ? ATTENTION_MS : FLASH_MS;
}

/** What a delivery toast says: a title on the leading wing, and a detail
 *  or up to two fixes on the trailing one. A notch's wings are as wide as
 *  the wider of the two, so each stays short. */
export interface DeliveryToast {
  title: string;
  detail: string | null;
  actions: { action: DeliveryAction; label: string }[];
  attention: boolean;
}

const DONE = { pasted: "Pasted", copied: "Copied", "note-created": "Saved as a note" } as const;
const AS_SPOKEN = {
  pasted: "Pasted as spoken",
  copied: "Copied as spoken",
  "note-created": "Saved as spoken",
} as const;

export function deliveryToast(flash: DeliveryFlash, pasteKeys: string): DeliveryToast {
  const { delivery, aiFailed, pasteBlocked } = flash;
  const actions: DeliveryToast["actions"] = [];
  if (pasteBlocked) actions.push({ action: "paste-permission", label: "Allow paste" });
  if (aiFailed) actions.push({ action: "ai-settings", label: "AI settings" });
  // A wing holds a title or a fix, not both: the title says what happened
  // and the fix's label what to do, so a detail shows only without a fix.
  const detail = actions.length === 0 && delivery === "copied" ? `${pasteKeys} to paste` : null;
  return {
    title: aiFailed ? AS_SPOKEN[delivery] : pasteBlocked ? "Copied, not pasted" : DONE[delivery],
    detail,
    actions,
    attention: aiFailed || pasteBlocked,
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

const ISSUE_TITLES = {
  "no-input": "No sound from the mic",
  "no-speech": "Didn't catch that",
  error: "Dictation failed",
} as const;

export function issueToast({ issue, retry }: DictationIssueFlash): IssueToast {
  return {
    title: ISSUE_TITLES[issue],
    detail: retry ? `${retry.hold ? "hold" : "press"} ${retry.keys} to try again` : null,
  };
}
