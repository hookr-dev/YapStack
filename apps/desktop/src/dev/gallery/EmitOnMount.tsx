import { useEffect } from "react";

/** Runs `run` once mounted, then every `everyMs` if given. Placed after a
 *  component, it fires after that component's effects have subscribed to
 *  events. */
export function EmitOnMount({ run, everyMs }: { run: () => void; everyMs?: number }) {
  useEffect(() => {
    run();
    if (!everyMs) return;
    const timer = setInterval(run, everyMs);
    return () => clearInterval(timer);
  }, [run, everyMs]);
  return null;
}
