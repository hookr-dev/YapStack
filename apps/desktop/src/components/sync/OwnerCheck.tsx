import { useState, type FormEvent, type ReactNode } from "react";
import { Fingerprint, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ActionError } from "./ConfirmAction";

/** Checks that it's the owner (CRYPTO_SPEC PD1): a fingerprint or face where one counts,
 *  otherwise, or when asked, the account password. */
export function OwnerCheck({
  inputId,
  biometrics,
  busy,
  failure,
  error,
  submitLabel,
  onBiometrics,
  onPassword,
  children,
}: {
  inputId: string;
  biometrics: boolean;
  busy: boolean;
  /** Names what didn't happen, above the reason. */
  failure: string;
  error: string | null;
  submitLabel: string;
  onBiometrics: () => void;
  onPassword: (password: string) => void;
  children?: ReactNode;
}) {
  const [usePassword, setUsePassword] = useState(false);
  const [password, setPassword] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (password && !busy) onPassword(password);
  };
  return (
    <form className="space-y-4" onSubmit={submit}>
      {children}
      {biometrics && !usePassword ? (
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
            <Label htmlFor={inputId}>Your account password</Label>
            <Input
              id={inputId}
              type="password"
              autoFocus
              autoComplete="current-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          </div>
          <Button type="submit" className="w-full" disabled={busy || !password}>
            {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
            {submitLabel}
          </Button>
        </>
      )}
      <ActionError title={failure} reason={error} />
      {biometrics && (
        <button
          type="button"
          className="text-xs text-muted-foreground underline-offset-2 hover:underline"
          disabled={busy}
          onClick={() => setUsePassword((v) => !v)}
        >
          {usePassword ? "Use your fingerprint instead" : "Use your account password instead"}
        </button>
      )}
    </form>
  );
}
