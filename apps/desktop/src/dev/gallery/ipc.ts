import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { Library } from "./library";

const LIST_QUERY = /^SELECT \* FROM (\w+)(?: WHERE session_id = \$1)?(?: ORDER BY [\w ]+)?(?: LIMIT \$\d)?$/;

/** Answers a `db_select` from the library: whole-table lists and
 *  `WHERE session_id = $1` lookups. Any other query reads as an empty table. */
function selectFromLibrary(library: Library, query: string, values: unknown[]): unknown[] {
  const match = LIST_QUERY.exec(query.trim());
  if (!match) return [];
  const rows = (library as unknown as Record<string, Array<{ session_id?: string }>>)[match[1]] ?? [];
  return query.includes("WHERE session_id") ? rows.filter((r) => r.session_id === values[0]) : rows;
}

/** Stands in for the Tauri runtime in a plain browser: events round-trip
 *  in-page, the database reads from the current `library`, and every other command
 *  resolves to null. */
export function installTauriShim(library: () => Library) {
  mockWindows("main");
  mockIPC(
    (cmd, args) => {
      if (cmd === "db_select") {
        const { query, values } = args as { query: string; values: unknown[] };
        return selectFromLibrary(library(), query, values);
      }
      return null;
    },
    { shouldMockEvents: true },
  );
}
