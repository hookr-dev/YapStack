import { useEffect, useMemo, useRef, useState } from "react";
import * as DialogPrimitive from "@radix-ui/react-dialog";
import { Dialog, DialogOverlay, DialogPortal } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ProgressDots } from "@/components/ProgressDots";
import {
  Check,
  ChevronLeft,
  ChevronRight,
  Copy,
  Hourglass,
  KeyRound,
  Loader2,
  Server,
  ShieldAlert,
  ShieldCheck,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { useAppStore } from "@/stores/appStore";
import {
  formatFingerprint,
  formatRecoveryCode,
  formatSecurityCode,
  isSelfApproved,
  isSelfPending,
  isValidRecoveryCode,
  isUnencryptedServerUrl,
  isValidServerUrl,
  normalizeCode,
  pairingIsOver,
  recordingsLeftNotice,
  SWITCH_UNKNOWN_NOTICE,
  syncCommands,
  type SignupResult,
  type SyncStatus,
} from "@/lib/sync";
import { Notice, RawDetails } from "@/components/Notice";
import { describeSyncError } from "@/lib/syncErrors";
import { ActionError } from "./ConfirmAction";
import { DevicesIllustration } from "./DevicesIllustration";
import { CodeBlock, StepHeading, StepIcon } from "./wizard-parts";
import { PairThisComputer } from "./PairThisComputer";
import { SETUP_QUESTION, SetupChoices, type SetupPath } from "./SetupChoices";
import { SelfHostingLink } from "./SelfHostingLink";
import { approvalInstruction, errorText } from "./sync-page";
import { useKnownDevices, type KnownDevices } from "./useKnownDevices";
import { DeviceListRefused } from "./DeviceListRefused";
import { ForgetAccount } from "./ForgetAccount";

type Step = "question" | "pair" | "server" | "account" | "approval" | "turn-on" | "done";

/** How often the approval step asks whether the other device has approved us. */
const APPROVAL_POLL_MS = 3000;

/**
 * Where to start. `"auto"` picks up wherever setup was left (a signed-in device lands on
 * approval or turn-on), and otherwise asks {@link SETUP_QUESTION}. `"join"` and `"create"`
 * are that question already answered. `"sign-in"` signs the same account in again: straight
 * to the account step with the email locked, then sync starts by itself if it was on.
 */
export type WizardStart = "auto" | "sign-in" | SetupPath;

/**
 * Settings → Sync setup wizard. Same shell and rhythm as first-run onboarding (dots,
 * slide transitions, one idea per step, a big icon, a full-width primary action):
 *
 *   pair:   [question] → code, number and the paired question → done
 *   join:   [question] → server → sign in → [approval] → turn on → done
 *   create: [question] → server → create account → turn on → done
 *
 * Every step calls the same `syncCommands` the settings page used to reach through
 * dialogs; the wizard is the ONLY place a server is entered or an account signed in.
 * The approval step polls status and advances by itself when the other device
 * approves. The recovery-code capture inside "create account" cannot be dismissed
 * (CRYPTO_SPEC §6.1: lost password + lost code = lost data).
 */
export function SyncSetupWizard({
  open,
  onOpenChange,
  onClosed,
  start = "auto",
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Once it's off the page: the place to move focus. */
  onClosed?: () => void;
  start?: WizardStart;
}) {
  const syncStatus = useAppStore((s) => s.syncStatus);
  const setSyncStatus = useAppStore((s) => s.setSyncStatus);
  const resetProbe = useAppStore((s) => s.resetProbe);
  const devices = useKnownDevices(syncStatus);

  const [step, setStep] = useState<Step>("question");
  const [path, setPath] = useState<SetupPath | "sign-in">("join");
  const wasOn = useRef(false);
  const expired = useRef(false);
  const [resumeError, setResumeError] = useState<string | null>(null);
  const [direction, setDirection] = useState<"forward" | "backward">("forward");
  // The recovery-code capture owns dismissal: while a fresh code is on screen the
  // wizard cannot be closed.
  const [locked, setLocked] = useState(false);

  // Resume where setup was left, each time the wizard opens.
  useEffect(() => {
    if (!open) return;
    setDirection("forward");
    setLocked(false);
    setResumeError(null);
    resumed.current = false;
    wasOn.current = !!syncStatus?.syncEnabled;
    expired.current = wasOn.current && syncStatus?.phase === "auth_expired";
    if (start === "sign-in") {
      setPath("sign-in");
      setStep("account");
      return;
    }
    setPath(start === "auto" ? "join" : start);
    const signedIn = !!syncStatus?.email;
    if (signedIn) setStep(isSelfApproved(syncStatus) ? "turn-on" : "approval");
    else if (start === "pair") setStep("pair");
    else if (start === "auto") {
      setStep("question");
      // A paired computer waiting for its answer, or a pairing still open, picks up there.
      // So does one whose password storage can't be read: a question may be waiting.
      void Promise.all([
        syncCommands.pairedQuestion().then((q) => !!q, () => true),
        syncCommands.pairNewStatus().catch(() => null),
      ]).then(([waiting, pairing]) => {
        // A pairing that stopped is over: setup starts at the question again.
        if (waiting || (pairing && !pairingIsOver(pairing))) {
          setPath("pair");
          setStep((current) => (current === "question" ? "pair" : current));
        }
      });
    } else setStep("server");
    // Only on open: later status changes are handled by the steps themselves.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const steps = useMemo<Step[]>(() => {
    if (path === "sign-in") {
      return step === "approval"
        ? ["account", "approval", "turn-on", "done"]
        : step === "turn-on"
          ? ["account", "turn-on", "done"]
          : ["account", "done"];
    }
    if (path === "pair") {
      const pair: Step[] = start === "auto" ? ["question", "pair"] : ["pair"];
      if (step === "turn-on") pair.push("turn-on");
      return [...pair, "done"];
    }
    const base: Step[] = start === "auto" ? ["question", "server", "account"] : ["server", "account"];
    if (step === "approval" || isSelfPending(devices)) base.push("approval");
    base.push("turn-on", "done");
    return base;
  }, [start, path, step, devices]);

  const go = (next: Step) => {
    setDirection(steps.indexOf(next) < steps.indexOf(step) ? "backward" : "forward");
    setStep(next);
  };

  const close = () => {
    if (locked) {
      toast.error("Save your recovery code before closing.");
      return;
    }
    onOpenChange(false);
  };

  const signInAgain = () => {
    setPath("sign-in");
    go("account");
  };

  const resumed = useRef(false);
  // Signing in again resumes sync only where it was on: someone who had turned it off is
  // asked first.
  const resumes = () => path === "sign-in" && wasOn.current;
  // Signing in doesn't start sync. False when turning it on would leave recordings with
  // another account, which the turn-on step says first. Throws if it can't start.
  const resumeSync = async (): Promise<boolean> => {
    if (resumed.current) return true;
    const asksFirst = await syncCommands.accountSwitch().then(
      (change) => recordingsLeftNotice(change) !== null,
      () => true,
    );
    if (asksFirst) return false;
    setSyncStatus(await syncCommands.enable());
    resumed.current = true;
    return true;
  };
  // The new-password step after a recovery can be closed, so sync starts before it.
  const afterRecovery = async (status: SyncStatus) => {
    if (!resumes() || isSelfPending(status)) return;
    try {
      await resumeSync();
    } catch (e) {
      // Tried again, and shown, after the password step.
      console.warn("[sync] couldn't start after recovery", e);
    }
  };
  const afterSignIn = async (status: SyncStatus) => {
    // The Relay just answered, so a failed check from the address step ("Use this address
    // anyway") no longer stands; left in place it would show as unreachable from then on.
    resetProbe();
    if (isSelfPending(status)) {
      go("approval");
      return;
    }
    if (!resumes()) {
      // The Relay's list may have failed to load, which says nothing about approval: that
      // step waits for it.
      go(isSelfApproved(status) ? "turn-on" : "approval");
      return;
    }
    try {
      go((await resumeSync()) ? "done" : "turn-on");
    } catch (e) {
      setResumeError(errorText(e));
      go("turn-on");
    }
  };

  // Yes to the paired question signed this computer in, and that answer was to upload the
  // notes, so sync starts without asking again.
  const afterPairing = async () => {
    try {
      setSyncStatus(await syncCommands.enable());
      go("done");
    } catch (e) {
      setResumeError(errorText(e));
      go("turn-on");
    }
  };

  let content;
  switch (step) {
    case "question":
      content = (
        <QuestionStep
          onChoose={(chosen) => {
            setPath(chosen);
            go(chosen === "pair" ? "pair" : "server");
          }}
        />
      );
      break;
    case "pair":
      content = (
        <PairThisComputer
          onSignedIn={afterPairing}
          onNotNow={close}
          onBack={start === "auto" ? () => go("question") : undefined}
          onUsePassword={() => {
            setPath("join");
            go("server");
          }}
        />
      );
      break;
    case "server":
      content = (
        <ServerStep
          joining={path !== "create"}
          onBack={start === "auto" ? () => go("question") : undefined}
          onNext={() => go("account")}
        />
      );
      break;
    case "account":
      content = (
        <AccountStep
          key={path}
          path={path}
          expired={expired.current}
          onPathChange={setPath}
          onBack={path === "sign-in" ? undefined : () => go("server")}
          onSignedIn={afterSignIn}
          onRecovered={afterRecovery}
          onLockChange={setLocked}
        />
      );
      break;
    case "approval":
      content = (
        <ApprovalStep
          devices={devices}
          onApproved={() => go("turn-on")}
          onSignInAgain={signInAgain}
          onCancel={close}
        />
      );
      break;
    case "turn-on":
      content = (
        <TurnOnStep
          devices={devices}
          initialError={resumeError}
          onSignInAgain={signInAgain}
          onDone={() => go("done")}
        />
      );
      break;
    case "done":
      content = <DoneStep reLogin={resumes()} onDone={close} />;
      break;
  }

  return (
    <Dialog open={open} onOpenChange={(next) => (next ? onOpenChange(true) : close())}>
      <DialogPortal>
        <DialogOverlay className="bg-overlay/60" />
        <DialogPrimitive.Content
          className="fixed left-[50%] top-[50%] z-50 w-full max-h-[calc(100vh-2rem)] max-w-md translate-x-[-50%] translate-y-[-50%] overflow-y-auto overflow-x-hidden border bg-background p-6 shadow-lg sm:rounded-lg duration-200 data-[state=open]:animate-in data-[state=open]:fade-in-0 data-[state=open]:zoom-in-95"
          onPointerDownOutside={(e) => {
            if (locked) e.preventDefault();
          }}
          onEscapeKeyDown={(e) => {
            if (locked) e.preventDefault();
          }}
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            onClosed?.();
          }}
        >
          <DialogPrimitive.Title className="sr-only">Set up sync</DialogPrimitive.Title>
          <DialogPrimitive.Description className="sr-only">
            Connect this device to your Relay and account
          </DialogPrimitive.Description>
          {!locked && (
            <button
              type="button"
              onClick={close}
              aria-label="Close"
              className="absolute right-3 top-3 rounded-sm opacity-70 transition-opacity hover:opacity-100 focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none"
            >
              <X className="h-4 w-4" />
            </button>
          )}
          <ProgressDots current={Math.max(0, steps.indexOf(step))} total={steps.length} />
          <div
            key={step}
            data-wizard-step={step}
            className={
              direction === "forward"
                ? "onboarding-slide-forward"
                : "onboarding-slide-backward"
            }
          >
            {content}
          </div>
        </DialogPrimitive.Content>
      </DialogPortal>
    </Dialog>
  );
}

