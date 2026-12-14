import { useState } from "react";
import { Button } from "@/components/ui/button";

/** The way past "Stopped for your safety" when the person knows the server was set up again
 *  from nothing. Forgetting stops the salt check for the account here. A new account on the
 *  server is then trusted; the same account is still compared with the saved device list. */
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
        Only if whoever runs it set it up again from nothing. This device then stops checking
        the salt it remembers for this account, and trusts a new account on the server when you
        sign in. If it is the same account after all, its saved device list still counts. Your
        notes on this device stay.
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
