import { useCallback, useEffect, useMemo, useState } from "react";
import { Copy, RefreshCw, TriangleAlert } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { DETAILS_COPIED, DETAILS_COPY_FAILED } from "@/components/Notice";
import { commands } from "@/lib/tauri";
import {
  formatJournalSession,
  groupJournalSessions,
  isJournalProblem,
  journalClock,
  journalOffset,
  journalPhrase,
  journalSessionLabel,
  type RecordingJournalEntry,
} from "@/lib/recording-journal";

type Load =
  | { state: "loading" }
  | { state: "error"; message: string }
  | { state: "ready"; entries: RecordingJournalEntry[] };

/// One recording's timeline, read from the words-free recording journal.
export function RecordingLog() {
  const [load, setLoad] = useState<Load>({ state: "loading" });
  const [chosenId, setChosenId] = useState<string | null>(null);

  const read = useCallback(async () => {
    const res = await commands.readRecordingJournal();
    setLoad(
      res.status === "ok"
        ? { state: "ready", entries: res.data }
        : { state: "error", message: res.error.message },
    );
  }, []);

  useEffect(() => {
    void read();
  }, [read]);

  const sessions = useMemo(
    () => (load.state === "ready" ? groupJournalSessions(load.entries) : []),
    [load],
  );
  const session = sessions.find((s) => s.id === chosenId) ?? sessions[0];

  const copy = () => {
    if (!session) return;
    navigator.clipboard
      .writeText(formatJournalSession(session))
      .then(() => toast.success(DETAILS_COPIED))
      .catch(() => toast.error(DETAILS_COPY_FAILED));
  };

  return (
    <section aria-labelledby="recording-log-heading" className="space-y-2">
      <div className="flex flex-wrap items-end justify-between gap-2">
        <div className="space-y-0.5">
          <h4
            id="recording-log-heading"
            className="text-xs font-medium text-muted-foreground"
          >
            Recording log
          </h4>
          <p className="text-2xs text-muted-foreground">
            What happened during a recording, without any of the words.
          </p>
        </div>
        <div className="flex items-center gap-1.5">
          {sessions.length > 0 && session && (
            <Select value={session.id} onValueChange={setChosenId}>
              <SelectTrigger
                size="sm"
                aria-label="Recording"
                className="gap-1 px-2 text-xs tabular-nums data-[size=sm]:h-6"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {sessions.map((s) => (
                  <SelectItem key={s.id} value={s.id} className="text-xs tabular-nums">
                    {journalSessionLabel(s)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}
          <Button
            variant="ghost"
            size="icon-xs"
            aria-label="Reload recording log"
            title="Reload"
            onClick={() => void read()}
          >
            <RefreshCw aria-hidden />
          </Button>
          <Button
            variant="outline"
            size="xs"
            onClick={copy}
            disabled={!session}
          >
            <Copy aria-hidden />
            Copy
          </Button>
        </div>
      </div>

      <div className="max-h-64 overflow-y-auto rounded-md border">
        {load.state === "loading" ? (
          <p className="px-3 py-2 text-2xs text-muted-foreground">Reading…</p>
        ) : load.state === "error" ? (
          <p role="alert" className="px-3 py-2 text-2xs text-destructive">
            Couldn't read the recording log: {load.message}
          </p>
        ) : !session ? (
          <p className="px-3 py-2 text-2xs text-muted-foreground">
            No recordings yet. Start one and its log shows up here.
          </p>
        ) : (
          <ol aria-label="Recording events" className="divide-y">
            {session.entries.map((entry, i) => {
              const problem = isJournalProblem(entry.event);
              return (
                <li
                  key={i}
                  className="grid grid-cols-[auto_4.5rem_0.75rem_1fr] items-baseline gap-x-2 px-3 py-1.5 text-2xs"
                >
                  <span className="font-mono tabular-nums text-muted-foreground">
                    {journalClock(entry)}
                  </span>
                  <span className="font-mono tabular-nums text-muted-foreground">
                    {journalOffset(entry)}
                  </span>
                  <span className="self-center">
                    {problem && (
                      <TriangleAlert
                        aria-label="Problem"
                        className="size-3 text-destructive"
                      />
                    )}
                  </span>
                  <span className="text-foreground">
                    {journalPhrase(entry.event)}
                  </span>
                </li>
              );
            })}
          </ol>
        )}
      </div>
    </section>
  );
}
