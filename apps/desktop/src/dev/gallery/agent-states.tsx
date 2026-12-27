import { SettingsPanel } from "@/components/SettingsPanel";
import { TitleBar } from "@/components/TitleBar";
import type { AgentConnections, AgentRequest, AgentView } from "@/lib/agents";
import { EVENTS, emitEvent } from "@/lib/events";
import type { ShellPresence } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { EmitOnMount } from "./EmitOnMount";
import type { GalleryState } from "./states";

const minutesAgo = (n: number) => new Date(Date.now() - n * 60_000).toISOString();

const request = (
  client: string,
  name: string,
  minutes: number,
  rest: Partial<AgentRequest> = {},
): AgentRequest => ({
  at: minutesAgo(minutes),
  client,
  kind: "tool",
  name,
  ok: true,
  results: 3,
  ...rest,
});

const view: AgentView = {
  transcripts: true,
  notes: true,
  dictations: true,
  dictationsSentElsewhere: false,
  rawDictationText: false,
  hiddenFolders: [],
};

const ready: ShellPresence = {
  seq: 1,
  state: "rewind_on",
  title: "Ready",
  detail: null,
  kept: "",
  action: null,
};

function backend(connected: AgentConnections["connected"], presence = ready) {
  return () => ({
    get_shell_presence: presence,
    get_agent_connections: { seq: 1, enabled: true, connected },
    get_agent_access: { enabled: true, defaultView: view, clients: [] },
    get_agent_snippet: { kind: "ready", serverPath: "", text: "" },
    get_agent_activity: {
      recent: [
        request("claude-code", "get_transcript", 0, { results: 1 }),
        request("claude-code", "search_library", 0, { results: 4 }),
        request("cursor", "get_notes", 20, { ok: false, results: 0 }),
        request("claude-code", "list_sessions", 95, { results: 12 }),
        ...Array.from({ length: 40 }, (_, i) => request("claude-code", "get_notes", 100 + i)),
      ],
      clientsThisWeek: ["claude-code", "cursor"],
    },
  });
}

const claude = { client: "claude-code", sessions: 1, lastReadAt: minutesAgo(20) };
const cursor = { client: "cursor", sessions: 2, lastReadAt: null };

/** Repeats inside the label's hold, so the state stays put to look at. */
const reading = (name: string) => (
  <EmitOnMount
    run={() => void emitEvent(EVENTS.AGENT_REQUESTS, [request("claude-code", name, 0)])}
    everyMs={2000}
  />
);

const bar = { width: 760, height: 38, store: () => ({ enginePhase: "ready" as const }) };

/** The title bar's icon for connected AI apps, and Settings › Agents. */
export const AGENT_STATES: GalleryState[] = [
  { ...bar, id: "agents-idle", label: "Connected, idle", commands: backend([claude]), render: () => <TitleBar /> },
  { ...bar, id: "agents-two-idle", label: "Two apps connected, idle", commands: backend([claude, cursor]), render: () => <TitleBar /> },
  ...(["search_library", "get_transcript", "yapstack_status"] as const).map((name) => ({
    ...bar,
    id: `agents-active-${name}`,
    label: `Active: ${name}`,
    commands: backend([{ ...claude, lastReadAt: minutesAgo(0) }]),
    render: () => (
      <>
        <TitleBar />
        {reading(name)}
      </>
    ),
  })),
  {
    ...bar,
    id: "agents-active-narrow",
    label: "Active, narrowest window, collapsed sidebar, long status",
    width: 800,
    commands: backend([claude, cursor], {
      ...ready,
      state: "needs_you",
      title: "Capture stopped",
      detail: "The microphone was disconnected",
    }),
    store: () => ({
      ...bar.store(),
      settings: { ...useAppStore.getState().settings, sidebarCollapsed: true },
    }),
    render: () => (
      <>
        <TitleBar />
        {reading("get_transcript")}
      </>
    ),
  },
  {
    id: "agents-settings",
    label: "Settings, opened from the icon",
    width: 1100,
    height: 900,
    commands: backend([claude, cursor]),
    store: () => ({ settingsRequest: "agent-activity" }),
    render: () => (
      <div className="flex h-screen bg-background text-foreground">
        <SettingsPanel />
      </div>
    ),
  },
];
