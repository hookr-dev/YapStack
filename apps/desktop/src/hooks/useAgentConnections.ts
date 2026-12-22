import { useEffect, useState } from "react";
import { commands, type AgentConnections } from "@/lib/tauri";
import { EVENTS, listenEvent } from "@/lib/events";

/** The AI apps connected now. Same listen-then-read order as `useShellPresence`,
 *  so neither an early event nor a late reply is lost. */
export function useAgentConnections(): AgentConnections | null {
  const [connections, setConnections] = useState<AgentConnections | null>(null);

  useEffect(() => {
    let active = true;
    const accept = (next: AgentConnections) => {
      if (!active) return;
      setConnections((prev) => (prev && prev.seq >= next.seq ? prev : next));
    };
    const unlisten = listenEvent(EVENTS.AGENT_CONNECTIONS, accept);
    unlisten.then(() => commands.getAgentConnections()).then(accept);
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, []);

  return connections;
}
