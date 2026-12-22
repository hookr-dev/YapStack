import { useEffect, useState } from "react";
import { Bot } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { useAgentConnections } from "@/hooks/useAgentConnections";
import {
  clientName,
  describeAction,
  describeConnection,
  joinNames,
  type ConnectedAgent,
} from "@/lib/agents";
import { EVENTS, listenEvent } from "@/lib/events";
import { cn } from "@/lib/utils";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";

/// How long the label stays after the last request, so a burst reads as one.
const HOLD_MS = 4000;

/// Title-bar icon for the AI apps connected through `yapstack-mcp`: absent
/// when none is, still while they are idle, pulsing beside a short label
/// while one reads. Opens Settings → Agents at Recent activity.
export function AgentIndicator() {
  const agents = useAgentConnections();
  const { label, active } = useAgentAction();
  const navigateTo = useAppStore((s) => s.navigateTo);
  const setSettingsRequest = useAppStore((s) => s.setSettingsRequest);

  if (!agents?.enabled || agents.connected.length === 0) return null;

  const names = joinNames(agents.connected.map((a) => clientName(a.client)));

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        {/* The name leaves the label out, so a screen reader isn't read every request. */}
        <button
          type="button"
          aria-label={`${names} connected. Show recent activity`}
          data-active={active}
          onClick={() => {
            setSettingsRequest("agent-activity");
            navigateTo("settings");
          }}
          className="flex shrink-0 animate-in items-center rounded px-2 py-0.5 text-xs text-muted-foreground transition-colors duration-(--duration-state) ease-(--ease-state) fade-in-0 hover:bg-muted focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none"
        >
          <Bot
            className={cn(
              "size-3 shrink-0 transition-colors duration-(--duration-state) ease-(--ease-state)",
              active && "animate-presence-pulse text-foreground",
            )}
            aria-hidden
          />
          <span
            className={cn(
              "grid transition-[grid-template-columns] duration-(--duration-state) ease-(--ease-state)",
              active ? "grid-cols-[1fr]" : "grid-cols-[0fr]",
            )}
            aria-hidden
          >
            <span className="min-w-0 overflow-hidden whitespace-nowrap">
              <span className="pl-1.5">{label}</span>
            </span>
          </span>
        </button>
      </TooltipTrigger>
      <TooltipContent>
        <ConnectionLines connected={agents.connected} />
      </TooltipContent>
    </Tooltip>
  );
}

/// Mounted when the tooltip opens, so the times are as of then.
function ConnectionLines({ connected }: { connected: ConnectedAgent[] }) {
  const [now] = useState(() => Date.now());
  return connected.map((agent) => (
    <p key={agent.client}>{describeConnection(agent, now)}</p>
  ));
}

/// The latest request in words. The label outlives `active` so it can slide
/// shut with its text in place.
function useAgentAction() {
  const [action, setAction] = useState({ label: "", active: false });

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const unlisten = listenEvent(EVENTS.AGENT_REQUESTS, (requests) => {
      const latest = requests[requests.length - 1];
      if (!latest) return;
      clearTimeout(timer);
      setAction({ label: describeAction(latest), active: true });
      timer = setTimeout(
        () => setAction((shown) => ({ ...shown, active: false })),
        HOLD_MS,
      );
    });
    return () => {
      clearTimeout(timer);
      unlisten.then((fn) => fn());
    };
  }, []);

  return action;
}
