import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from "react";
import { AlertTriangle, Check, Copy, KeyRound, Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { RawDetails } from "@/components/Notice";
import { SettingRow, SettingsSection } from "@/components/settings/SettingRow";
import { formatRecoveryCode, normalizeCode, syncCommands } from "@/lib/sync";
import { describeSyncError } from "@/lib/syncErrors";
import type { RecoveryCodeNotice, RecoveryCodeOutcome, RecoveryCodeStop } from "@/lib/types";
import { InlineError } from "./ConfirmAction";
import { OwnerCheck } from "./OwnerCheck";
import { lastGroup, shortDate, stopText } from "./recovery-code-text";
import { focusSyncHeading } from "./sync-page";
import { useAttempt } from "./useAttempt";
import { asStop, type RecoveryCodeState } from "./useRecoveryCode";
import { CodeBlock } from "./wizard-parts";

/// What happened to the account's recovery code since this device last said, until dismissed
/// (CRYPTO_SPEC §16.7).
export function RecoveryCodeNoticeCard({
  recovery,
  stopped,
}: {
  recovery: RecoveryCodeState;
  /** Sync stopped over the account's key, so replacing the code can't work. */
  stopped?: boolean;
}) {
  const dismiss = useAttempt(recovery.dismiss);
  const { status, untold, unsettled } = recovery;
  const notice = status?.notice;
  // The code saved last may be the one that was just sent, and that one can still work.
  if (notice?.kind === "wentBack" && (unsettled || stopped)) return null;
  let text: ReturnType<typeof noticeText> | null = null;
  if (notice) text = noticeText(notice);
  else if (untold) text = untoldText(untold);
  else if (status?.lastCode === "neverSent") text = NOT_ACTIVE;
  if (!text) return null;
  // One that was never sent, before a restart, can only be dismissed once the Relay answers.
  const canDismiss = notice || untold || status?.waiting;
  const { title, body } = text;
  return (
    <SettingsSection>
      <div role="status">
        <SettingRow
          label={
            <span className="flex items-start gap-2">
              <KeyRound className="mt-0.5 size-4 shrink-0" aria-hidden />
              <span className="min-w-0 break-words">{title}</span>
            </span>
          }
          description={<p className="pl-6">{body}</p>}
          control={
            canDismiss && (
              <Button
                size="compact"
                variant="ghost"
                aria-label="Dismiss recovery code notice"
                disabled={dismiss.busy}
                onClick={dismiss.run}
              >
                Dismiss
              </Button>
            )
          }
        >
          {dismiss.reason && <InlineError reason={dismiss.reason} />}
        </SettingRow>
      </div>
    </SettingsSection>
  );
}

/// The outcome of a switch whose dialog was gone when the answer came.
function untoldText(result: NonNullable<RecoveryCodeState["untold"]>) {
  if (result.outcome === "active") return noticeText({ kind: "lastCodeActive", version: 0 });
  return result.outcome === "replaced"
    ? { ...NOT_ACTIVE, body: replacedText(result, "the last one") }
    : NOT_ACTIVE;
}

function replacedText(
  result: Extract<RecoveryCodeOutcome, { outcome: "replaced" }>,
  code: "this one" | "the last one",
): ReactNode {
  if (result.thisDevice) {
    return `A code you made earlier on this device is already active. Keep that one and throw ${code} away.`;
  }
  return (
    <>
      {result.device ? <bdi>{result.device}</bdi> : "Another device"} switched to a different code
      first. Keep that one and throw {code} away.
    </>
  );
}

const NOT_ACTIVE = {
  title: "The last recovery code you made here isn't active",
  body: "Throw it away and keep what you had before.",
};

function noticeText(notice: RecoveryCodeNotice): { title: ReactNode; body: ReactNode } {
  switch (notice.kind) {
    case "changedElsewhere": {
      const what = notice.keyChanged
        ? "Your encryption key and recovery code were changed"
        : "Your recovery code was replaced";
      return notice.device
        ? {
            title: (
              <>
                {what} on <bdi>{notice.device}</bdi>
              </>
            ),
            body: "Codes you saved before that no longer work. If it wasn't you, remove that device, change your password, then replace the code here.",
          }
        : {
            title: `${what} on another device`,
            body: "Codes you saved before that no longer work. If it wasn't you, change your password, then replace the code here.",
          };
    }
    case "wentBack":
      return {
        title: "Your Relay went back to an older recovery code",
        body: "This can happen when it's restored from a backup. The code you saved last no longer works, so replace it here.",
      };
    case "lastCodeActive":
      return {
        title: "Your new recovery code is active",
        body: "It's the last one you made on this device. Older codes no longer work.",
      };
    case "earlierCodeActive":
      return {
        title: "An earlier recovery code you made here is active",
        body: "Can't tell which it is? Replace it here. Otherwise keep that one and throw the others away, including the last one you made.",
      };
    case "lastCodeNotActive":
      return NOT_ACTIVE;
  }
}

/// The recovery code's row under Account, and the dialog that replaces it.
export function RecoveryCodeRow({ recovery }: { recovery: RecoveryCodeState }) {
  const { status, stop, unsettled, sent } = recovery;
  const [open, setOpen] = useState<"replace" | "settle" | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const retry = useAttempt(async () => {
    await syncCommands.tryStorageAgain();
    await recovery.refresh();
  });

  // The row can go while the dialog is open, when this device is removed from the account.
  const { hold } = recovery;
  useEffect(() => () => hold(false), [hold]);

  const show = (mode: "replace" | "settle") => {
    recovery.hold(true);
    setOpen(mode);
  };
  const close = () => {
    setOpen(null);
    recovery.hold(false);
    void recovery.refresh();
  };

  const problem = stop && describeSyncError(stopText(stop));
  const made = status?.changedAt ? shortDate(status.changedAt) : null;
  let description: ReactNode;
  if (unsettled) {
    let why = "Your last switch didn't reach your Relay, so make a new code.";
    if (stop?.reason === "signedOut") why = "Sign in again to find out which one works.";
    else if (sent) why = "Your Relay hasn't confirmed which one works.";
    else if (problem) why = problem.reason;
    description = (
      <span className="flex gap-1.5 text-foreground">
        <AlertTriangle className="mt-px size-3.5 shrink-0" aria-hidden />
        Keep the codes you saved. {why}
      </span>
    );
  } else {
    description = (
      <>
        Gets you back in if you lose your devices or password.
        <span className="block">
          {problem
            ? problem.reason
            : made
              ? `Replaced on ${made}.`
              : status && !status.changedAt && "Yours is from when you signed up."}
        </span>
      </>
    );
  }

  let control: ReactNode;
  if (sent && stop?.reason !== "signedOut") {
    control = (
      <Button
        ref={button}
        size="compact"
        aria-label="Try again to switch recovery codes"
        onClick={() => show("settle")}
      >
        Try again
      </Button>
    );
  } else if (!stop) {
    control = (
      <Button
        ref={button}
        size="compact"
        variant={unsettled ? undefined : "secondary"}
        aria-label="Replace recovery code"
        disabled={!status}
        onClick={() => show("replace")}
      >
        Replace
      </Button>
    );
  } else if (["unreachable", "tooManyTries", "failed"].includes(stop.reason)) {
    control = (
      <Button
        size="compact"
        variant="secondary"
        aria-label="Try again to check the recovery code"
        disabled={retry.busy}
        onClick={retry.run}
      >
        {retry.busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
        Try again
      </Button>
    );
  }

  return (
    <>
      <SettingRow label="Recovery code" description={description} control={control}>
        {problem?.details && !(unsettled && sent) && <RawDetails details={problem.details} />}
      </SettingRow>
      {open && (
        <ReplaceDialog
          settle={open === "settle"}
          biometrics={!!status?.biometrics}
          makeCode={recovery.makeCode}
          switchCodes={recovery.switchCodes}
          told={recovery.told}
          onClose={close}
          returnFocus={() => (button.current ? button.current.focus() : focusSyncHeading())}
        />
      )}
    </>
  );
}

type Step =
  | { at: "check" }
  | { at: "save"; code: string }
  | { at: "switch"; code: string }
  | { at: "discard"; back: Step }
  | { at: "settling" }
  | { at: "result"; result: Exclude<RecoveryCodeOutcome, { outcome: "active" }> }
  | { at: "active" };

const reasonOf = (result: RecoveryCodeOutcome) => ("why" in result ? result.why.reason : null);

function ReplaceDialog({
  settle,
  biometrics,
  makeCode,
  switchCodes,
  told,
  onClose,
  returnFocus,
}: {
  /** Ask again about a switch that wasn't confirmed, instead of making a code. */
  settle: boolean;
  biometrics: boolean;
  makeCode: RecoveryCodeState["makeCode"];
  switchCodes: () => Promise<RecoveryCodeOutcome>;
  told: () => void;
  onClose: () => void;
  returnFocus: () => void;
}) {
  const [step, setStep] = useState<Step>(settle ? { at: "settling" } : { at: "check" });
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<RecoveryCodeStop | null>(null);
  const [passwordOnly, setPasswordOnly] = useState(!biometrics);
  const [touchId, setTouchId] = useState(false);
  // How often in a row trying again got the same answer.
  const [repeats, setRepeats] = useState(0);
  // Asked to close while a code was being made, which can't be stopped halfway.
  const [closing, setClosing] = useState(false);
  const closeAfter = useRef(false);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);

  const make = async (password: string | null) => {
    setBusy(true);
    setTouchId(password === null);
    setRefused(null);
    try {
      const { recoveryCode } = await makeCode(password);
      if (!live.current || closeAfter.current) {
        // Nobody saw it.
        await syncCommands.cancelRecoveryCode().catch(() => {});
        if (live.current) onClose();
        return;
      }
      setStep({ at: "save", code: recoveryCode });
    } catch (e) {
      if (closeAfter.current) {
        if (live.current) onClose();
        return;
      }
      const why = asStop(e);
      if (why.reason === "passwordNeeded") setPasswordOnly(true);
      setRefused(why);
    } finally {
      setBusy(false);
    }
  };

  const activate = async () => {
    setBusy(true);
    const result = await switchCodes();
    // The page says it instead when this screen is gone.
    if (!live.current) return;
    told();
    const same =
      step.at === "result" &&
      step.result.outcome === result.outcome &&
      reasonOf(step.result) === reasonOf(result);
    setRepeats((n) => (same ? n + 1 : 0));
    setBusy(false);
    setStep(result.outcome === "active" ? { at: "active" } : { at: "result", result });
  };

  const started = useRef(false);
  useEffect(() => {
    if (!settle || started.current) return;
    started.current = true;
    void activate();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- runs once on open
  }, []);

  const discard = async () => {
    setBusy(true);
    await syncCommands.cancelRecoveryCode().catch(() => {});
    onClose();
  };
  const again = () => {
    setRefused(null);
    setStep({ at: "check" });
  };

  const codeWaits =
    step.at === "save" ||
    step.at === "switch" ||
    (step.at === "result" && step.result.outcome === "notActive" && step.result.canRetry);
  const requestClose = () => {
    // The page says how it ended.
    if (step.at === "settling") return onClose();
    if (busy) {
      if (step.at === "check") {
        closeAfter.current = true;
        setClosing(true);
      }
      return;
    }
    if (codeWaits) setStep({ at: "discard", back: step });
    else if (step.at === "discard") setStep(step.back);
    else onClose();
  };

  // Each step is read out from its title, unless a field in it took focus or one button is the
  // only way on.
  const title = useRef<HTMLHeadingElement>(null);
  const wayOn = useRef<HTMLButtonElement>(null);
  const headingId = useId();
  const first = useRef(true);
  const keyChanged =
    step.at === "result" &&
    step.result.outcome === "notActive" &&
    step.result.why.reason === "keyChanged";
  const outcome = step.at === "result" ? step.result.outcome : step.at;
  const stepKey = keyChanged ? "keyChanged" : outcome;
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    if (!(document.activeElement instanceof HTMLInputElement)) {
      (wayOn.current ?? title.current)?.focus();
    }
  }, [stepKey]);

  // The same answer again changes nothing on the screen, so it's said. Keyed, so each is.
  const sameAgain = repeats > 0 && (
    <p key={repeats} role="alert" className="text-xs/4 text-muted-foreground">
      Tried again, but nothing changed.
    </p>
  );

  const heading = (text: string, description: ReactNode) => (
    <DialogHeader id={headingId} className="pr-6">
      <DialogTitle ref={title} tabIndex={-1} className="leading-snug outline-none">
        {text}
      </DialogTitle>
      <DialogDescription className="text-pretty">{description}</DialogDescription>
    </DialogHeader>
  );
  const spinner = busy && (
    <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />
  );
  const tryAgain = (
    <Button size="sm" disabled={busy} onClick={() => void activate()}>
      {spinner}
      Try again
    </Button>
  );
  const makeAnother = (
    <Button size="sm" variant="outline" onClick={again}>
      Make another code
    </Button>
  );
  const close = (label: string, variant?: "outline") => (
    <Button size="sm" variant={variant} disabled={busy} onClick={onClose}>
      {label}
    </Button>
  );

  const body = () => {
    switch (step.at) {
      case "check":
        return (
          <>
            {heading(
              "Replace recovery code",
              "You can do this without the old one. First, check that it's you.",
            )}
            <OwnerCheck
              inputId="recovery-code-password"
              biometrics={!passwordOnly}
              busy={busy}
              failure="Couldn't make a code"
              error={refused && stopText(refused)}
              submitLabel="Make a new code"
              onBiometrics={() => void make(null)}
              onPassword={(password) => void make(password)}
            />
            {closing ? (
              <p role="alert" className="text-xs/4 text-muted-foreground">
                This closes as soon as the check is done. Your recovery code stays the same.
              </p>
            ) : (
              busy && (
                <SlowWait
                  text={
                    touchId ? "Waiting for Touch ID or your Relay. This can take a minute." : undefined
                  }
                />
              )
            )}
          </>
        );
      case "save":
        return (
          <SaveStep
            code={step.code}
            heading={heading(
              "Save your new code",
              "Put it in a password manager or write it down. It won't be shown again.",
            )}
            onCancel={requestClose}
            onSaved={() => setStep({ at: "switch", code: step.code })}
          />
        );
      case "switch":
        return (
          <SwitchStep
            code={step.code}
            busy={busy}
            heading={heading("Switch to the new code", "Older codes stop working when you switch.")}
            onBack={() => setStep({ at: "save", code: step.code })}
            onSwitch={() => void activate()}
          />
        );
      case "discard":
        return (
          <>
            {heading("Discard the new code?", "It will never work. Keep what you had before.")}
            <DialogFooter>
              <Button
                size="sm"
                variant="outline"
                disabled={busy}
                onClick={() => setStep(step.back)}
              >
                Go back
              </Button>
              <Button size="sm" disabled={busy} onClick={() => void discard()}>
                {spinner}
                Discard new code
              </Button>
            </DialogFooter>
          </>
        );
      case "settling":
        return (
          <>
            {heading("Checking your codes", "Keep them all until this is done.")}
            <SlowWait />
          </>
        );
      case "active":
        return (
          <>
            {heading("Your new code is active", "Older codes no longer work, so you can throw them away.")}
            <DialogFooter>{close("Done")}</DialogFooter>
          </>
        );
      case "result":
        return resultBody(step.result);
    }
  };

  const resultBody = (result: Extract<Step, { at: "result" }>["result"]) => {
    switch (result.outcome) {
      case "unknown":
        return (
          <>
            {heading(
              "Keep all your codes for now",
              result.why.reason === "signedOut"
                ? "Your sign-in expired, so the new code or an older one could be the one that works. Sign in again, then come back here to find out."
                : result.why.reason === "noCode"
                  ? "The new code or an older one could be the one that works. The new one can't be sent again, so make another."
                  : "Your Relay didn't confirm the switch, so the new code or an older one could be the one that works.",
            )}
            {busy ? <SlowWait /> : sameAgain}
            <DialogFooter>
              {result.why.reason === "signedOut" ? (
                close("Done")
              ) : result.why.reason === "noCode" ? (
                <>
                  {close("Later", "outline")}
                  <Button size="sm" onClick={again}>
                    Make another code
                  </Button>
                </>
              ) : (
                <>
                  {close("Later", "outline")}
                  {tryAgain}
                </>
              )}
            </DialogFooter>
          </>
        );
      case "replaced":
        return (
          <>
            {heading(
              "The new code won't work",
              replacedText(result, "this one"),
            )}
            <DialogFooter>
              {makeAnother}
              {close("Done")}
            </DialogFooter>
          </>
        );
      case "notActive": {
        const why = describeSyncError(stopText(result.why));
        const details = why.details && <RawDetails details={why.details} />;
        if (result.canRetry) {
          return (
            <>
              {heading("The new code isn't active yet", `${why.reason} Keep all your codes until you've switched.`)}
              {details}
              {busy ? <SlowWait /> : sameAgain}
              <DialogFooter>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy}
                  onClick={() => void discard()}
                >
                  Discard new code
                </Button>
                {tryAgain}
              </DialogFooter>
            </>
          );
        }
        if (result.why.reason === "keyChanged") {
          // The change replaced the code from before too, so there is none to keep.
          return (
            <>
              {heading("The new code won't work", why.reason)}
              <DialogFooter>
                {close("Done", "outline")}
                <Button ref={wayOn} size="sm" aria-describedby={headingId} onClick={again}>
                  Make another code
                </Button>
              </DialogFooter>
            </>
          );
        }
        const canMakeAnother = result.why.reason === "noCode" || result.why.reason === "failed";
        return (
          <>
            {heading(
              "The new code won't work",
              `Throw this one away and keep what you had before. ${why.reason}`,
            )}
            {details}
            <DialogFooter>
              {canMakeAnother && makeAnother}
              {close("Done")}
            </DialogFooter>
          </>
        );
      }
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && requestClose()}>
      <DialogContent
        className="sm:max-w-md"
        // A stray click must not take the code off the screen.
        onInteractOutside={(e) => e.preventDefault()}
        onCloseAutoFocus={(e) => {
          e.preventDefault();
          returnFocus();
        }}
      >
        {body()}
      </DialogContent>
    </Dialog>
  );
}

