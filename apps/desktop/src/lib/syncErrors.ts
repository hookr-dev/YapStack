// Sync failures arrive as the text Rust, the Relay or the system produced. Rust mostly writes
// for people already, often with what to do next, so its text is shown as it is. Only text with
// a technical shape gets a plain reason instead, with the original behind "Details".

/** What a failure calls for:
 *  - `expired`: the sign-in is over and can't be renewed; only signing in again helps.
 *  - `auth`: the Relay turned the sign-in down, which a renewal may still fix.
 *  - `sign-in`: the text says that signing in again is the way on.
 *  - `unreachable`: no answer, and nothing more is known.
 *  - `other`: everything else. */
export type SyncErrorKind = "expired" | "auth" | "sign-in" | "unreachable" | "other";

export interface SyncErrorInfo {
  kind: SyncErrorKind;
  reason: string;
  /** The original text, when `reason` replaced it. */
  details: string | null;
}

const REFUSED_SIGN_IN = "Your Relay didn't accept this device's sign-in.";
const SOMETHING_ELSE = "Something else answered at that address.";

/** First match wins. */
type Rule = [RegExp, string];

/** A request that got no answer, as the HTTP stack reports it. */
const NO_ANSWER = /^(relay unreachable: |((transport|http) error: )?error sending request)/;
const NO_ANSWER_REASONS: Rule[] = [
  [/timed out|os error (60|110|10060)\b/i, "Your Relay didn't answer in time."],
  [/dns error|failed to lookup address|No such host/i, "Your Relay's address couldn't be found."],
  [/connection refused|actively refused|os error (61|111|10061)\b/i, "Nothing answered at your Relay's address."],
  [/certificate|\btls\b|handshake|record overflow/i, "A secure connection to your Relay couldn't be made."],
];

/** Operating system, database, decoding and cryptography errors. */
const TECHNICAL: Rule[] = [
  [/database( table)? is locked/, "Your library is busy. Try again in a moment."],
  [/disk is full|no space left|os error (28|112)\b/i, "This computer's disk is full."],
  [/^sqlite error: |database disk image is malformed|file is not a database/, "Your library couldn't be read or changed."],
  [/^Cred\w+ failed \(win32 error/, "This computer couldn't read or save its sign-in."],
  [/\(os error \d+\)/, "This computer couldn't read or save a file."],
  [/^recovery code: /, "That isn't a valid recovery code."],
  [/error decoding response body|: invalid base64$|malformed roster JSON/, "Your Relay's answer couldn't be read."],
  [/^crypto error: |^AEAD /, "Encrypted data couldn't be opened."],
];

/** The relay's own refusals, by the message in its JSON body. */
const RELAY_MESSAGES: Rule[] = [
  [/email already registered/, "An account with this email already exists."],
  [/already enrolled under a different account/, "This device already belongs to another account on this Relay."],
];

function fromStatus(code: number, body: string): [string, SyncErrorKind?] {
  for (const [pattern, reason] of RELAY_MESSAGES) {
    if (pattern.test(body)) return [reason];
  }
  if (code === 401) return [REFUSED_SIGN_IN, "auth"];
  if (code === 403) return ["Your Relay doesn't allow this device to do that."];
  if (code === 404) return ["Your Relay doesn't know this request. It may need an update."];
  if (code === 409) return ["Another device made a change at the same time. Try again."];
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
  const replaced = (reason: string, kind: SyncErrorKind = "other"): SyncErrorInfo => ({
    kind,
    reason,
    details: text,
  });
  const find = (rules: Rule[]) => rules.find(([pattern]) => pattern.test(text))?.[1];

  // The address check got an answer, but not a Relay's.
  const answered = text.match(/^(?:HTTP (\d{3})\b.*|2xx) from /);
  if (answered && !(Number(answered[1]) >= 500)) return replaced(SOMETHING_ELSE);

  const status = text.match(/^relay error (\d{3})\b|^HTTP (\d{3})\b|HTTP status \w+ error \((\d{3})\b/);
  if (status) return replaced(...fromStatus(Number(status[1] ?? status[2] ?? status[3]), text));
  if (/^relay rejected the (access|refresh) token/.test(text)) return replaced(REFUSED_SIGN_IN, "auth");

  if (NO_ANSWER.test(text)) {
    const reason = find(NO_ANSWER_REASONS);
    return reason ? replaced(reason) : replaced("Your Relay couldn't be reached.", "unreachable");
  }

  // A sentence, even one that quotes a technical error: it may end with what to do.
  const technical = text.endsWith(".") ? undefined : find(TECHNICAL);
  if (technical) return replaced(technical);

  const expired = /^Your (sign-in|session) expired\b|^no refresh token on this session/.test(text);
  const signIn = /(^|\. )Sign in again( first| to go on)?\.$|( from a backup,| and the Relay, then) sign in again\.$/.test(text);
  return { kind: expired ? "expired" : signIn ? "sign-in" : "other", reason: text || "Something went wrong.", details: null };
}
