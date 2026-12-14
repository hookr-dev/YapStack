import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { Copy, Fingerprint, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useAppStore } from "@/stores/appStore";
import { syncCommands, type IdentityCheck, type TrustedPairing } from "@/lib/sync";
import { ActionError } from "./ConfirmAction";
import { errorText } from "./sync-page";
import { PAIRING_POLL_MS, PairingNumber, PairingRelay } from "./pairing-parts";
import { formatSecondsLeft } from "./pairing-text";

/** Where to paste the code on the new computer. */
export const PASTE_HINT = "On the new computer, open Settings > Sync, choose “Yes, with a code” and paste it.";

/**
 * The trusted computer's side of pairing (CRYPTO_SPEC §15.4): a one-time code, the number the
 * new computer shows, a check that it's you (PD1), then the device is added. It polls the
 * pairing's state, and stops the pairing when it's closed before the device was added.
 */
export function PairDevice({
  removeDevice,
}: {
  /** "Remove device" for the device just added, when setup didn't finish on it (step 13). */
  removeDevice?: (fingerprint: string) => ReactNode;
} = {}) {
  const refreshSyncStatus = useAppStore((s) => s.refreshSyncStatus);
  const [state, setState] = useState<TrustedPairing | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const stateRef = useRef(state);
  stateRef.current = state;

  // Ask where the pairing is while one is open.
  const open = state !== null && state.phase !== "stopped" && state.phase !== "otherAccount";
  const finished = state?.phase === "added" && (state.finished || state.notFinished);
  useEffect(() => {
    if (!open || finished) return;
    const id = window.setInterval(() => {
      void syncCommands
        .pairStatus()
        .then((next) => {
          if (next) setState(next);
        })
        .catch(() => {});
    }, PAIRING_POLL_MS);
    return () => window.clearInterval(id);
  }, [open, finished]);

  // A device that was added shows in the list.
  const added = state?.phase === "added";
  useEffect(() => {
    if (added) void refreshSyncStatus();
  }, [added, refreshSyncStatus]);

  // Closing before the device was added stops the pairing.
  useEffect(
    () => () => {
      const last = stateRef.current;
      if (last && last.phase !== "added") void syncCommands.pairCancel();
    },
    [],
  );

  const run = async (action: () => Promise<TrustedPairing>) => {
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
  const start = () => run(syncCommands.pairStart);

  if (!state || state.phase === "stopped" || state.phase === "otherAccount") {
    return (
      <div className="space-y-4">
        {state?.phase === "stopped" && <p className="text-sm text-pretty">{state.reason}</p>}
        {state?.phase === "otherAccount" && (
          <p className="text-sm text-pretty">
            That device belongs to another account on this Relay, so it wasn't added.
          </p>
        )}
        {!state && (
          <p className="text-sm text-pretty text-muted-foreground">
            Make a code here and paste it on the new computer. It then shows a number to type
            here.
          </p>
        )}
        <ActionError title="Couldn't make a code" reason={error} />
        <Button className="w-full" disabled={busy} onClick={() => void start()}>
          {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
          {state ? "Make a new code" : "Make a code"}
        </Button>
      </div>
    );
  }

  switch (state.phase) {
    case "showing":
      return <ShowCode state={state} />;
    case "comparing":
      return (
        <CompareNumber
          busy={busy}
          error={error}
          onSubmit={(number) => void run(() => syncCommands.pairCompare(number))}
        />
      );
    case "checking":
      return (
        <CheckIdentity
          name={state.name}
          busy={busy}
          error={error}
          onBiometrics={() => void run(syncCommands.pairAddWithBiometrics)}
          onPassword={(password) => void run(() => syncCommands.pairAddWithPassword(password))}
        />
      );
    case "adding":
      return (
        <p className="flex items-center gap-2 text-sm">
          <Loader2 className="size-4 animate-spin motion-reduce:animate-none" aria-hidden />
          <span className="min-w-0 break-words">
            Adding <bdi>{state.name}</bdi>
          </span>
        </p>
      );
    case "added":
      if (state.notFinished) {
        return (
          <div className="space-y-4">
            <p className="text-sm text-pretty" role="status">
              Setup didn't finish on <bdi className="font-semibold break-words">{state.name}</bdi>.
              It's on your device list with the number{" "}
              <span className="font-semibold tabular-nums">{state.number}</span>.
            </p>
            <ActionError title="Couldn't make a code" reason={error} />
            <div className="flex gap-2">
              <Button className="flex-1" disabled={busy} onClick={() => void start()}>
                {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
                Pair again
              </Button>
              {removeDevice?.(state.fingerprint)}
            </div>
          </div>
        );
      }
      return (
        <div className="space-y-4">
          <p className="text-sm text-pretty" role="status">
            <bdi className="font-semibold break-words">{state.name}</bdi> was added with the
            number <span className="font-semibold tabular-nums">{state.number}</span>.
          </p>
          <PairingNumber
            number={state.number}
            label={
              <>
                Number for <bdi>{state.name}</bdi>
              </>
            }
          />
          <p className="text-xs/4 text-pretty text-muted-foreground">
            {state.finished
              ? "It's set up. The number stays beside it under Devices."
              : "Finish on the new computer. It asks whether this list shows it with this number."}
          </p>
        </div>
      );
  }
}

function ShowCode({ state }: { state: Extract<TrustedPairing, { phase: "showing" }> }) {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(state.code);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  };
  return (
    <div className="space-y-4">
      <p className="text-sm text-pretty">{PASTE_HINT}</p>
      <div className="rounded-lg border bg-muted/40 p-3">
        <p className="mb-1.5 text-2xs text-muted-foreground">One-time code</p>
        <p
          className="font-mono text-xs/5 break-all select-all"
          data-pairing-code=""
        >
          {state.code}
        </p>
      </div>
      <div className="flex items-center justify-between gap-3">
        <Button size="compact" variant="secondary" onClick={() => void copy()}>
          <Copy aria-hidden />
          {copied ? "Copied" : "Copy code"}
        </Button>
        <p className="text-xs text-muted-foreground tabular-nums">
          Works once, for {formatSecondsLeft(state.secondsLeft)}
        </p>
      </div>
      <PairingRelay relay={state.relay} plainHttp={state.plainHttp} />
    </div>
  );
}

function CompareNumber({
  busy,
  error,
  onSubmit,
}: {
  busy: boolean;
  error: string | null;
  onSubmit: (number: string) => void;
}) {
  const [number, setNumber] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (number.length === 4) onSubmit(number);
  };
  return (
    <form className="space-y-4" onSubmit={submit}>
      <div className="space-y-1.5">
        <Label htmlFor="pair-number">The number on the new computer</Label>
        <Input
          id="pair-number"
          autoFocus
          inputMode="numeric"
          autoComplete="off"
          maxLength={4}
          value={number}
          onChange={(e) => setNumber(e.target.value.replace(/\D/g, "").slice(0, 4))}
          className="font-mono text-lg tracking-wider tabular-nums"
        />
        <p className="text-xs/4 text-pretty text-muted-foreground">
          One try. If it shows an error or no number, close this.
        </p>
      </div>
      <ActionError title="Couldn't check the number" reason={error} />
      <Button type="submit" className="w-full" disabled={busy || number.length !== 4}>
        {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
        Continue
      </Button>
    </form>
  );
}

function CheckIdentity({
  name,
  busy,
  error,
  onBiometrics,
  onPassword,
}: {
  name: string;
  busy: boolean;
  error: string | null;
  onBiometrics: () => void;
  onPassword: (password: string) => void;
}) {
  const [check, setCheck] = useState<IdentityCheck | null>(null);
  const [usePassword, setUsePassword] = useState(false);
  const [password, setPassword] = useState("");
  useEffect(() => {
    void syncCommands
      .pairIdentityCheck()
      .then(setCheck)
      .catch(() => setCheck(null));
  }, []);
  const biometrics = !!check?.biometrics && !usePassword;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (password) onPassword(password);
  };
  return (
    <form className="space-y-4" onSubmit={submit}>
      <p className="text-sm text-pretty">
        The numbers match. Check that it's you to add{" "}
        <bdi className="font-semibold break-words">{name}</bdi>.
      </p>
      {biometrics ? (
        <Button type="button" className="w-full" disabled={busy} onClick={onBiometrics}>
          {busy ? (
            <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />
          ) : (
            <Fingerprint aria-hidden />
          )}
          Use your fingerprint
        </Button>
      ) : (
        <>
          <div className="space-y-1.5">
            <Label htmlFor="pair-password">Your account password</Label>
            <Input
              id="pair-password"
              type="password"
              autoFocus
              autoComplete="current-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          </div>
          <Button type="submit" className="w-full" disabled={busy || !password}>
            {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
            Add device
          </Button>
        </>
      )}
      <ActionError title="Couldn't add the device" reason={error} />
      {check?.biometrics && (
        <button
          type="button"
          className="text-xs text-muted-foreground underline-offset-2 hover:underline"
          onClick={() => setUsePassword((v) => !v)}
        >
          {usePassword ? "Use your fingerprint instead" : "Use your account password instead"}
        </button>
      )}
    </form>
  );
}
