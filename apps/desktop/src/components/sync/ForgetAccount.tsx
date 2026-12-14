import { useState } from "react";
import { Button } from "@/components/ui/button";

/** The way past "Stopped for your safety" when the person knows the server was set up again
 *  from nothing. Forgetting clears what this device remembers about the account here, so the
 *  next sign-in trusts what the server sends. */
export function ForgetAccount({
  busy,
  onForget,
}: {
  busy: boolean;
  onForget: () => void;
}) {
  const [asked, setAsked] = useState(false);
  if (!asked) {
    return (
      <Button variant="ghost" className="w-full" disabled={busy} onClick={() => setAsked(true)}>
        The server was set up again
      </Button>
    );
  }
  return (
    <div className="space-y-2 rounded-md border p-3 text-xs text-muted-foreground">
      <p>
        Only if whoever runs it set it up again from nothing. This device then forgets what it
        remembers about this account here, including the salt and the device list, and the next
        sign-in trusts what the server sends. Your notes on this device stay.
      </p>
      <div className="flex gap-2">
        <Button size="sm" variant="destructive" disabled={busy} onClick={onForget}>
          Forget this account on this device
        </Button>
        <Button size="sm" variant="ghost" disabled={busy} onClick={() => setAsked(false)}>
          Cancel
        </Button>
      </div>
    </div>
  );
}
