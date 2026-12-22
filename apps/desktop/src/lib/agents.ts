import {
  commands,
  type AgentAccess,
  type AgentActivity,
  type AgentClient,
  type AgentConnections,
  type AgentRequest,
  type AgentSnippet,
  type AgentView,
  type ConnectedAgent,
  type HandshakeVerdict,
} from "./tauri";
import { unwrapCommand } from "./command-error";
import type { DbFolder } from "./db";
import { getAncestorIds } from "./folder-tree";

export type {
  AgentAccess,
  AgentActivity,
  AgentClient,
  AgentConnections,
  AgentRequest,
  AgentSnippet,
  AgentView,
  ConnectedAgent,
  HandshakeVerdict,
};

export const getAgentAccess = async () =>
  unwrapCommand(await commands.getAgentAccess());
export const setAgentAccessEnabled = async (enabled: boolean) =>
  unwrapCommand(await commands.setAgentAccessEnabled(enabled));
/** `client` null sets the default view; `view` null returns an app to it. */
export const setAgentView = async (
  client: AgentClient | null,
  view: AgentView | null,
) => unwrapCommand(await commands.setAgentView(client, view));
export const getAgentSnippet = async (client: AgentClient) =>
  unwrapCommand(await commands.getAgentSnippet(client));
export const testAgentConnection = async (client: AgentClient) =>
  unwrapCommand(await commands.testAgentConnection(client));
export const getAgentActivity = async () =>
  unwrapCommand(await commands.getAgentActivity());
export const clearAgentActivity = async () =>
  unwrapCommand(await commands.clearAgentActivity());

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

const TOOL_LABELS: Record<string, string> = {
  yapstack_status: "Checking the library",
  list_sessions: "Listing sessions",
  search_library: "Searching",
  get_transcript: "Reading a transcript",
  get_notes: "Reading notes",
  list_dictations: "Listing dictations",
};

const RESOURCE_LABELS: Record<string, string> = {
  today: "Reading a day",
  day: "Reading a day",
  session: "Reading a session",
  "session/latest": "Reading a session",
  "dictations/recent": "Listing dictations",
  skill: "Reading the guide",
};

/** What a request is doing, for the title bar: "Searching". */
export function describeAction(r: AgentRequest): string {
  switch (r.kind) {
    case "tool":
      return TOOL_LABELS[r.name] ?? "Using a tool";
    case "prompt":
      return "Using a prompt";
    case "resource":
      return RESOURCE_LABELS[r.name] ?? "Reading a page";
  }
}

function timeAgo(at: number, now: number): string {
  const minutes = Math.floor((now - at) / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} hr ago`;
  const days = Math.floor(hours / 24);
  return `${days} ${days === 1 ? "day" : "days"} ago`;
}

/** "Claude Code connected · last read 20 min ago" */
export function describeConnection(agent: ConnectedAgent, now: number): string {
  const connected = `${clientName(agent.client)} connected`;
  return agent.lastReadAt
    ? `${connected} · last read ${timeAgo(Date.parse(agent.lastReadAt), now)}`
    : connected;
}

/** "Claude Code, Codex and Cursor" */
export function joinNames(names: string[]): string {
  return names.length > 1
    ? `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`
    : (names[0] ?? "");
}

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
  return joinNames(kinds);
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

/** The folder and every folder above it: hiding any of these hides it. */
const hiddenBy = (folders: DbFolder[], folderId: string) => [
  folderId,
  ...getAncestorIds(folders, folderId),
];

/** Whether the default view or any app's own view hides the folder. */
export function isFolderHidden(
  access: AgentAccess,
  folders: DbFolder[],
  folderId: string,
): boolean {
  const ids = hiddenBy(folders, folderId);
  return [access.defaultView, ...access.clients.map((c) => c.view)].some((v) =>
    ids.some((id) => v.hiddenFolders.includes(id)),
  );
}

/**
 * Call before deleting a folder, which moves its subfolders to the top level.
 * In each view that hides them only through that folder, hides them directly.
 */
export async function keepSubfoldersHidden(
  folders: DbFolder[],
  folderId: string,
): Promise<void> {
  const access = await getAgentAccess();
  const ids = hiddenBy(folders, folderId);
  const subfolders = folders
    .filter((f) => f.parent_id === folderId)
    .map((f) => f.id);
  for (const { client, view } of [
    { client: null, view: access.defaultView },
    ...access.clients,
  ]) {
    if (!ids.some((id) => view.hiddenFolders.includes(id))) continue;
    const added = subfolders.filter((id) => !view.hiddenFolders.includes(id));
    if (added.length === 0) continue;
    await setAgentView(client, {
      ...view,
      hiddenFolders: [...view.hiddenFolders, ...added],
    });
  }
}