// --- Shared bits -----------------------------------------------------------------

function BackNext({
  onBack,
  onNext,
  nextLabel = "Continue",
  nextDisabled,
  busy,
}: {
  onBack?: () => void;
  onNext: () => void;
  nextLabel?: string;
  nextDisabled?: boolean;
  busy?: boolean;
}) {
  return (
    <div className="mt-auto flex gap-2 pt-4">
      {onBack && (
        <Button variant="outline" className="flex-1" onClick={onBack} disabled={busy}>
          <ChevronLeft className="mr-1.5 h-4 w-4" />
          Back
        </Button>
      )}
      <Button className="flex-1" onClick={onNext} disabled={nextDisabled || busy}>
        {busy ? <Loader2 className="mr-1.5 h-4 w-4 animate-spin motion-reduce:animate-none" /> : null}
        {nextLabel}
        {!busy && <ChevronRight className="ml-1.5 h-4 w-4" />}
      </Button>
    </div>
  );
}

// --- Question ----------------------------------------------------------------------

function QuestionStep({ onChoose }: { onChoose: (path: SetupPath) => void }) {
  return (
    <div className="flex flex-col">
      <DevicesIllustration className="mb-5 self-start" />
      <StepHeading title={SETUP_QUESTION} />
      <div className="divide-y overflow-clip rounded-lg border bg-card px-4">
        <SetupChoices onChoose={onChoose} />
      </div>
    </div>
  );
}

