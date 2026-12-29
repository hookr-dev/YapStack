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
  /** The code that waits was saved and sent from here, and no clear answer came yet, so trying
   *  again settles it. The status says the same of a code that was left before it was saved, if an
   *  earlier one is unconfirmed. */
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
  /** A code that was sent may be the one that works, so the person keeps them all. */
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
  /** While the dialog is open it says where the code stands, so the page doesn't ask. */
  hold: (open: boolean) => void;
}

/** Where the account's recovery code stands, asked when the page opens, when `connection`
 *  changes, when a switch settles, when the window comes back and after the dialog. While
 *  the Relay couldn't be reached, also each time `lastSync` says that sync got through. `account`
 *  is null while this device can't replace the code. */
export function useRecoveryCode(
  account: string | null,
  connection: string,
  lastSync: string | null,
): RecoveryCodeState {
  const [status, setStatus] = useState<RecoveryCodeStatusDto | null>(null);
  const [rejection, setRejection] = useState<RecoveryCodeStop | null>(null);
  const memory = useSyncExternalStore(
    subscribe,
    () => (account && remembered.get(account)) || NOTHING,
  );
  const held = useRef(false);
  const asked = useRef(0);
  const inFlight = useRef(0);

  const refresh = useCallback(async () => {
    if (!account || held.current) return;
    const ask = ++asked.current;
    const stale = () => ask !== asked.current;
    inFlight.current++;
    try {
      const next = await syncCommands.recoveryCodeStatus();
      if (stale()) return;
      if (next && !(next.waiting && next.lastCode === "unconfirmed")) {
        remember(account, { sent: false });
      }
      if (next?.notice) remember(account, { untold: null });
      setStatus(next);
      setRejection(null);
    } catch (e) {
      if (!stale()) setRejection(asStop(e));
    } finally {
      inFlight.current--;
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

  // A short outage can pass without `connection` ever changing.
  const stop = rejection ?? status?.problem ?? null;
  const unreachable = stop?.reason === "unreachable";
  const seenSync = useRef(lastSync);
  useEffect(() => {
    if (lastSync === seenSync.current) return;
    seenSync.current = lastSync;
    if (unreachable && inFlight.current === 0) void refresh();
  }, [lastSync, unreachable, refresh]);

  const hold = useCallback((open: boolean) => {
    held.current = open;
    asked.current++;
  }, []);

  const notice = status?.notice;
  const dismiss = async () => {
    // A code whose screen is gone and that was never sent. Other notices don't speak of it, so it
    // gets its own after them.
    if (
      status?.waiting &&
      status.lastCode === "neverSent" &&
      (!notice || notice.kind === "earlierCodeActive")
    ) {
      await syncCommands.cancelRecoveryCode();
    }
    if (notice) await syncCommands.dismissRecoveryCodeNotice(notice.version);
    if (account) remember(account, { untold: null });
    await refresh();
  };

  return {
    ...memory,
    unsettled: memory.sent || status?.lastCode === "unconfirmed",
    status,
    stop,
    refresh,
    // Only the dialog calls these, and it isn't there without an account.
    makeCode: (password) => makeCode(account!, password),
    switchCodes: () => switchCodes(account!),
    told: () => account && remember(account, { untold: null }),
    dismiss,
    hold,
  };
}
