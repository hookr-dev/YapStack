import {
  commands,
  type AgentAccess,
  type AgentActivity,
  type AgentClient,
  type AgentRequest,
  type AgentSnippet,
  type AgentView,
  type HandshakeVerdict,
} from "./tauri";

export type {
  AgentAccess,
  AgentActivity,
  AgentClient,
  AgentRequest,
  AgentSnippet,
  AgentView,
  HandshakeVerdict,
};

type Result<T> =
  { status: "ok"; data: T } | { status: "error"; error: { message: string } };

function unwrap<T>(res: Result<T>): T {
  if (res.status === "ok") return res.data;
  throw new Error(res.error.message);
}

export const getAgentAccess = async () =>
  unwrap(await commands.getAgentAccess());
export const setAgentAccessEnabled = async (enabled: boolean) =>
  unwrap(await commands.setAgentAccessEnabled(enabled));
/** `client` null sets the default view; `view` null returns an app to it. */
export const setAgentView = async (
  client: AgentClient | null,
  view: AgentView | null,
) => unwrap(await commands.setAgentView(client, view));
export const getAgentSnippet = async (client: AgentClient) =>
  unwrap(await commands.getAgentSnippet(client));
export const testAgentConnection = async (client: AgentClient) =>
  unwrap(await commands.testAgentConnection(client));
export const getAgentActivity = async () =>
  unwrap(await commands.getAgentActivity());
export const clearAgentActivity = async () =>
  unwrap(await commands.clearAgentActivity());

export interface ClientInfo {
  id: AgentClient;
  name: string;
  /** Where the person pastes the setup text. */
  pasteInto: string;
}

/** The apps shown first, then the rest behind "more apps", then Other. */
export const PRIMARY_CLIENTS: ClientInfo[] = [
  { id: "claude-code", name: "Claude Code", pasteInto: "Paste in a terminal" },
  { id: "codex", name: "Codex", pasteInto: "Paste into ~/.codex/config.toml" },
  { id: "cursor", name: "Cursor", pasteInto: "Paste into ~/.cursor/mcp.json" },
];

export const MORE_CLIENTS: ClientInfo[] = [
  {
    id: "claude-desktop",
    name: "Claude Desktop",
    pasteInto:
      "Paste into its config file (Settings → Developer → Edit Config)",
  },
  { id: "vscode", name: "VS Code", pasteInto: "Paste into .vscode/mcp.json" },
  {
    id: "windsurf",
    name: "Windsurf",
    pasteInto: "Paste into ~/.codeium/windsurf/mcp_config.json",
  },
  {
    id: "gemini-cli",
    name: "Gemini CLI",
    pasteInto: "Paste into ~/.gemini/settings.json",
  },
];

export const OTHER_CLIENT: ClientInfo = {
  id: "other",
  name: "Other app",
  pasteInto: "A generic MCP server entry, for any app that takes one",
};

const CLIENT_NAMES = new Map<string, string>(
  [...PRIMARY_CLIENTS, ...MORE_CLIENTS, OTHER_CLIENT].map((c) => [
    c.id,
    c.name,
  ]),
);

/** Activity names any id the server logged; unknown ids read as Other app. */
export function clientName(id: string): string {
  return CLIENT_NAMES.get(id) ?? OTHER_CLIENT.name;
}

const TOOL_ACTIONS: Record<string, string> = {
  yapstack_status: "checked the library status",
  list_sessions: "listed sessions",
  search_library: "searched the library",
  get_transcript: "read a transcript",
  get_notes: "read notes",
  list_dictations: "listed dictations",
};

/** "searched the library · 4 results", without the query or any content. */
export function describeRequest(r: AgentRequest): string {
  const action =
    r.kind === "tool"
      ? (TOOL_ACTIONS[r.name] ?? "used a tool")
      : r.kind === "prompt"
        ? `used the ${r.name} prompt`
        : "read a library page";
  if (!r.ok) return `${action} · failed`;
  return `${action} · ${r.results} ${r.results === 1 ? "result" : "results"}`;
}

/** "meetings, notes and dictations" for the kinds a view includes. */
export function describeKinds(view: AgentView): string {
  const kinds = [
    view.transcripts && "transcripts",
    view.notes && "notes",
    view.dictations && "dictations",
  ].filter((k): k is string => Boolean(k));
  return kinds.length > 1
    ? `${kinds.slice(0, -1).join(", ")} and ${kinds[kinds.length - 1]}`
    : kinds[0];
}

export function describeVerdict(v: HandshakeVerdict, view: AgentView): string {
  switch (v.verdict) {
    case "answers":
      return `Answers · ${v.tools} tools · sees ${describeKinds(view)}`;
    case "accessOff":
      return "Answers, but agent access is off";
    case "missing":
      return `YapStack's agent server is missing at ${v.path}`;
    case "exited":
      return `Exited${v.code === null ? "" : ` (code ${v.code})`}${v.stderr ? `: ${v.stderr}` : ""}`;
    case "notYapStack":
      return "Not a YapStack server";
    case "noAnswer":
      return "No answer within 5 seconds";
  }
}

/** The view an app actually gets: its own, or the default. */
export function viewFor(access: AgentAccess, client: AgentClient): AgentView {
  return (
    access.clients.find((c) => c.client === client)?.view ?? access.defaultView
  );
}
