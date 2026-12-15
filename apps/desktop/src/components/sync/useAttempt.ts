import { useState } from "react";
import { errorText } from "./sync-page";

/// Runs a page action once at a time and keeps why it failed until the next try.
export function useAttempt(action: () => Promise<void>) {
  const [busy, setBusy] = useState(false);
  const [reason, setReason] = useState<string | null>(null);
  const run = async () => {
    setBusy(true);
    setReason(null);
    try {
      await action();
    } catch (e) {
      setReason(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return { run: () => void run(), busy, reason };
}
