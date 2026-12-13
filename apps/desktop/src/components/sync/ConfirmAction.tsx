import { useState, type FormEvent, type ReactNode } from "react";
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
import { errorText, focusSyncHeading } from "./sync-page";

/// What failed, and the reason as it was reported.
export function ActionError({ title, reason }: { title: string; reason: string | null }) {
  if (!reason) return null;
  return (
    <Alert variant="destructive">
      <ShieldAlert aria-hidden />
      <AlertTitle className="line-clamp-none">{title}</AlertTitle>
      <AlertDescription className="text-xs/4 break-words select-text">{reason}</AlertDescription>
    </Alert>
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
  const [done, setDone] = useState(false);
  const [busy, setBusy] = useState(false);
  const [reason, setReason] = useState<string | null>(null);

  const changeOpen = (next: boolean) => {
    if (busy) return;
    setOpen(next);
    setReason(null);
    setDone(false);
    if (!next) onClosed?.();
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    // A dialog opened from another dialog is its React child: keep the submit here.
    e.stopPropagation();
    if (busy || disabled) return;
    setBusy(true);
    setReason(null);
    try {
      await onConfirm();
      setDone(true);
      setOpen(false);
      onClosed?.();
    } catch (err) {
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
          if (!done) return;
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
