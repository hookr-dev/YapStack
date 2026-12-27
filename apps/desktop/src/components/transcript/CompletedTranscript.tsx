import { useEffect, useMemo, useState, type ComponentProps, type ReactNode } from "react";
import { ChatView } from "@/components/ChatView";
import { Button } from "@/components/ui/button";
import { findDuplicateLines, type DbSegment } from "@/lib/db";
import type { DuplicateLines } from "@/lib/types";
import { useAppStore } from "@/stores/appStore";

/// How far from a copy its original can start or end, in seconds.
const ORIGINAL_NEARBY_SECONDS = 1;

const lines = (n: number) => (n === 1 ? "1 line" : `${n} lines`);

/// One quiet line above the transcript.
function Bar({ text, note, children }: { text: string; note?: string; children: ReactNode }) {
  return (
    <div
      role="group"
      aria-label="Copied lines"
      className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b px-4 py-1.5 text-xs text-muted-foreground"
    >
      <p role="status" className="min-w-40 flex-1">
        {text}
        {note && <> {note}</>}
      </p>
      <div className="flex shrink-0 items-center gap-1">{children}</div>
    </div>
  );
}

/// The copies with the lines they repeat, so the two can be compared.
function withOriginals(segments: DbSegment[], copies: Set<string>): DbSegment[] {
  const spans = segments
    .filter((s) => copies.has(s.id))
    .map((s) => [
      s.audio_offset_seconds - ORIGINAL_NEARBY_SECONDS,
      s.audio_offset_seconds + s.chunk_duration_seconds + ORIGINAL_NEARBY_SECONDS,
    ]);
  return segments.filter((s) => {
    if (s.source === "Mic") return copies.has(s.id);
    const end = s.audio_offset_seconds + s.chunk_duration_seconds;
    return spans.some(([from, to]) => s.audio_offset_seconds < to && end > from);
  });
}

/// The transcript of a finished recording. When the microphone also picked up
/// the speakers, a line above it offers to hide those copies, shows them first,
/// and afterwards brings them back.
export function CompletedTranscript({
  sessionId,
  segments,
  isEditable,
  ...chat
}: ComponentProps<typeof ChatView> & { sessionId: string }) {
  const hideDuplicateLines = useAppStore((s) => s.hideDuplicateLines);
  const showDuplicateLines = useAppStore((s) => s.showDuplicateLines);
  const [found, setFound] = useState<{ sessionId: string; lines: DuplicateLines | "failed" } | null>(null);
  const [reviewing, setReviewing] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [attempt, setAttempt] = useState(0);

  // Again whenever the lines change: an edit, a hide or a synced change can add
  // a copy or take one away.
  const bothSides =
    segments.some((s) => s.source === "Mic") && segments.some((s) => s.source === "System");
  useEffect(() => {
    if (!bothSides) return;
    let current = true;
    findDuplicateLines(sessionId).then(
      (lines) => current && setFound({ sessionId, lines }),
      (e) => {
        console.error("findDuplicateLines failed:", e);
        if (current) setFound({ sessionId, lines: "failed" });
      },
    );
    return () => {
      current = false;
    };
  }, [sessionId, segments, bothSides, attempt]);

  const result = bothSides && found?.sessionId === sessionId ? found.lines : null;
  const duplicates = result === "failed" ? null : result;
  const copies = duplicates?.offered ? duplicates.copies : null;
  const preview = reviewing === sessionId ? copies : null;
  const previewSegments = useMemo(
    () => preview && withOriginals(segments, new Set(preview)),
    [preview, segments],
  );
  const hidden = duplicates?.hidden ?? [];
  const hiddenLines = hidden.reduce((n, h) => n + h.lines, 0);

  const run = (action: Promise<void>) => {
    setBusy(true);
    void action.finally(() => {
      setBusy(false);
      setReviewing(null);
    });
  };

  return (
    <>
      {result === "failed" && (
        <Bar text="Couldn't check for copied lines.">
          <Button size="xs" variant="quiet" onClick={() => setAttempt((n) => n + 1)}>
            Try again
          </Button>
        </Bar>
      )}
      {hiddenLines > 0 && !preview && (
        <Bar text={`${lines(hiddenLines)} copied from your speakers ${hiddenLines === 1 ? "is" : "are"} hidden.`}>
          <Button
            size="xs"
            variant="quiet"
            disabled={busy}
            onClick={() => run(showDuplicateLines(sessionId, hidden.map((h) => h.run)))}
          >
            Bring back
          </Button>
        </Bar>
      )}
      {copies && !preview && (
        <Bar text={`${lines(copies.length)} from your speakers also appear as yours.`}>
          <Button size="xs" variant="quiet" onClick={() => setReviewing(sessionId)}>
            Review
          </Button>
        </Bar>
      )}
      {preview && (
        <Bar
          text={`Hide your copy of these ${lines(preview.length)}?`}
          note={
            duplicates && duplicates.partlyCopied > 0
              ? `${lines(duplicates.partlyCopied)} only partly copied will stay.`
              : undefined
          }
        >
          <Button
            size="xs"
            variant="quiet"
            autoFocus
            disabled={busy}
            onClick={() => setReviewing(null)}
          >
            Cancel
          </Button>
          <Button
            size="xs"
            variant="outline"
            disabled={busy}
            onClick={() => run(hideDuplicateLines(sessionId, preview))}
          >
            Hide {lines(preview.length)}
          </Button>
        </Bar>
      )}
      <ChatView
        {...chat}
        sessionId={sessionId}
        segments={previewSegments ?? segments}
        isEditable={isEditable && !preview}
      />
    </>
  );
}
