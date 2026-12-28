import { useCallback, useEffect, useRef, useState } from "react";
import { syncCommands } from "@/lib/sync";
import type { RecoveryCodeStatusDto, RecoveryCodeStop } from "@/lib/types";
import { errorText } from "./sync-page";

/** What the commands can't say themselves, for as long as the app runs. Never the code. */
interface Remembered {
  /** The switch was sent and not confirmed, so either code may be the one that works. */
  unsettled: boolean;
  /** A code was shown, and its screen went away before the person switched to it. */
  abandoned: boolean;
}
const remembered = new Map<string, Remembered>();
const NOTHING: Remembered = { unsettled: false, abandoned: false };

/** For tests, which share one module. */
export function forgetRemembered() {
  remembered.clear();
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
  setUnsettled: (unsettled: boolean) => void;
  dismiss: () => Promise<void>;
  /** The dialog owns the waiting code while it's open, so nothing here may touch it. */
  hold: (open: boolean) => void;
}

/** Where the account's recovery code stands, asked when the page opens, when `connection`
 *  changes, when the window comes back and after the dialog. `account` is null while this
 *  device can't replace the code. */
export function useRecoveryCode(account: string | null, connection: string): RecoveryCodeState {
  const [status, setStatus] = useState<RecoveryCodeStatusDto | null>(null);
  const [stop, setStop] = useState<RecoveryCodeStop | null>(null);
  const [memory, setMemory] = useState<Remembered>(NOTHING);
  const held = useRef(false);
  const asked = useRef(0);

  const remember = useCallback(
    (change: Partial<Remembered>) => {
      if (!account) return;
      const next = { ...(remembered.get(account) ?? NOTHING), ...change };
      remembered.set(account, next);
      setMemory(next);
    },
    [account],
  );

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
        remember({ abandoned: true });
        next = await syncCommands.recoveryCodeStatus();
        if (stale()) return;
      }
      if (next && !next.waiting) remember({ unsettled: false });
      if (next?.notice) remember({ abandoned: false });
      setStatus(next);
      setStop(null);
    } catch (e) {
      if (!stale()) setStop(asStop(e));
    }
  }, [account, remember]);

  useEffect(() => {
    setStatus(null);
    setStop(null);
    setMemory((account && remembered.get(account)) || NOTHING);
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
  }, [refresh, connection]);

  const hold = useCallback((open: boolean) => {
    held.current = open;
    asked.current++;
  }, []);

  const setUnsettled = useCallback(
    (unsettled: boolean) => remember({ unsettled, abandoned: false }),
    [remember],
  );

  const notice = status?.notice;
  const dismiss = async () => {
    if (notice) await syncCommands.dismissRecoveryCodeNotice(notice.version);
    remember({ abandoned: false });
    await refresh();
  };

  return { ...memory, status, stop, refresh, setUnsettled, dismiss, hold };
}
