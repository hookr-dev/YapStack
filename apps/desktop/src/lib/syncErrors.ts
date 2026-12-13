// Sync failures arrive as the text Rust or the Relay produced. The page says what happened in
// plain words, and keeps that text behind "Details" for support.

/** What a failure calls for:
 *  - `expired`: the sign-in is over and can't be renewed; only signing in again helps.
 *  - `auth`: the Relay turned the sign-in down, which a renewal may still fix.
 *  - `unreachable`: no answer, and nothing more is known.
 *  - `other`: everything else. */
export type SyncErrorKind = "expired" | "auth" | "unreachable" | "other";

export interface SyncErrorInfo {
  kind: SyncErrorKind;
  /** One or two plain sentences. */
  reason: string;
  /** The original text, when `reason` isn't the whole of it. */
  details: string | null;
}

/** Sentences Rust already writes for people. */
const WRITTEN_FOR_PEOPLE = [
  "This device is still waiting for approval from one of your other devices.",
  "This device was removed from the account on another device. Sign out, then sign in again to request approval.",
  "You can't remove the device you're using. Sign out instead.",
  "Incorrect password.",
  "The current password is incorrect.",
  "The 15-minute window after a recovery sign-in has passed. Sign in with your recovery code again to set a new password, or enter your current password.",
  "This device isn't approved yet. Approve it from another device, then change the password from Settings → Sync.",
  "Another device changed the device list while this one was recovering. Enter the recovery code again to retry.",
];

const RETRY_RACE = "Another device made a change at the same time. Try again.";
const REFUSED_SIGN_IN = "Your Relay didn't accept this device's sign-in.";

const SOMETHING_ELSE = "Something else answered at that address.";

type Rule = [RegExp, string | ((m: RegExpMatchArray) => string), SyncErrorKind?];

/** First match wins. Wording on the left is Rust's (`sync.rs`, `yapstack-sync`), the HTTP
 *  stack's or the operating system's. */
const RULES: Rule[] = [
  [/^Your (sign-in|session) expired\b|^no refresh token on this session/, "Your sign-in expired.", "expired"],
  [/relay rejected the (access|refresh) token/, REFUSED_SIGN_IN, "auth"],

  [/operation timed out|os error (60|110|10060)\b/i, "Your Relay didn't answer in time."],
  [/dns error|failed to lookup address|No such host/i, "Your Relay's address couldn't be found."],
  [/connection refused|actively refused|os error (61|111|10061)\b/i, "Nothing answered at your Relay's address."],
  [/certificate|\btls\b|handshake|record overflow/i, "A secure connection to your Relay couldn't be made."],

  [/possible tamper|signature verification FAILED|rollback rejected/i, "The device list your Relay sent doesn't match what this device last saw. It may have been tampered with."],
  [/different encryption salt/, "Your Relay's answer changed partway through signing in. It may have been tampered with."],
  [/roster upload kept losing/, RETRY_RACE],
  [/^No (pending )?device with that fingerprint/, "It's no longer on your account's device list."],
  [/^The relay doesn't list this device/, "Your Relay doesn't list this device. Sign out, then sign in again."],
  [/^This relay didn't issue a sign-in challenge|needs an update before changes/, "Your Relay needs an update first."],
  [/^recovery code:/, "That isn't a valid recovery code."],
  [/^(Sign in (first|before)|not signed in|Call login_begin first|This session has no cached salt)/, "Sign in again first."],

  [/^A queued change \(#\d+, ~(\d+) MiB|^outbox entry client_seq/, (m) => `One change${m[1] ? ` (${m[1]} MB)` : ""} is too large to sync and was held back.`],
  [/^(\d+) change\(s\) from another device couldn't be applied/, (m) => `${m[1] === "1" ? "A change" : `${m[1]} changes`} from another device couldn't be applied and ${m[1] === "1" ? "is" : "are"} kept here. The data may be damaged.`],

  [/database( table)? is locked/, "Your library is busy. Try again in a moment."],
  [/disk is full|no space left|os error (28|112)\b/i, "This computer's disk is full."],

  [/^(relay unreachable: |transport error: |http error: )?error sending request/, "Your Relay couldn't be reached.", "unreachable"],
  [/is not a YapStack relay/, SOMETHING_ELSE],
];

/** The relay's own refusals, by the message in its JSON body. */
const RELAY_MESSAGES: Rule[] = [
  [/email already registered/, "An account with this email already exists."],
  [/already enrolled under a different account/, "This device already belongs to another account on this Relay."],
];

function fromStatus(code: number, body: string): [string, SyncErrorKind?] {
  for (const [pattern, reason] of RELAY_MESSAGES) {
    if (pattern.test(body)) return [reason as string];
  }
  if (code === 401) return [REFUSED_SIGN_IN, "auth"];
  if (code === 403) return ["Your Relay doesn't allow this device to do that."];
  if (code === 404) return ["Your Relay doesn't know this request. It may need an update."];
  if (code === 409) return [RETRY_RACE];
  if (code === 413) return ["That was too large for your Relay."];
  if (code === 426) return ["This version of YapStack is too old for your account."];
  if (code === 429) {
    return [
      body.includes("quota_exceeded")
        ? "Your account reached its limit on this Relay."
        : "Your Relay got too many requests. Wait a few minutes.",
    ];
  }
  if (code >= 500) return ["Your Relay isn't working right now."];
  return ["Your Relay refused the request."];
}

export function describeSyncError(raw: string): SyncErrorInfo {
  const text = raw.trim();
  if (WRITTEN_FOR_PEOPLE.includes(text)) return { kind: "other", reason: text, details: null };

  // The address check got an answer, but not a Relay's.
  const answered = text.match(/^HTTP (\d{3})\b.* from /);
  if (answered && Number(answered[1]) < 500) {
    return { kind: "other", reason: SOMETHING_ELSE, details: text };
  }
  const status = text.match(/^relay error (\d{3})\b|^HTTP (\d{3})\b|HTTP status \w+ error \((\d{3})\b/);
  if (status) {
    const code = Number(status[1] ?? status[2] ?? status[3]);
    const [reason, kind = "other"] = fromStatus(code, text);
    return { kind, reason, details: text };
  }
  for (const [pattern, reason, kind = "other"] of RULES) {
    const m = text.match(pattern);
    if (!m) continue;
    return {
      kind,
      reason: typeof reason === "string" ? reason : reason(m),
      details: kind === "expired" ? null : text,
    };
  }
  return { kind: "other", reason: "Something went wrong.", details: text || null };
}
