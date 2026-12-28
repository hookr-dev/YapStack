import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { syncCommands } from "@/lib/sync";
import type { RecoveryCodeOutcome, RecoveryCodeStatusDto, RecoveryCodeStop } from "@/lib/types";
import { errorText } from "./sync-page";

/** What the commands can't say themselves, for as long as the app runs. Never the code. */
interface Remembered {
  /** The switch was sent and no clear answer came yet, so either code may be the one that
   *  works. */
  unsettled: boolean;
  /** What became of a code whose screen went away before it could say so. */
  untold: Untold | null;
}
type Untold = Exclude<RecoveryCodeOutcome, { outcome: "unknown" }>;

// Kept outside the page, which can be left and opened again while the Relay is still answering.
const NOTHING: Remembered = { unsettled: false, untold: null };
const remembered = new Map<string, Remembered>();
const listeners = new Set<() => void>();
const switching = new Map<string, Promise<RecoveryCodeOutcome>>();

function remember(account: string, change: Partial<Remembered>) {
  remembered.set(account, { ...(remembered.get(account) ?? NOTHING), ...change });
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

const NEVER_SWITCHED: Untold = { outcome: "notActive", why: { reason: "noCode" }, canRetry: false };

/** Send the switch, or join the one that's under way. */
function switchCodes(account: string): Promise<RecoveryCodeOutcome> {
  const underWay = switching.get(account);
  if (underWay) return underWay;
  // Sent before without an answer: only a clear answer says which code works.
  const unanswered = !!remembered.get(account)?.unsettled;
  remember(account, { unsettled: true, untold: null });
  const run = syncCommands
    .activateRecoveryCode()
    .catch((e): RecoveryCodeOutcome => ({ outcome: "unknown", why: asStop(e) }))
    .then((answer) => {
      const result: RecoveryCodeOutcome =
        answer.outcome === "notActive" && unanswered
          ? { outcome: "unknown", why: answer.why }
          : answer;
      switching.delete(account);
      remember(
        account,
        result.outcome === "unknown" ? { unsettled: true } : { unsettled: false, untold: result },
      );
      return result;
    });
  switching.set(account, run);
  return run;
}

/** For tests, which share one module. */
export function forgetRemembered() {
  remembered.clear();
  switching.clear();
}

export function asStop(e: unknown): RecoveryCodeStop {
  return typeof e === "object" && e !== null && "reason" in e
    ? (e as RecoveryCodeStop)
    : { reason: "failed", message: errorText(e) };
}

export interface RecoveryCodeState extends Remembered {
  /** Null until the Relay has answered once. */
  status: RecoveryCodeStatusDto | null;
  /** Why the last ask got no status. */
  stop: RecoveryCodeStop | null;
  refresh: () => Promise<void>;
  switchCodes: () => Promise<RecoveryCodeOutcome>;
  /** The dialog showed what became of the code. */
  told: () => void;
  dismiss: () => Promise<void>;
  /** The dialog owns the waiting code while it's open, so nothing here may touch it. */
  hold: (open: boolean) => void;
}

/** Where the account's recovery code stands, asked when the page opens, when `connection`
 *  changes, when a switch settles, when the window comes back and after the dialog. `account` is null while this
 *  device can't replace the code. */
export function useRecoveryCode(account: string | null, connection: string): RecoveryCodeState {
  const [status, setStatus] = useState<RecoveryCodeStatusDto | null>(null);
  const [stop, setStop] = useState<RecoveryCodeStop | null>(null);
  const memory = useSyncExternalStore(
    subscribe,
    () => (account && remembered.get(account)) || NOTHING,
  );
  const held = useRef(false);
  const asked = useRef(0);

  const refresh = useCallback(async () => {
    if (!account || held.current) return;
    const ask = ++asked.current;
    const stale = () => ask !== asked.current;
    try {
      let next = await syncCommands.recoveryCodeStatus();
      if (stale()) return;
      if (next?.waiting && !remembered.get(account)?.unsettled) {
        // Its screen is gone and the code with it. Dropping it leaves a notice if it was sent.
        await syncCommands.cancelRecoveryCode();
        remember(account, { untold: NEVER_SWITCHED });
        next = await syncCommands.recoveryCodeStatus();
        if (stale()) return;
      }
      // While a switch is under way, its own answer says what became of the code.
      if (next && !next.waiting && !switching.has(account)) remember(account, { unsettled: false });
      if (next?.notice) remember(account, { untold: null });
      setStatus(next);
      setStop(null);
    } catch (e) {
      if (!stale()) setStop(asStop(e));
    }
  }, [account]);

  useEffect(() => {
    setStatus(null);
    setStop(null);
  }, [account]);

  useEffect(() => {
    const asks = asked;
    void refresh();
    const onFocus = () => void refresh();
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
      asks.current++;
    };
  }, [refresh, connection, memory.unsettled]);

  const hold = useCallback((open: boolean) => {
    held.current = open;
    asked.current++;
  }, []);

  const notice = status?.notice;
  const dismiss = async () => {
    if (notice) await syncCommands.dismissRecoveryCodeNotice(notice.version);
    if (account) remember(account, { untold: null });
    await refresh();
  };

  return {
    ...memory,
    status,
    stop,
    refresh,
    // Only the dialog calls it, which isn't there without an account.
    switchCodes: () => switchCodes(account!),
    told: () => account && remember(account, { untold: null }),
    dismiss,
    hold,
  };
}
