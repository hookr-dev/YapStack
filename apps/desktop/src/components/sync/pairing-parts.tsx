import type { ReactNode } from "react";
import { AlertTriangle } from "lucide-react";

/** The same words as the password sign-in's warning (CRYPTO_SPEC §15.3). */
export const PLAIN_HTTP_WARNING =
  "Others on the network can read your sign-in details over http://, so use https:// if you can.";

/** How often a pairing screen asks where its side is. */
export const PAIRING_POLL_MS = 1000;

/**
 * The four digits both computers show. They are set the same way on both, large and in
 * tabular figures, so they are easy to compare across the two screens.
 */
export function PairingNumber({ number, label }: { number: string; label: ReactNode }) {
  return (
    <div className="rounded-lg border bg-muted/40 px-3 py-4 text-center">
      <p className="mb-1.5 text-2xs text-muted-foreground">{label}</p>
      <p
        className="font-mono text-3xl font-semibold tracking-wider tabular-nums select-text"
        // Screen readers read the digits one by one.
        aria-label={number.split("").join(" ")}
      >
        {number}
      </p>
    </div>
  );
}

/** The Relay a pairing goes through, as the other computer will show it. */
export function PairingRelay({ relay, plainHttp }: { relay: string; plainHttp: boolean }) {
  return (
    <div className="space-y-1.5 text-xs/4">
      <p className="text-muted-foreground">
        Relay <span className="font-mono break-all text-foreground select-text">{relay}</span>
      </p>
      {plainHttp && (
        <p className="flex gap-1.5 text-foreground">
          <AlertTriangle className="mt-px size-3.5 shrink-0" aria-hidden />
          {PLAIN_HTTP_WARNING}
        </p>
      )}
    </div>
  );
}
