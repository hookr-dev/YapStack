import { mockConvertFileSrc, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { AgentConnections } from "@/lib/agents";
import type { Library } from "./library";

const LIST_QUERY = /^SELECT \* FROM (\w+)(?: WHERE session_id = \$1)?(?: ORDER BY [\w ]+)?(?: LIMIT \$\d)?$/;

/** Answers a `db_select` from the library: whole-table lists,
 *  `WHERE session_id = $1` lookups and dictations from a day back. Any other query reads as an empty table. */
function selectFromLibrary(library: Library, query: string, values: unknown[]): unknown[] {
  if (query.includes("FROM dictation_history") && query.includes("created_at < $1")) {
    return library.dictation_history.filter((d) => d.created_at < String(values[0]));
  }
  const match = LIST_QUERY.exec(query.trim());
  if (!match) return [];
  const rows = (library as unknown as Record<string, Array<{ session_id?: string }>>)[match[1]] ?? [];
  return query.includes("WHERE session_id") ? rows.filter((r) => r.session_id === values[0]) : rows;
}

const NO_AGENTS: AgentConnections = { seq: 0, enabled: false, connected: [] };

/** Stands in for the Tauri runtime in a plain browser: events round-trip
 *  in-page, the database reads from the current `library`, `commands` answers by
 *  name (a function is called, so it can reject or stay pending; an `Error` is thrown), and every other command resolves to null. */
export function installTauriShim(
  library: () => Library,
  commands: Record<string, unknown> = {},
) {
  mockWindows("main");
  mockConvertFileSrc("macos");
  mockIPC(
    (cmd, args) => {
      if (cmd === "db_select") {
        const { query, values } = args as { query: string; values: unknown[] };
        return selectFromLibrary(library(), query, values);
      }
      const command = commands[cmd];
      if (command instanceof Error) throw command;
      if (typeof command === "function") return command();
      return command ?? (cmd === "get_agent_connections" ? NO_AGENTS : null);
    },
    { shouldMockEvents: true },
  );
}