function SaveStep({
  code,
  heading,
  onCancel,
  onSaved,
}: {
  code: string;
  heading: ReactNode;
  onCancel: () => void;
  onSaved: () => void;
}) {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
    } catch {
      toast.error("Couldn't copy. Write it down instead.");
    }
  };
  return (
    <>
      {heading}
      <div className="space-y-3">
        <CodeBlock
          label={
            <span className="flex items-center justify-center gap-2">
              New recovery code
              <Badge variant="outline" className="text-2xs">
                Not active yet
              </Badge>
            </span>
          }
          code={formatRecoveryCode(code)}
          footnote="Keep older codes until you switch."
        />
        <Button variant="outline" size="sm" className="w-full" onClick={() => void copy()}>
          {copied ? <Check aria-hidden /> : <Copy aria-hidden />}
          {copied ? "Copied" : "Copy recovery code"}
        </Button>
      </div>
      <DialogFooter>
        <Button size="sm" variant="outline" onClick={onCancel}>
          Cancel
        </Button>
        <Button size="sm" onClick={onSaved}>
          I saved it
        </Button>
      </DialogFooter>
    </>
  );
}

function SwitchStep({
  code,
  busy,
  heading,
  onBack,
  onSwitch,
}: {
  code: string;
  busy: boolean;
  heading: ReactNode;
  onBack: () => void;
  onSwitch: () => void;
}) {
  const [entry, setEntry] = useState("");
  const typed = normalizeCode(entry);
  const matches = typed === lastGroup(code) || typed === code;
  const wrong = typed.length >= 4 && !matches;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (matches && !busy) onSwitch();
  };
  return (
    <form className="grid gap-4" onSubmit={submit}>
      {heading}
      <div className="space-y-1.5">
        <Label htmlFor="recovery-code-end">Last 4 characters of the code you saved</Label>
        <Input
          id="recovery-code-end"
          autoFocus
          autoComplete="off"
          autoCapitalize="characters"
          spellCheck={false}
          value={entry}
          readOnly={busy}
          aria-invalid={wrong}
          aria-describedby={wrong ? "recovery-code-end-wrong" : undefined}
          onChange={(e) => setEntry(e.target.value)}
          className="font-mono tracking-wider uppercase"
        />
        {wrong && (
          <p id="recovery-code-end-wrong" role="alert" className="text-xs text-destructive">
            That doesn't match. Go back to see the code again.
          </p>
        )}
      </div>
      {busy && <SlowWait />}
      <DialogFooter>
        <Button type="button" size="sm" variant="outline" disabled={busy} onClick={onBack}>
          Back
        </Button>
        <Button type="submit" size="sm" disabled={!matches || busy}>
          {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
          Switch codes
        </Button>
      </DialogFooter>
    </form>
  );
}

/** Said only once the Relay is slow: the app asks it up to three times before giving up. */
const SLOW_MS = 3000;

function SlowWait({ text = "Waiting for your Relay. This can take a minute." }) {
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    const id = window.setTimeout(() => setSlow(true), SLOW_MS);
    return () => window.clearTimeout(id);
  }, []);
  return (
    <p role="status" className="text-xs/4 text-muted-foreground empty:hidden">
      {slow && text}
    </p>
  );
}
