import { Button } from "@/components/ui/button";

/** True for the errors a sign-in gives when the server's signed device list is older than,
 *  or different from, the one this device last checked (`saved_list.rs`). */
function isDeviceListRefused(error: string | null): boolean {
  return (
    !!error &&
    /^The device list on your sync server (is older than|doesn't match) the one this device last checked\./.test(
      error,
    )
  );
}

/** Shown under such an error. A server restored from a backup gives the same result, so the
 *  person who knows that can take the list the server has now. */
export function DeviceListRefused({
  error,
  busy,
  onAccept,
}: {
  error: string | null;
  busy: boolean;
  onAccept: () => void;
}) {
  if (!isDeviceListRefused(error)) return null;
  return (
    <div className="space-y-2 text-[11px] text-muted-foreground">
      <p>
        This can happen after the server is restored from a backup. If it wasn't, stop and
        ask whoever runs it.
      </p>
      <Button size="sm" variant="outline" disabled={busy} onClick={onAccept}>
        It was restored. Use this list
      </Button>
    </div>
  );
}
