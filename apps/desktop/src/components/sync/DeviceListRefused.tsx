import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { syncCommands, type RefusedDeviceList, type ServedDeviceMark } from "@/lib/sync";

/** True for the errors a sign-in gives when the server's signed device list is older than,
 *  or different from, the one this device last checked, or brings back a removed device
 *  (`saved_list.rs`). */
function isDeviceListRefused(error: string | null): boolean {
  return (
    !!error &&
    /^The device list on your sync server ((is older than|doesn't match) the one this device last checked|brings back a device that was removed from this account)\./.test(
      error,
    )
  );
}

const MARK: Record<ServedDeviceMark, string | null> = {
  known: null,
  new: "not on this device's list",
  removed: "was removed",
};

/** Shown under such an error. A server restored from a backup gives the same result, so the
 *  person who knows that can take the list the server has now, after seeing what it changes. */
export function DeviceListRefused({
  error,
  busy,
  onAccept,
}: {
  error: string | null;
  busy: boolean;
  onAccept: (bringBackRemoved: boolean) => void;
}) {
  const refused = isDeviceListRefused(error);
  const [served, setServed] = useState<RefusedDeviceList | null>(null);
  const [bringBack, setBringBack] = useState(false);
  useEffect(() => {
    setBringBack(false);
    if (!refused) return setServed(null);
    let live = true;
    syncCommands
      .refusedDeviceList()
      .then((list) => live && setServed(list))
      .catch(() => live && setServed(null));
    return () => {
      live = false;
    };
  }, [refused, error]);
  if (!refused) return null;
  return (
    <div className="space-y-2 text-[11px] text-muted-foreground">
      <p>
        This can happen after the server is restored from a backup. If it wasn't, stop and
        ask whoever runs it.
      </p>
      {served && (
        <div className="space-y-1">
          <p>Devices on the server's list:</p>
          <ul className="space-y-0.5">
            {served.devices.map((d) => (
              <li key={d.fingerprint} className="text-foreground">
                {d.name}
                {MARK[d.mark] && (
                  <span
                    className={d.mark === "removed" ? "text-destructive" : "text-muted-foreground"}
                  >
                    {" "}
                    ({MARK[d.mark]})
                  </span>
                )}
              </li>
            ))}
          </ul>
          {served.missing.length > 0 && (
            <p>Not on it any more: {served.missing.join(", ")}</p>
          )}
          {!served.savedMembersKnown && (
            <p>This device didn't keep the names on its own list, so nothing is marked.</p>
          )}
        </div>
      )}
      {served?.bringsBackRemoved && (
        <label className="flex items-start gap-2 text-destructive">
          <input
            type="checkbox"
            checked={bringBack}
            onChange={(e) => setBringBack(e.target.checked)}
            className="mt-0.5"
          />
          This list brings back a device that was removed from your account. It will be able to
          sync again.
        </label>
      )}
      <Button
        size="sm"
        variant="outline"
        disabled={busy || !served || (served.bringsBackRemoved && !bringBack)}
        onClick={() => onAccept(bringBack)}
      >
        It was restored. Use this list
      </Button>
    </div>
  );
}
