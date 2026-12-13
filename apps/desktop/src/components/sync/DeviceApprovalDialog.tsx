import { useRef, useState } from "react";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Loader2, ShieldAlert } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import {
  syncCommands,
  formatFingerprint,
  formatSecurityCode,
  type DeviceRosterEntry,
} from "@/lib/sync";
import { ActionError } from "./ConfirmAction";
import { errorText, focusSyncHeading } from "./sync-page";

/**
 * Device-authorization ceremony (CRYPTO_SPEC §7.5). An existing (already
 * trusted) device approves a pending new device: it bumps the roster counter,
 * re-asserts the live vault_key_epoch, re-signs, and uploads — re-anchoring the
 * new device to the current epoch. The human MUST compare the new device's
 * fingerprint out-of-band before approving (that check closes the first-boot
 * TOFU rollback). The dialog surfaces the fingerprint prominently and requires
 * an explicit out-of-band-verified acknowledgement.
 */
export function DeviceApprovalDialog({
  device,
  rosterFingerprint,
  vaultKeyEpoch,
}: {
  device: DeviceRosterEntry;
  /** Current signed-roster fingerprint + epoch (§7.5.4): the new device shows what IT
   *  received, and the human compares both codes before approving. */
  rosterFingerprint: string | null;
  vaultKeyEpoch: number | null;
}) {
  const setSyncStatus = useAppStore((s) => s.setSyncStatus);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [verified, setVerified] = useState(false);
  // Set before approving: the result takes this dialog off the page with the request.
  const approving = useRef(false);

  const handleApprove = async () => {
    approving.current = true;
    setBusy(true);
    setError(null);
    try {
      const status = await syncCommands.approveDevice(device.fingerprint);
      setSyncStatus(status);
      setOpen(false);
    } catch (e) {
      approving.current = false;
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (busy) return;
        setOpen(next);
        if (!next) {
          setVerified(false);
          setError(null);
        }
      }}
    >
      <DialogTrigger asChild>
        <Button size="compact" aria-label={`Review ${device.label ?? "new device"}`}>
          Review
        </Button>
      </DialogTrigger>
      <DialogContent
        className="sm:max-w-md"
        onCloseAutoFocus={(e) => {
          if (!approving.current) return;
          approving.current = false;
          e.preventDefault();
          focusSyncHeading();
        }}
      >
        <DialogHeader>
          <DialogTitle>Approve new device</DialogTitle>
          <DialogDescription className="text-pretty">
            Approve only if you're signing in on it right now. If you aren't, someone
            else may have your password: close this and change it.
          </DialogDescription>
        </DialogHeader>
        <div className="space-y-3 py-1">
          <div className="rounded-lg border bg-muted/50 p-3 text-center">
            <p className="mb-1 text-xs/4 break-words text-muted-foreground">
              {device.label ?? "New device"}
            </p>
            <p className="font-mono text-base tracking-wide">
              {formatFingerprint(device.fingerprint)}
            </p>
            {rosterFingerprint && (
              <p className="mt-1.5 text-2xs text-muted-foreground">
                {formatSecurityCode(rosterFingerprint, vaultKeyEpoch)}
              </p>
            )}
          </div>
          <Alert>
            <ShieldAlert aria-hidden />
            <AlertTitle>Check the codes on the new device</AlertTitle>
            <AlertDescription>
              If either code differs, don't approve: the Relay may be tampering with
              the device list.
            </AlertDescription>
          </Alert>
          <label className="flex items-start gap-2 text-xs">
            <input
              type="checkbox"
              checked={verified}
              onChange={(e) => setVerified(e.target.checked)}
              className="mt-0.5"
            />
            <span>
              I compared the codes on both devices and they match.
            </span>
          </label>
          <ActionError title="Couldn't approve it" reason={error} />
        </div>
        <DialogFooter>
          <DialogClose asChild>
            <Button variant="outline" disabled={busy}>
              Cancel
            </Button>
          </DialogClose>
          <Button disabled={!verified || busy} onClick={handleApprove}>
            {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
            Approve device
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
