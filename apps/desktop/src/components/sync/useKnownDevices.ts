import { useState } from "react";
import type { DeviceRosterEntry, SyncStatus } from "@/lib/sync";

/// The account's devices as the Relay last listed them.
export interface KnownDevices {
  /// Empty until the Relay has listed them once, which then says nothing about
  /// who is on the account.
  roster: DeviceRosterEntry[];
  /// This device was removed from the account.
  removed: boolean;
  /// This device asked to join, and another device declined it.
  declined: boolean;
}

const UNKNOWN: KnownDevices = { roster: [], removed: false, declined: false };

/// A status taken while the Relay can't be read carries an empty list. Reading
/// that as "no devices" would drop every row, close a dialog open on one of
/// them, and forget that this device still waits for approval.
export function useKnownDevices(status: SyncStatus | null): KnownDevices {
  const account = status ? `${status.serverUrl} ${status.email}` : null;
  const [last, setLast] = useState<{ account: string | null; status: SyncStatus | null }>({
    account: null,
    status: null,
  });
  const listed =
    status != null && (status.roster.length > 0 || !!status.removed || !!status.declined);
  if (listed && last.status !== status) setLast({ account, status });
  const source = listed ? status : last.account === account ? last.status : null;
  return source
    ? { roster: source.roster, removed: !!source.removed, declined: !!source.declined }
    : UNKNOWN;
}
