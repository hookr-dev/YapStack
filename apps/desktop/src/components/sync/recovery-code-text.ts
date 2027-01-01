import type { RecoveryCodeStop } from "@/lib/types";

/** Why something didn't happen, as a sentence with what to do. A `failed` message goes on to
 *  `describeSyncError`, which keeps technical text behind "Details". */
export function stopText(why: RecoveryCodeStop): string {
  switch (why.reason) {
    case "signedOut":
      return "Your sign-in expired. Sign in again to replace the code.";
    case "notApproved":
      return "Only a device that's approved on your account can do this.";
    case "relayNeedsUpdate":
      return "Your Relay needs an update first.";
    case "unreachable":
      return "Your Relay couldn't be reached.";
    case "tooManyTries":
      return "Your Relay got too many requests. Wait a few minutes.";
    case "keyMismatch":
      return "This device can't make a code that works for your account. Use another of your devices.";
    case "keyChanged":
      return "Your encryption key was changed on another device. Make a new code.";
    case "passwordNeeded":
      return "Touch ID can't be used right now. Enter your account password.";
    case "checkNotPassed":
      return "The check didn't pass. Try again, or use your account password.";
    case "wrongPassword":
      return "That isn't your account password. Try again.";
    case "noCode":
      return "It was cleared before you switched.";
    case "failed":
      return why.message;
  }
}

/** The last group of a code, which the person types from their own copy. */
export const lastGroup = (code: string) => code.slice(-4);

export function shortDate(iso: string): string | null {
  const at = new Date(iso);
  return Number.isNaN(at.getTime())
    ? null
    : at.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
}
