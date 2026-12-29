import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { syncCommands } from "@/lib/sync";
import type {
  NewRecoveryCodeDto,
  RecoveryCodeOutcome,
  RecoveryCodeStatusDto,
  RecoveryCodeStop,
} from "@/lib/types";
import { errorText } from "./sync-page";

/** What the commands can't say themselves, for as long as the app runs. Never the code. */
interface Remembered {
  /** The code that waits was saved and sent from here, and no clear answer came yet. Trying again
   *  settles it. */
  sent: boolean;
  /** What became of a code whose screen went away before it could say so. The app takes a clear
   *  answer as told. */
  untold: Untold | null;
}
type Untold = Exclude<RecoveryCodeOutcome, { outcome: "unknown" }>;

// Kept outside the page, which can be left and opened again while the Relay is still answering.
const NOTHING: Remembered = { sent: false, untold: null };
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

/** Send the switch, or join the one that's under way. */
function switchCodes(account: string): Promise<RecoveryCodeOutcome> {
  const underWay = switching.get(account);
  if (underWay) return underWay;
  remember(account, { sent: true, untold: null });
  const run = syncCommands
    .activateRecoveryCode()
    .catch((e): RecoveryCodeOutcome => ({ outcome: "unknown", why: asStop(e) }))
    .then((result) => {
      switching.delete(account);
      if (result.outcome !== "unknown") remember(account, { sent: false, untold: result });
      return result;
    });
  switching.set(account, run);
  return run;
}

async function makeCode(account: string, password: string | null) {
  const made = await syncCommands.makeRecoveryCode(password);
  // This code waits now, and it wasn't sent.
  remember(account, { sent: false });
  return made;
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
  /** Nothing proves which code works, so the person keeps them all. */
  unsettled: boolean;
  /** Null until the app has answered once. */
  status: RecoveryCodeStatusDto | null;
  /** Why the last ask couldn't say where the code stands. */
  stop: RecoveryCodeStop | null;
  refresh: () => Promise<void>;
  makeCode: (password: string | null) => Promise<NewRecoveryCodeDto>;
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
  const [rejection, setRejection] = useState<RecoveryCodeStop | null>(null);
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
      // While a switch is under way, its own answer says what became of the code.
      if (next && !switching.has(account)) {
        if (!next.waiting || next.lastCode !== "unconfirmed") {
          remember(account, { sent: false });
        } else if (!remembered.get(account)?.sent) {
          // The page can't tell whether this one was saved or sent, so trying again could switch
          // to a code nobody has. The app keeps the record of any that was sent.
          await syncCommands.cancelRecoveryCode();
          next = await syncCommands.recoveryCodeStatus();
          if (stale()) return;
        }
      }
      if (next?.notice) remember(account, { untold: null });
      setStatus(next);
      setRejection(null);
    } catch (e) {
      if (!stale()) setRejection(asStop(e));
    }
  }, [account]);

  useEffect(() => {
    setStatus(null);
    setRejection(null);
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
  }, [refresh, connection, memory.sent]);

  const hold = useCallback((open: boolean) => {
    held.current = open;
    asked.current++;
  }, []);

  const notice = status?.notice;
  const dismiss = async () => {
    if (notice) await syncCommands.dismissRecoveryCodeNotice(notice.version);
    // Its screen is gone and it was never sent.
    else if (status?.waiting && status.lastCode === "neverSent") {
      await syncCommands.cancelRecoveryCode();
    }
    if (account) remember(account, { untold: null });
    await refresh();
  };

  return {
    ...memory,
    unsettled: memory.sent || status?.lastCode === "unconfirmed",
    status,
    stop: rejection ?? status?.problem ?? null,
    refresh,
    // Only the dialog calls these, and it isn't there without an account.
    makeCode: (password) => makeCode(account!, password),
    switchCodes: () => switchCodes(account!),
    told: () => account && remember(account, { untold: null }),
    dismiss,
    hold,
  };
}
