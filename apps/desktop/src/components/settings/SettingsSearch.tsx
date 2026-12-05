import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { Search } from "lucide-react";
import { eventToBinding, shortcutCaptureActive } from "@/lib/shortcuts";
import { cn, formatShortcutDisplay } from "@/lib/utils";
import { searchSettings, type SettingEntry } from "./settings-index";

const FIND_BINDING = "mod+f";
const LISTBOX_ID = "settings-search-results";
const optionId = (entry: SettingEntry) => `settings-search-${entry.id}`;

/// The settings nav's search field. While it holds a query, its results take
/// the page list's place; picking one hands the entry to `onPick`.
export function SettingsSearch({
  query,
  onQueryChange,
  onPick,
  pageLabel,
}: {
  query: string;
  onQueryChange: (query: string) => void;
  onPick: (entry: SettingEntry) => void;
  pageLabel: (entry: SettingEntry) => string;
}) {
  const inputRef = useRef<HTMLInputElement>(null);
  const [active, setActive] = useState(0);
  const results = searchSettings(query);
  const activeEntry = results[Math.min(active, results.length - 1)];

  useEffect(() => {
    function focusSearch(e: globalThis.KeyboardEvent) {
      if (shortcutCaptureActive.current || eventToBinding(e) !== FIND_BINDING) return;
      e.preventDefault();
      inputRef.current?.focus();
      inputRef.current?.select();
    }
    window.addEventListener("keydown", focusSearch);
    return () => window.removeEventListener("keydown", focusSearch);
  }, []);

  const change = (next: string) => {
    setActive(0);
    onQueryChange(next);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      if (!results.length) return;
      e.preventDefault();
      const step = e.key === "ArrowDown" ? 1 : -1;
      setActive((results.indexOf(activeEntry) + step + results.length) % results.length);
    } else if (e.key === "Enter" && activeEntry) {
      e.preventDefault();
      onPick(activeEntry);
    } else if (e.key === "Escape" && query) {
      e.preventDefault();
      change("");
    }
  };

  return (
    <>
      <div className="relative">
        <Search
          className="pointer-events-none absolute top-1/2 left-2 size-3.25 -translate-y-1/2 text-muted-foreground"
          aria-hidden
        />
        <input
          ref={inputRef}
          type="text"
          role="combobox"
          aria-label="Search settings"
          aria-expanded={query !== ""}
          aria-controls={query ? LISTBOX_ID : undefined}
          aria-autocomplete="list"
          aria-activedescendant={activeEntry ? optionId(activeEntry) : undefined}
          placeholder="Search settings"
          spellCheck={false}
          value={query}
          onChange={(e) => change(e.target.value)}
          onKeyDown={onKeyDown}
          className="peer h-7 w-full rounded-md border border-input bg-background pr-8 pl-6.5 text-xs transition-colors duration-(--duration-state) ease-(--ease-state) placeholder:text-muted-foreground focus-visible:border-foreground/35 focus-visible:outline-none"
        />
        {!query && (
          <kbd className="pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 font-sans text-2xs text-muted-foreground peer-focus:hidden">
            {formatShortcutDisplay(FIND_BINDING)}
          </kbd>
        )}
      </div>

      {query && (
        <div id={LISTBOX_ID} role="listbox" aria-label="Matching settings" className="-mx-2 mt-2 flex min-h-0 flex-col gap-0.5 overflow-y-auto px-2 pb-2 text-xs">
          {results.map((entry) => (
            <div
              key={entry.id}
              id={optionId(entry)}
              role="option"
              aria-selected={entry === activeEntry}
              // Keep focus in the field so the arrow keys keep working.
              onMouseDown={(e) => e.preventDefault()}
              onMouseMove={() => setActive(results.indexOf(entry))}
              onClick={() => onPick(entry)}
              className={cn(
                "cursor-default rounded-md px-2 py-1.5 transition-colors duration-(--duration-state) ease-(--ease-state)",
                entry === activeEntry && "bg-sidebar-accent",
              )}
            >
              <div className="text-foreground">{entry.title}</div>
              <div className="text-2xs text-muted-foreground">
                {pageLabel(entry)}
                {entry.inAdvanced && " › Advanced"}
              </div>
            </div>
          ))}
          {!results.length && (
            <p className="px-2 py-1.5 text-muted-foreground">No matching settings</p>
          )}
        </div>
      )}
    </>
  );
}
