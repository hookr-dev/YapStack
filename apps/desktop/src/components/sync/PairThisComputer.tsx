import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { Link2, Loader2, MonitorCheck } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { useAppStore } from "@/stores/appStore";
import {
  pairingIsOver,
  syncCommands,
  type NewPairing,
  type PairedQuestion,
  type PairedYesRefused,
} from "@/lib/sync";
import { ActionError } from "./ConfirmAction";
import { errorText } from "./sync-page";
import { useAttempt } from "./useAttempt";
import { StepHeading, StepIcon } from "./wizard-parts";
import { PAIRING_POLL_MS, PairingNumber, PairingRelay } from "./pairing-parts";
import { notesSentence } from "./pairing-text";

/** The phases in which this computer is talking to the other one. */
const ACTIVE: NewPairing["phase"][] = ["read", "connecting", "showing"];

/**
 * The new computer's side of pairing (CRYPTO_SPEC §15.4): paste the code, accept the Relay it
 * names, show the number to type on the other computer, then ask the question in step 14.
 * Nothing syncs until the answer is yes. Yes signs this computer in and `onSignedIn` turns
 * sync on; "Not now" closes and the question comes back next time.
 */
export function PairThisComputer({
  onSignedIn,
  onNotNow,
  onBack,
  onUsePassword,
}: {
  onSignedIn: () => Promise<void>;
  onNotNow: () => void;
  /** Back to the setup question, when setup started there. */
  onBack?: () => void;
  /** Sign in with the password instead: the way on with a Relay that doesn't pair. */
  onUsePassword: () => void;
}) {
  const [state, setState] = useState<NewPairing | null>(null);
  const [question, setQuestion] = useState<PairedQuestion | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const stateRef = useRef(state);
  stateRef.current = state;

  // Why it isn't known whether a question waits. Nothing else is offered until it is.
  const [unread, setUnread] = useState<string | null>(null);

  const loadQuestion = useCallback(async () => {
    try {
      const q = await syncCommands.pairedQuestion();
      setQuestion(q);
      setUnread(null);
      return q;
    } catch (e) {
      setUnread(errorText(e));
      return null;
    }
  }, []);

  // A question left waiting comes first; otherwise a pairing still open.
  const resume = useCallback(async () => {
    if (await loadQuestion()) return;
    const open = await syncCommands.pairNewStatus().catch(() => null);
    // A pairing that stopped is over: start fresh, not with its old reason.
    if (pairingIsOver(open)) await syncCommands.pairNewCancel().catch(() => {});
    else setState(open);
  }, [loadQuestion]);
  useEffect(() => {
    void resume().then(() => setLoaded(true));
  }, [resume]);
  const retry = useAttempt(async () => {
    await syncCommands.tryStorageAgain();
    await resume();
  });

  // Ask where the pairing is while it talks to the other computer.
  const phase = state?.phase;
  useEffect(() => {
    if (phase !== "connecting" && phase !== "showing") return;
    const id = window.setInterval(() => {
      void syncCommands
        .pairNewStatus()
        .then((next) => {
          if (next) setState(next);
        })
        .catch(() => {});
    }, PAIRING_POLL_MS);
    return () => window.clearInterval(id);
  }, [phase]);

  // Staged: the question comes next.
  useEffect(() => {
    if (phase === "joined") void loadQuestion();
  }, [phase, loadQuestion]);

  // Closing while it talks to the other computer stops the pairing. Once staged, closing is
  // "Not now".
  useEffect(
    () => () => {
      const last = stateRef.current;
      if (last && ACTIVE.includes(last.phase)) void syncCommands.pairNewCancel();
    },
    [],
  );

  const run = async (action: () => Promise<NewPairing>) => {
    setBusy(true);
    setError(null);
    try {
      setState(await action());
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const startOver = async () => {
    if (state && ACTIVE.includes(state.phase)) await syncCommands.pairNewCancel();
    setState(null);
    setQuestion(null);
    setError(null);
  };

  if (!loaded) return null;

  if (question) {
    return (
      <Question
        question={question}
        onSignedIn={onSignedIn}
        onNotNow={onNotNow}
        onCleared={() => void startOver()}
      />
    );
  }

  if (unread) {
    return (
      <div className="flex flex-col">
        <StepHeading title="Can't check sync" />
        <ActionError title="Couldn't finish" reason={retry.reason ?? unread} />
        <Button className="mt-6 w-full" disabled={retry.busy} onClick={retry.run}>
          {retry.busy && (
            <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />
          )}
          Try again
        </Button>
        {onBack && (
          <Button variant="ghost" className="mt-2 w-full" disabled={retry.busy} onClick={onBack}>
            Back
          </Button>
        )}
      </div>
    );
  }

  switch (state?.phase) {
    case "otherAccount":
      if (state.ownId) {
        return <StartAsNewDevice onStarted={() => void startOver()} />;
      }
      return (
        <PasteCode
          busy={busy}
          error={error}
          stopped="Your other computer couldn't add this one: this computer is already linked to another account on that Relay. It now uses a new id, so make a new code and paste it here."
          onSubmit={(text) => void run(() => syncCommands.pairReadCode(text))}
          onBack={onBack}
          onUsePassword={onUsePassword}
        />
      );
    case undefined:
    case "stopped":
      return (
        <PasteCode
          busy={busy}
          error={error}
          stopped={state?.phase === "stopped" ? state.reason : null}
          onSubmit={(text) => void run(() => syncCommands.pairReadCode(text))}
          onBack={onBack}
          onUsePassword={onUsePassword}
        />
      );
    case "read":
      return (
        <div className="flex flex-col">
          <StepIcon>
            <Link2 />
          </StepIcon>
          <StepHeading title="Is this your Relay?">
            Continue only if it's the one your other computer uses.
          </StepHeading>
          <PairingRelay relay={state.relay} plainHttp={state.plainHttp} />
          <ActionError title="Couldn't connect" reason={error} />
          <div className="mt-6 flex gap-2">
            <Button variant="outline" className="flex-1" disabled={busy} onClick={() => void startOver()}>
              Back
            </Button>
            <Button className="flex-1" disabled={busy} onClick={() => void run(syncCommands.pairAccept)}>
              {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
              Use this Relay
            </Button>
          </div>
        </div>
      );
    case "connecting":
      return (
        <div className="flex flex-col">
          <StepIcon>
            <Loader2 className="animate-spin motion-reduce:animate-none" />
          </StepIcon>
          <StepHeading title="Connecting to your other computer" />
        </div>
      );
    case "showing":
      return (
        <div className="flex flex-col">
          <StepHeading title="Type this number on your other computer" />
          <PairingNumber number={state.number} label="Number" />
          <p className="mt-3 text-xs/4 text-pretty text-muted-foreground">
            This computer shows there as{" "}
            <bdi className="font-medium break-words text-foreground">{state.name}</bdi>.
          </p>
          <Button variant="outline" className="mt-6 w-full" onClick={() => void startOver()}>
            Cancel
          </Button>
        </div>
      );
    case "joined":
      // The question loads.
      return null;
    case "knowsAnotherAccount":
      return (
        <KnowsAnotherAccount
          serverUrl={state.serverUrl}
          email={state.email}
          onForgotten={() => void startOver()}
        />
      );
  }
}

function PasteCode({
  busy,
  error,
  stopped,
  onSubmit,
  onBack,
  onUsePassword,
}: {
  busy: boolean;
  error: string | null;
  stopped: string | null;
  onSubmit: (text: string) => void;
  onBack?: () => void;
  onUsePassword: () => void;
}) {
  const [text, setText] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (text.trim()) onSubmit(text);
  };
  return (
    <form className="flex flex-col" onSubmit={submit}>
      <StepIcon>
        <Link2 />
      </StepIcon>
      <StepHeading title="Paste the code">
        On your other computer, open Settings &gt; Sync, choose Add device and copy the code.
      </StepHeading>
      {stopped && <p className="mb-4 text-sm text-pretty">{stopped}</p>}
      <div className="space-y-1.5">
        <Label htmlFor="pair-code">Code</Label>
        <Textarea
          id="pair-code"
          autoFocus
          spellCheck={false}
          autoComplete="off"
          rows={3}
          value={text}
          onChange={(e) => setText(e.target.value)}
          className="font-mono text-xs break-all"
        />
      </div>
      <ActionError title="Couldn't read the code" reason={error} />
      <div className="mt-6 flex gap-2">
        {onBack && (
          <Button type="button" variant="outline" className="flex-1" disabled={busy} onClick={onBack}>
            Back
          </Button>
        )}
        <Button type="submit" className="flex-1" disabled={busy || !text.trim()}>
          {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
          Continue
        </Button>
      </div>
      <button
        type="button"
        className="mt-4 self-center text-xs text-muted-foreground underline-offset-2 hover:underline"
        onClick={onUsePassword}
      >
        Use the password instead
      </button>
    </form>
  );
}

function Question({
  question,
  onSignedIn,
  onNotNow,
  onCleared,
}: {
  question: PairedQuestion;
  onSignedIn: () => Promise<void>;
  onNotNow: () => void;
  onCleared: () => void;
}) {
  const notes = useAppStore((s) => s.sessions.length);
  const [busy, setBusy] = useState<"yes" | "no" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [gone, setGone] = useState(false);
  const [forgetFirst, setForgetFirst] = useState(false);

  const yes = async () => {
    setBusy("yes");
    setError(null);
    try {
      await syncCommands.pairedYes();
    } catch (e) {
      const refused = yesRefusal(e);
      setError(refused.reason);
      setForgetFirst(refused.forgetFirst);
      // Only an answer that nothing waits means that the question is gone. It stays offline and
      // while the password storage can't be read.
      setGone(await syncCommands.pairedQuestion().then((q) => !q, () => false));
      setBusy(null);
      return;
    }
    try {
      await onSignedIn();
    } finally {
      setBusy(null);
    }
  };
  const no = async () => {
    setBusy("no");
    await syncCommands.pairedNo().catch(() => {});
    setBusy(null);
    onCleared();
  };

  if (gone && forgetFirst) {
    // A new code would stop here too: the account this computer knows goes first.
    return (
      <KnowsAnotherAccount
        serverUrl={question.serverUrl}
        email={question.email}
        onForgotten={onCleared}
      />
    );
  }
  if (gone) {
    return (
      <div className="flex flex-col">
        <StepHeading title="Sync isn't set up here" />
        <ActionError title="Couldn't finish" reason={error} />
        <Button className="mt-6 w-full" onClick={onCleared}>
          Use a new code
        </Button>
      </div>
    );
  }

  return (
    <div className="flex flex-col">
      <StepIcon>
        <MonitorCheck />
      </StepIcon>
      <h2 className="mb-4 text-lg font-semibold text-pretty" tabIndex={-1}>
        Open YapStack on your other computer. Does its device list show{" "}
        <bdi className="break-words">{question.name}</bdi> with this number?
      </h2>
      <PairingNumber number={question.number} label={<bdi>{question.name}</bdi>} />
      <dl className="mt-4 space-y-1 text-xs/4">
        <div className="flex gap-3">
          <dt className="w-14 shrink-0 text-muted-foreground">Relay</dt>
          <dd className="min-w-0 font-mono break-all">{question.relay}</dd>
        </div>
        <div className="flex gap-3">
          <dt className="w-14 shrink-0 text-muted-foreground">Account</dt>
          <dd className="min-w-0 break-all">{question.email}</dd>
        </div>
      </dl>
      <p className="mt-3 text-xs/4 text-pretty text-muted-foreground">{notesSentence(notes)}</p>
      <ActionError title="Couldn't finish" reason={error} />
      <div className="mt-6 space-y-2">
        <Button className="w-full" disabled={busy !== null} onClick={() => void yes()}>
          {busy === "yes" && (
            <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />
          )}
          Yes, start sync
        </Button>
        <div className="flex gap-2">
          <Button
            variant="outline"
            className="flex-1"
            disabled={busy !== null}
            onClick={() => void no()}
          >
            No, it doesn't
          </Button>
          <Button variant="ghost" className="flex-1" disabled={busy !== null} onClick={onNotNow}>
            Not now
          </Button>
        </div>
      </div>
    </div>
  );
}

/** A refused Yes as the backend sends it, or any other error as a plain reason. */
function yesRefusal(e: unknown): PairedYesRefused {
  if (typeof e === "object" && e !== null && "reason" in e) return e as PairedYesRefused;
  return { reason: errorText(e), forgetFirst: false };
}

function StartAsNewDevice({ onStarted }: { onStarted: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const start = async () => {
    setBusy(true);
    setError(null);
    try {
      await syncCommands.pairStartAsNewDevice();
      onStarted();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="flex flex-col">
      <StepHeading title="This computer is known to another account">
        Your other computer couldn't add it, because it's already linked to another account on
        that Relay. Start again as a new device to join this account. It also stays on the
        other account's device list.
      </StepHeading>
      <ActionError title="Couldn't start again" reason={error} />
      <Button className="mt-2 w-full" disabled={busy} onClick={() => void start()}>
        {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
        Start again as a new device
      </Button>
    </div>
  );
}

function KnowsAnotherAccount({
  serverUrl,
  email,
  onForgotten,
}: {
  serverUrl: string;
  email: string;
  onForgotten: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const forget = async () => {
    setBusy(true);
    setError(null);
    try {
      await syncCommands.forgetAccount(serverUrl, email);
      onForgotten();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="flex flex-col">
      <StepHeading title="This computer knows another account">
        It was signed in to a different account for {email} on this Relay, so this one isn't
        set up here.
      </StepHeading>
      <p className="mb-4 text-xs/4 text-pretty text-muted-foreground">
        Forgetting it here changes nothing on the Relay, and your notes stay. Then make a new
        code on your other computer.
      </p>
      <ActionError title="Couldn't forget it" reason={error} />
      <Button variant="destructive" className="mt-2 w-full" disabled={busy} onClick={() => void forget()}>
        Forget that account on this computer
      </Button>
    </div>
  );
}
