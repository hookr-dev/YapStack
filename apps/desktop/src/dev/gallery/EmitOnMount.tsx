import { useEffect } from "react";

/** Runs `run` once mounted. Placed after a component, it fires after that
 *  component's effects have subscribed to events. */
export function EmitOnMount({ run }: { run: () => void }) {
  useEffect(() => {
    run();
  }, [run]);
  return null;
}
