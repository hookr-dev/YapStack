import { useContext, useRef, useState, type FormEvent, type ReactNode } from "react";
import { Loader2, ShieldAlert } from "lucide-react";
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "@/components/ui/alert-dialog";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { RawDetails } from "@/components/Notice";
import { describeSyncError } from "@/lib/syncErrors";
import { SignInAgain } from "./sign-in-again";
import { errorText, focusSyncHeading } from "./sync-page";

/// What failed and why, from the error as it was reported. `refused` says what
/// the Relay turning the sign-in down means for this action.
export function ActionError({
  title,
  reason,
  refused,
}: {
  title: string;
  reason: string | null;
  refused?: string;
}) {
  if (!reason) return null;
  const error = describeSyncError(reason);
  return (
    <Alert variant="destructive">
      <ShieldAlert aria-hidden />
      <AlertTitle className="line-clamp-none">{title}</AlertTitle>
      <AlertDescription className="min-w-0 text-xs/4 break-words">
        {(error.kind === "auth" && refused) || error.reason}
        {error.details && <RawDetails details={error.details} />}
        {error.kind === "sign-in" && <SignInAgainButton />}
      </AlertDescription>
    </Alert>
  );
}

export function SignInAgainButton() {
  const signInAgain = useContext(SignInAgain);
  if (!signInAgain) return null;
  return (
    <Button type="button" size="compact" variant="secondary" className="mt-2" onClick={signInAgain}>
      Sign in again
    </Button>
  );
}

/// Why a row's own action failed, under what the row says.
export function InlineError({ reason }: { reason: string }) {
  const error = describeSyncError(reason);
  return (
    <div role="alert" className="mt-1 space-y-1 text-xs/4 break-words text-destructive">
      <p>{error.reason}</p>
      {error.details && <RawDetails details={error.details} />}
    </div>
  );
}

/// A button whose action is confirmed first. The dialog stays open while the
/// action runs and when it fails, so the reason sits next to the button that
/// tries again.
export function ConfirmAction({
  trigger,
  title,
  description,
  confirmLabel,
  failure,
  destructive,
  disabled,
  onConfirm,
  onClosed,
  children,
}: {
  trigger: ReactNode;
  title: string;
  description: ReactNode;
  confirmLabel: string;
  /** Names what didn't happen, above the reason. */
  failure: string;
  destructive?: boolean;
  disabled?: boolean;
  onConfirm: () => Promise<void>;
  onClosed?: () => void;
  children?: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  // Set before the action starts: its result can take this dialog off the page with the row it
  // was opened from, before anything after the action runs.
  const acting = useRef(false);
  const [busy, setBusy] = useState(false);
  const [reason, setReason] = useState<string | null>(null);

  const changeOpen = (next: boolean) => {
    if (busy) return;
    setOpen(next);
    setReason(null);
    if (!next) onClosed?.();
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    // A dialog opened from another dialog is its React child: keep the submit here.
    e.stopPropagation();
    if (busy || disabled) return;
    acting.current = true;
    setBusy(true);
    setReason(null);
    try {
      await onConfirm();
      setOpen(false);
      onClosed?.();
    } catch (err) {
      acting.current = false;
      setReason(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <AlertDialog open={open} onOpenChange={changeOpen}>
      <AlertDialogTrigger asChild>{trigger}</AlertDialogTrigger>
      <AlertDialogContent
        onCloseAutoFocus={(e) => {
          // The control that opened this usually goes with what it changed.
          if (!acting.current) return;
          acting.current = false;
          e.preventDefault();
          focusSyncHeading();
        }}
      >
        <form onSubmit={(e) => void submit(e)} className="grid min-w-0 gap-4">
          <AlertDialogHeader className="min-w-0">
            <AlertDialogTitle className="break-words">{title}</AlertDialogTitle>
            <AlertDialogDescription className="text-pretty">{description}</AlertDialogDescription>
          </AlertDialogHeader>
          {children}
          <ActionError title={failure} reason={reason} />
          <AlertDialogFooter>
            <AlertDialogCancel type="button" disabled={busy}>
              Cancel
            </AlertDialogCancel>
            <Button
              type="submit"
              variant={destructive ? "destructive" : "default"}
              disabled={disabled || busy}
            >
              {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
              {confirmLabel}
            </Button>
          </AlertDialogFooter>
        </form>
      </AlertDialogContent>
    </AlertDialog>
  );
}