// --- Server ------------------------------------------------------------------------

/** One field. A probe runs when the field settles (blur, paste, Enter) and when you
 *  press Continue; a successful probe saves the address. Failures show the reason with a
 *  "Use anyway" escape hatch. */
function ServerStep({
  joining,
  onBack,
  onNext,
}: {
  joining: boolean;
  onBack?: () => void;
  onNext: () => void;
}) {
  const savedUrl = useAppStore((s) => s.syncConfig.serverUrl);
  const relayConn = useAppStore((s) => s.relayConn);
  const probeRelay = useAppStore((s) => s.probeRelay);
  const resetProbe = useAppStore((s) => s.resetProbe);
  const setSyncConfig = useAppStore((s) => s.setSyncConfig);

  const [url, setUrl] = useState(savedUrl);
  const [usedAnyway, setUsedAnyway] = useState(false);
  const trimmed = url.trim();
  const valid = isValidServerUrl(url);
  const dirty = trimmed !== savedUrl;
  const testing = relayConn.kind === "testing";
  const ok = relayConn.kind === "ok" && relayConn.normalizedUrl === savedUrl;
  const failed =
    relayConn.kind === "unreachable" ||
    relayConn.kind === "tls-error" ||
    relayConn.kind === "not-a-relay";
  // A saved, unedited address that has not been probed this visit is still good to go.
  const ready = valid && !testing && (ok || usedAnyway || (!dirty && !failed));
  // Not while typing: every address starts out looking like another computer's.
  const unencrypted = (!dirty || ok || failed) && isUnencryptedServerUrl(url);

  const probedThisEdit = useRef(false);
  const pendingPaste = useRef(false);
  const probe = () => {
    if (!valid || testing) return;
    probedThisEdit.current = true;
    void probeRelay(trimmed);
  };
  const settle = () => {
    if (dirty && !probedThisEdit.current) probe();
  };
  useEffect(() => {
    if (pendingPaste.current) {
      pendingPaste.current = false;
      settle();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [url]);

  const handleChange = (v: string) => {
    setUrl(v);
    setUsedAnyway(false);
    probedThisEdit.current = false;
    resetProbe();
  };
  const useAnyway = () => {
    setSyncConfig({ serverUrl: trimmed });
    setUsedAnyway(true);
  };
  const next = () => {
    if (ready) onNext();
    else settle();
  };

  return (
    <div className="flex flex-col">
      <StepIcon>
        <Server />
      </StepIcon>
      <StepHeading title="Connect to your Relay">
        {joining ? (
          "On your other device, open Settings > Sync and choose Add device. It shows the address and email to use here."
        ) : (
          <>
            A Relay is a small server you run that passes changes between your devices.{" "}
            <SelfHostingLink />
          </>
        )}
      </StepHeading>

      <div className="space-y-2">
        <Label htmlFor="wizard-server-url" className="text-xs text-muted-foreground">
          Relay address
        </Label>
        <Input
          id="wizard-server-url"
          autoFocus
          value={url}
          onChange={(e) => handleChange(e.target.value)}
          onBlur={settle}
          onPaste={() => {
            pendingPaste.current = true;
          }}
          onKeyDown={(e) => e.key === "Enter" && next()}
          placeholder="https://sync.example.com"
          className="h-9"
        />
        <div className="min-h-5 text-2xs">
          {testing && (
            <p className="flex items-center gap-1.5 text-muted-foreground">
              <Loader2 className="h-3 w-3 animate-spin motion-reduce:animate-none" />
              Checking…
            </p>
          )}
          {ok && (
            <p
              className="flex items-center gap-1.5 text-muted-foreground"
              title={`Engine v${relayConn.engineVersion} · protocol v${relayConn.protocolVersion}`}
            >
              <Check className="h-3.5 w-3.5 text-foreground" />
              Connected · {relayConn.latencyMs} ms
              {relayConn.versionAdvisory &&
                ` · needs YapStack ${relayConn.versionAdvisory.minClientVersion} or newer`}
            </p>
          )}
          {failed && (
            <div className="space-y-1 rounded-md border border-destructive/30 bg-destructive/5 p-2.5">
              <p className="text-xs font-medium text-destructive">
                {relayConn.kind === "tls-error"
                  ? "Certificate problem"
                  : relayConn.kind === "not-a-relay"
                    ? "That isn't a YapStack Relay"
                    : "Can't reach that Relay"}
              </p>
              <p role="alert" className="break-words text-muted-foreground">
                {describeSyncError(relayConn.raw).reason}
              </p>
              <RawDetails details={relayConn.raw} />
              {!usedAnyway && (
                <button
                  type="button"
                  className="text-muted-foreground underline-offset-2 hover:underline"
                  onClick={useAnyway}
                >
                  Use this address anyway
                </button>
              )}
            </div>
          )}
        </div>
        {unencrypted && (
          <p className="flex items-start gap-1.5 text-2xs text-foreground">
            <ShieldAlert className="mt-px h-3.5 w-3.5 shrink-0" />
            Others on the network can read your sign-in details over http://, so use https:// if
            you can.
          </p>
        )}
      </div>

      <BackNext onBack={onBack} onNext={next} nextDisabled={!valid} busy={testing} />
    </div>
  );
}

// --- Account -----------------------------------------------------------------------

type SignInPhase = "email" | "password" | "recovery" | "salt-mismatch" | "set-password";
type CreatePhase = "credentials" | "recovery" | "confirm";

/**
 * Sign in or create an account on the chosen server, by `path`; a link switches between
 * the two for someone who answered the first question the other way. Sign-in is the two-round login
 * (CRYPTO_SPEC §3.2): email → salt, then password; a salt mismatch for a known device
 * HARD-STOPS (§3.2 C3). "Forgot" pivots to recovery-code entry (§6). Create forces the
 * recovery code to be copied, acknowledged and re-typed before it can finish (§6.1).
 */
function AccountStep({
  path,
  expired,
  onPathChange,
  onBack,
  onSignedIn,
  onRecovered,
  onLockChange,
}: {
  path: SetupPath | "sign-in";
  expired: boolean;
  onPathChange: (path: SetupPath) => void;
  onBack?: () => void;
  onSignedIn: (status: SyncStatus) => Promise<void>;
  onRecovered: (status: SyncStatus) => Promise<void>;
  onLockChange: (locked: boolean) => void;
}) {
  const serverUrl = useAppStore((s) => s.syncConfig.serverUrl);
  const savedEmail = useAppStore((s) => s.syncConfig.email);
  const setSyncStatus = useAppStore((s) => s.setSyncStatus);
  const refreshSyncStatus = useAppStore((s) => s.refreshSyncStatus);

  const reLogin = path === "sign-in";
  const mode = path === "create" ? "create" : "sign-in";
  const [email, setEmail] = useState(path === "create" ? "" : (savedEmail ?? ""));
  const [password, setPassword] = useState("");
  const [confirmPw, setConfirmPw] = useState("");
  const [recoveryCode, setRecoveryCode] = useState("");
  // After a recovery-code sign-in: the status to hand on once the user has (or has
  // declined) setting a new password, and the new-password fields.
  const [recoveredStatus, setRecoveredStatus] = useState<SyncStatus | null>(null);
  const [newPw, setNewPw] = useState("");
  const [newPw2, setNewPw2] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<{ title: string; reason: string; refused?: string } | null>(
    null,
  );

  const [signInPhase, setSignInPhase] = useState<SignInPhase>("email");
  const [createPhase, setCreatePhase] = useState<CreatePhase>("credentials");
  const [result, setResult] = useState<SignupResult | null>(null);
  const [ack, setAck] = useState(false);
  const [copied, setCopied] = useState(false);
  const [confirmEntry, setConfirmEntry] = useState("");

  const emailValid = /.+@.+\..+/.test(email);

  const run = async (failure: string, fn: () => Promise<void>, refused?: string) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError({ title: failure, reason: errorText(e), refused });
    } finally {
      setBusy(false);
    }
  };

  // --- sign in ---
  const begin = () =>
    run("Couldn't start signing in", async () => {
      const res = await syncCommands.loginBegin(serverUrl, email);
      if (res.saltMismatch) {
        // A security signal, not a retryable error — do not proceed.
        setSignInPhase("salt-mismatch");
        return;
      }
      setSignInPhase("password");
    });
  const finish = () =>
    run("Couldn't sign in", async () => {
      const status = await syncCommands.loginFinish(password);
      setSyncStatus(status);
      await onSignedIn(status);
    });
  const recover = () =>
    run("Couldn't sign in with that code", async () => {
      const status = await syncCommands.recover(serverUrl, email, recoveryCode);
      setSyncStatus(status);
      // The forgotten password still works until it is changed; offer that now, while
      // the relay's 15-minute recovery window waives the current-password check.
      setRecoveredStatus(status);
      await onRecovered(status);
      setSignInPhase("set-password");
    }, "The email or recovery code is wrong.");
  // The server was set up again from nothing: forget what this device knew, then sign in.
  const forgetAndBegin = () =>
    run("Couldn't start signing in", async () => {
      await syncCommands.forgetAccount(serverUrl, email);
      const res = await syncCommands.loginBegin(serverUrl, email);
      setSignInPhase(res.saltMismatch ? "salt-mismatch" : "password");
    });
  // The person says the server was restored: take the list the sign-in was refused for.
  const acceptDeviceList = (bringBackRemoved: boolean) =>
    run("Couldn't sign in", async () => {
      await syncCommands.acceptDeviceList(bringBackRemoved);
      if (signInPhase === "recovery") {
        const status = await syncCommands.recover(serverUrl, email, recoveryCode);
        setSyncStatus(status);
        setRecoveredStatus(status);
        await onRecovered(status);
        setSignInPhase("set-password");
      } else {
        const status = await syncCommands.loginFinish(password);
        setSyncStatus(status);
        await onSignedIn(status);
      }
    });
  const newPwValid = newPw.length >= 8 && newPw === newPw2;
  const closed = useRef(false);
  useEffect(() => {
    closed.current = false;
    return () => {
      closed.current = true;
    };
  }, []);
  const setNewPassword = () =>
    run("Couldn't change your password", async () => {
      try {
        await syncCommands.changePassword(null, newPw);
      } catch (e) {
        // With setup closed, only a message can say that the old password still counts.
        if (closed.current) {
          toast.error("Couldn't change your password", {
            description: describeSyncError(errorText(e)).reason,
          });
        }
        throw e;
      }
      toast.success("Password changed.");
      if (recoveredStatus) await onSignedIn(recoveredStatus);
    });
  const keepOldPassword = () =>
    run("Couldn't continue", async () => {
      if (recoveredStatus) await onSignedIn(recoveredStatus);
    });

  // --- create ---
  const passwordLongEnough = password.length >= 8;
  const passwordsMatch = password === confirmPw;
  const credentialsValid = emailValid && passwordLongEnough && passwordsMatch;
  const create = () =>
    run("Couldn't create the account", async () => {
      const res = await syncCommands.signup({ serverUrl, email, password });
      setResult(res);
      setCreatePhase("recovery");
      onLockChange(true);
    });
  const copy = async () => {
    if (!result) return;
    try {
      await navigator.clipboard.writeText(result.recoveryCode);
      setCopied(true);
    } catch {
      toast.error("Couldn't copy. Write it down instead.");
    }
  };
  const confirmMatches =
    !!result && normalizeCode(confirmEntry) === normalizeCode(result.recoveryCode);
  const finishCreate = () =>
    run("Couldn't finish", async () => {
      await refreshSyncStatus();
      onLockChange(false);
      const status = useAppStore.getState().syncStatus;
      if (status) await onSignedIn(status);
    });

  // --- render ---
  if (mode === "sign-in" && signInPhase === "set-password") {
    return (
      <div className="flex flex-col">
        <StepIcon>
          <KeyRound />
        </StepIcon>
        <StepHeading title="Set a new password">
          You're back in. Choose a new password, or keep your current one.
        </StepHeading>
        <div className="space-y-3">
          <div className="space-y-1.5">
            <Label htmlFor="wizard-set-password" className="text-xs text-muted-foreground">
              New password
            </Label>
            <Input
              id="wizard-set-password"
              readOnly={busy}
              autoFocus
              type="password"
              autoComplete="new-password"
              value={newPw}
              onChange={(e) => setNewPw(e.target.value)}
              className="h-9"
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="wizard-set-password-2" className="text-xs text-muted-foreground">
              Confirm new password
            </Label>
            <Input
              id="wizard-set-password-2"
              readOnly={busy}
              type="password"
              autoComplete="new-password"
              value={newPw2}
              onChange={(e) => setNewPw2(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && newPwValid && !busy && setNewPassword()}
              className="h-9"
            />
            {newPw && newPw.length < 8 && (
              <p className="text-2xs text-muted-foreground">At least 8 characters.</p>
            )}
            {newPw2 && newPw !== newPw2 && (
              <p className="text-2xs text-destructive">Passwords don't match.</p>
            )}
          </div>
          <ActionError title={error?.title ?? ""} reason={error?.reason ?? null} />
        </div>
        <div className="mt-auto space-y-2 pt-4">
          <Button className="w-full" disabled={!newPwValid || busy} onClick={setNewPassword}>
            {busy && <Loader2 className="h-4 w-4 animate-spin motion-reduce:animate-none" />}
            Change password
          </Button>
          <Button variant="ghost" className="w-full" disabled={busy} onClick={keepOldPassword}>
            Keep my current password
          </Button>
        </div>
      </div>
    );
  }

  if (mode === "sign-in" && signInPhase === "salt-mismatch") {
    return (
      <div className="flex flex-col">
        <StepIcon>
          <ShieldAlert />
        </StepIcon>
        <StepHeading title="Stopped for your safety">
          The Relay returned a different encryption salt than this device has
          seen before for this account. That can mean a compromised or
          misconfigured Relay. Don't enter your password — check the Relay
          address and contact whoever runs it.
        </StepHeading>
        <div className="space-y-2">
          <Button variant="outline" className="w-full" onClick={() => setSignInPhase("email")}>
            Back
          </Button>
          <ForgetAccount busy={busy} onForget={forgetAndBegin} />
          <ActionError title={error?.title ?? ""} reason={error?.reason ?? null} />
        </div>
      </div>
    );
  }

  if (mode === "create" && createPhase === "recovery" && result) {
    return (
      <div className="flex flex-col">
        <StepIcon>
          <KeyRound />
        </StepIcon>
        <StepHeading title="Save your recovery code">
          This is the only way back in if you forget your password. There is no
          reset.
        </StepHeading>
        <div className="space-y-3">
          <CodeBlock label="Recovery code" code={formatRecoveryCode(result.recoveryCode)} />
          <Button variant="outline" size="sm" className="w-full" onClick={copy}>
            {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
            {copied ? "Copied" : "Copy recovery code"}
          </Button>
          <label className="flex items-start gap-2 text-xs">
            <input
              type="checkbox"
              checked={ack}
              onChange={(e) => setAck(e.target.checked)}
              className="mt-0.5"
            />
            <span>
              I've saved this somewhere safe and offline. I understand it can't be
              shown again.
            </span>
          </label>
        </div>
        <div className="mt-auto pt-4">
          <Button className="w-full" disabled={!ack} onClick={() => setCreatePhase("confirm")}>
            Continue
            <ChevronRight className="ml-1.5 h-4 w-4" />
          </Button>
        </div>
      </div>
    );
  }

  if (mode === "create" && createPhase === "confirm" && result) {
    return (
      <div className="flex flex-col">
        <StepIcon>
          <KeyRound />
        </StepIcon>
        <StepHeading title="Type it back to confirm" />
        <div className="space-y-2">
          <Input
            autoFocus
            placeholder="AAAA-BBBB-CCCC-DDDD-EEEE-FFFF-GGGG-HHHH"
            value={confirmEntry}
            onChange={(e) => setConfirmEntry(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && confirmMatches && finishCreate()}
            className="h-9 font-mono"
          />
          {confirmEntry && !confirmMatches && (
            <p className="text-2xs text-destructive">
              That doesn't match. Check the code and try again.
            </p>
          )}
        </div>
        <BackNext
          onBack={() => setCreatePhase("recovery")}
          onNext={finishCreate}
          nextLabel="Finish"
          nextDisabled={!confirmMatches}
          busy={busy}
        />
      </div>
    );
  }

  return (
    <div className="flex flex-col">
      <StepIcon>
        <ShieldCheck />
      </StepIcon>
      <StepHeading
        title={reLogin ? "Sign in again" : mode === "create" ? "Create your account" : "Sign in"}
      >
        {reLogin
          ? expired && "Your sign-in expired. Enter your password to keep syncing."
          : mode === "create"
            ? "You'll use it to add your other devices."
            : "Use the same account as on your other device."}
      </StepHeading>

      {mode === "sign-in" ? (
        <div className="space-y-3">
          {signInPhase === "email" && (
            <div className="space-y-1.5">
              <Label htmlFor="wizard-email" className="text-xs text-muted-foreground">
                Email
              </Label>
              <Input
                id="wizard-email"
                autoFocus
                type="email"
                autoComplete="username"
                value={email}
                disabled={reLogin}
                onChange={(e) => setEmail(e.target.value)}
                onKeyDown={(e) => e.key === "Enter" && emailValid && begin()}
                className="h-9"
              />
            </div>
          )}
          {signInPhase === "password" && (
            <div className="space-y-1.5">
              <Label htmlFor="wizard-password" className="text-xs text-muted-foreground">
                Password for {email}
              </Label>
              <Input
                id="wizard-password"
                autoFocus
                type="password"
                autoComplete="current-password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                onKeyDown={(e) => e.key === "Enter" && password && finish()}
                className="h-9"
              />
              <button
                type="button"
                className="text-2xs text-muted-foreground underline-offset-2 hover:underline"
                onClick={() => {
                  setSignInPhase("recovery");
                  setError(null);
                }}
              >
                Forgot your password? Use your recovery code
              </button>
            </div>
          )}
          {signInPhase === "recovery" && (
            <div className="space-y-1.5">
              <Label htmlFor="wizard-recovery" className="text-xs text-muted-foreground">
                Recovery code
              </Label>
              <Input
                id="wizard-recovery"
                autoFocus
                placeholder="AAAA-BBBB-CCCC-DDDD-EEEE-FFFF-GGGG-HHHH"
                value={recoveryCode}
                onChange={(e) => setRecoveryCode(e.target.value)}
                onKeyDown={(e) =>
                  e.key === "Enter" && isValidRecoveryCode(recoveryCode) && recover()
                }
                className="h-9 font-mono"
              />
              <p className="text-2xs text-muted-foreground">
                The newest recovery code you saved. Your password stays the same
                afterwards.
              </p>
            </div>
          )}
          <ActionError
            title={error?.title ?? ""}
            reason={error?.reason ?? null}
            refused={error?.refused}
          />
          <DeviceListRefused
            error={error?.reason ?? null}
            busy={busy}
            onAccept={acceptDeviceList}
          />
        </div>
      ) : (
        <div className="space-y-3">
          <div className="space-y-1.5">
            <Label htmlFor="wizard-new-email" className="text-xs text-muted-foreground">
              Email
            </Label>
            <Input
              id="wizard-new-email"
              autoFocus
              type="email"
              autoComplete="username"
              value={email}
              onChange={(e) => setEmail(e.target.value)}
              className="h-9"
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="wizard-new-password" className="text-xs text-muted-foreground">
              Password
            </Label>
            <Input
              id="wizard-new-password"
              type="password"
              autoComplete="new-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              className="h-9"
            />
            <p
              className={`text-2xs ${
                password && !passwordLongEnough ? "text-destructive" : "text-muted-foreground"
              }`}
            >
              At least 8 characters.
            </p>
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="wizard-confirm-password" className="text-xs text-muted-foreground">
              Confirm password
            </Label>
            <Input
              id="wizard-confirm-password"
              type="password"
              autoComplete="new-password"
              value={confirmPw}
              onChange={(e) => setConfirmPw(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && credentialsValid && create()}
              className="h-9"
            />
            {confirmPw && !passwordsMatch && (
              <p className="text-2xs text-destructive">Passwords don't match.</p>
            )}
          </div>
          <ActionError
            title={error?.title ?? ""}
            reason={error?.reason ?? null}
            refused={error?.refused}
          />
        </div>
      )}

      {mode === "sign-in" && signInPhase === "email" && (
        <BackNext onBack={onBack} onNext={begin} nextDisabled={!emailValid} busy={busy} />
      )}
      {mode === "sign-in" && signInPhase === "password" && (
        <BackNext
          onBack={() => setSignInPhase("email")}
          onNext={finish}
          nextLabel="Sign in"
          nextDisabled={!password}
          busy={busy}
        />
      )}
      {mode === "sign-in" && signInPhase === "recovery" && (
        <BackNext
          onBack={() => setSignInPhase("password")}
          onNext={recover}
          nextLabel="Recover"
          nextDisabled={!isValidRecoveryCode(recoveryCode)}
          busy={busy}
        />
      )}
      {mode === "create" && (
        <BackNext
          onBack={onBack}
          onNext={create}
          nextLabel="Create account"
          nextDisabled={!credentialsValid}
          busy={busy}
        />
      )}
      {!reLogin && (mode === "create" || signInPhase === "email") && (
        <p className="mt-4 text-center text-xs/4 text-muted-foreground">
          {mode === "create" ? "Already have an account?" : "Don't have an account?"}{" "}
          <button
            type="button"
            disabled={busy}
            className="rounded-sm text-foreground underline underline-offset-2 outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
            onClick={() => onPathChange(mode === "create" ? "join" : "create")}
          >
            {mode === "create" ? "Sign in" : "Create one"}
          </button>
        </p>
      )}
    </div>
  );
}

/** Signing in again helps where the Relay turned this device's sign-in down, and where the text
 *  says so. */
function needsSignIn(raw: string): boolean {
  const { kind } = describeSyncError(raw);
  return kind === "expired" || kind === "auth" || kind === "sign-in";
}

// --- Approval ----------------------------------------------------------------------

/**
 * The joining device's side of the approval ceremony (§7.5). Until the Relay has listed this
 * device it only says that it's checking. Shows this device's code
 * and the security code the approver's dialog shows (§7.5.4), names the device that can
 * approve, and polls until the approval lands.
 */
function ApprovalStep({
  devices,
  onApproved,
  onSignInAgain,
  onCancel,
}: {
  devices: KnownDevices;
  onApproved: () => void;
  onSignInAgain: () => void;
  onCancel: () => void;
}) {
  const syncStatus = useAppStore((s) => s.syncStatus);
  const refreshSyncStatus = useAppStore((s) => s.refreshSyncStatus);

  // Only the Relay's list says so. While it can't be read the list is empty, which is not an
  // approval.
  const approved = isSelfApproved(syncStatus);
  const waiting = isSelfPending(devices);
  // The check worked and this device isn't on the account, so waiting won't end.
  const notListed =
    !!syncStatus?.email &&
    (!!syncStatus.removed || (!syncStatus.lastError && !syncStatus.roster.some((d) => d.isSelf)));
  const checkFailed = !approved && !isSelfPending(syncStatus) ? syncStatus?.lastError : null;
  useEffect(() => {
    if (approved) {
      onApproved();
      return;
    }
    const id = window.setInterval(() => void refreshSyncStatus(), APPROVAL_POLL_MS);
    return () => window.clearInterval(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [approved, refreshSyncStatus]);

  if (devices.declined) {
    return (
      <div className="flex flex-col">
        <StepIcon>
          <ShieldAlert />
        </StepIcon>
        <StepHeading title="Your request was declined on another device" />
        <p role="alert" className="text-sm text-pretty text-muted-foreground">
          Asking again needs your password.
        </p>
        <div className="mt-auto flex gap-2 pt-4">
          <Button variant="outline" className="flex-1" onClick={onCancel}>
            Close
          </Button>
          <Button className="flex-1" onClick={onSignInAgain}>
            Ask again
          </Button>
        </div>
      </div>
    );
  }

  if (notListed) {
    return (
      <div className="flex flex-col">
        <StepIcon>
          <Hourglass />
        </StepIcon>
        <StepHeading title="Can't finish setup" />
        <p role="alert" className="text-sm text-pretty text-muted-foreground">
          Your Relay doesn't list this device. Sign in again.
        </p>
        <div className="mt-auto flex gap-2 pt-4">
          <Button variant="outline" className="flex-1" onClick={onCancel}>
            Close
          </Button>
          <Button className="flex-1" onClick={onSignInAgain}>
            Sign in again
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-col">
      <StepIcon>
        <Hourglass />
      </StepIcon>
      <StepHeading title={waiting ? "Approve this device" : "Checking this device"}>
        {waiting
          ? approvalInstruction(devices)
          : "Sync can be turned on once your Relay confirms this device is approved."}
      </StepHeading>
      <div className="space-y-3">
        {waiting && (
          <>
            <CodeBlock
              label="This device"
              code={
                syncStatus?.deviceFingerprint
                  ? formatFingerprint(syncStatus.deviceFingerprint)
                  : "—"
              }
              footnote={formatSecurityCode(
                syncStatus?.rosterFingerprint ?? null,
                syncStatus?.vaultKeyEpoch ?? null,
              )}
            />
            <p className="text-xs/4 text-muted-foreground">
              The other device shows the same codes. If either differs, don't approve.
            </p>
          </>
        )}
        {checkFailed ? (
          <ActionError title="Couldn't check for the approval" reason={checkFailed} />
        ) : (
          <p className="flex items-center gap-1.5 text-xs/4 text-muted-foreground">
            <Loader2 className="size-3 animate-spin motion-reduce:animate-none" aria-hidden />
            {waiting ? "This continues by itself once it's approved." : "Asking your Relay."}
          </p>
        )}
      </div>
      <div className="mt-auto flex gap-2 pt-4">
        <Button variant="outline" className="flex-1" onClick={onCancel}>
          Finish later
        </Button>
        {checkFailed && needsSignIn(checkFailed) && (
          <Button className="flex-1" onClick={onSignInAgain}>
            Sign in again
          </Button>
        )}
      </div>
    </div>
  );
}

// --- Turn on -----------------------------------------------------------------------

function TurnOnStep({
  devices,
  initialError,
  onSignInAgain,
  onDone,
}: {
  devices: KnownDevices;
  initialError: string | null;
  onSignInAgain: () => void;
  onDone: () => void;
}) {
  const setSyncStatus = useAppStore((s) => s.setSyncStatus);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(initialError);

  // Turning on sync is what switches accounts, so it waits until this is known.
  const [checking, setChecking] = useState(true);
  const [notice, setNotice] = useState<string | null>(null);
  useEffect(() => {
    let current = true;
    syncCommands
      .accountSwitch()
      .then((change) => current && setNotice(recordingsLeftNotice(change)))
      .catch((e) => {
        console.warn("[sync] couldn't check for an account switch", e);
        if (current) setNotice(SWITCH_UNKNOWN_NOTICE);
      })
      .finally(() => current && setChecking(false));
    return () => {
      current = false;
    };
  }, []);

  const hasPeers = devices.roster.some((d) => !d.isSelf && !d.pending);

  const enable = async () => {
    setBusy(true);
    setError(null);
    try {
      const status = await syncCommands.enable();
      setSyncStatus(status);
      onDone();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-col">
      <StepIcon>
        <ShieldCheck />
      </StepIcon>
      <StepHeading title="Turn on sync">
        {hasPeers
          ? "Notes and recordings from your other devices download here, and anything already on this device is merged in."
          : "This library is uploaded to your Relay."}{" "}
        A full backup of your library is kept first.
      </StepHeading>
      {notice && <Notice tone="neutral" title={notice} />}
      <ActionError title="Couldn't turn on sync" reason={error} />
      <div className="mt-auto space-y-2 pt-4">
        {error && !busy && needsSignIn(error) && (
          <Button variant="outline" className="w-full" onClick={onSignInAgain}>
            Sign in again
          </Button>
        )}
        <Button className="w-full" onClick={enable} disabled={busy || checking}>
          {busy ? (
            <>
              <Loader2 className="mr-1.5 h-4 w-4 animate-spin motion-reduce:animate-none" />
              Preparing your library…
            </>
          ) : (
            "Turn on sync"
          )}
        </Button>
      </div>
    </div>
  );
}

// --- Done --------------------------------------------------------------------------

function DoneStep({ reLogin, onDone }: { reLogin: boolean; onDone: () => void }) {
  const syncStatus = useAppStore((s) => s.syncStatus);
  const peers = (syncStatus?.roster ?? []).filter((d) => !d.isSelf && !d.pending).length;
  return (
    <div className="flex flex-col items-center text-center">
      <div className="mb-4 flex h-12 w-12 items-center justify-center rounded-full bg-primary/10">
        <Check className="h-6 w-6 text-primary" />
      </div>
      <StepHeading title={reLogin ? "You're signed in" : "Sync is on"}>
        {reLogin
          ? "Syncing picks up where it left off."
          : peers > 0
            ? `This device now keeps in step with your ${peers === 1 ? "other device" : `${peers} other devices`}.`
            : "Choose Add device on the Sync page to add another."}
      </StepHeading>
      <Button className="w-full" onClick={onDone}>
        Done
      </Button>
    </div>
  );
}
