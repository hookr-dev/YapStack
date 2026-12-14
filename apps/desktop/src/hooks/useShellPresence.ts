import { useEffect, useState } from "react";
import { commands, type ShellPresence } from "@/lib/tauri";
import { EVENTS, listenEvent } from "@/lib/events";

/**
 * The Rust-derived presence value. Listens first, then reads the current
 * value, and keeps whichever has the highest `seq`, so neither an edge that
 * lands before the getter replies nor a stale getter reply is lost or
 * rolls presence back.
 */
export function useShellPresence(): ShellPresence | null {
  const [presence, setPresence] = useState<ShellPresence | null>(null);

  useEffect(() => {
    let active = true;
    const accept = (next: ShellPresence) => {
      if (!active) return;
      setPresence((prev) => (prev && prev.seq >= next.seq ? prev : next));
    };
    const unlisten = listenEvent(EVENTS.SHELL_PRESENCE, accept);
    unlisten.then(() => commands.getShellPresence()).then(accept);
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, []);

  return presence;
}
