import { useEffect, useMemo, useRef, useState, type ComponentProps, type ReactNode } from "react";
import { ChevronLeft, ChevronRight, X } from "lucide-react";
import { ChatView } from "@/components/ChatView";
import { Button } from "@/components/ui/button";
import { CopyReviewContext, type CopyReview } from "@/components/transcript/copyReview";
import type { CopiedLines } from "@/components/transcript/useCopiedLines";
import type { DbSegment } from "@/lib/db";
import { commandErrorMessage } from "@/lib/command-error";
import { isHiddenByApp, withoutHiddenByApp } from "@/lib/segment-visibility";
import { useAppStore } from "@/stores/appStore";

/// How far from a copy its original can start or end, in seconds.
const ORIGINAL_NEARBY_SECONDS = 1;

const REVIEW_CAUTION = "Check these aren't your own words.";

const lines = (n: number) => (n === 1 ? "1 line" : `${n} lines`);

/// One quiet line above the transcript.
function Bar({ text, children }: { text: string; children: ReactNode }) {
  return (
    <div
      role="group"
      aria-label="Copied lines"
      className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b px-4 py-1.5 text-xs text-muted-foreground"
    >
      <p role="status" className="min-w-0 flex-1 basis-40">
        {text}
      </p>
      <div className="flex flex-wrap items-center gap-1">{children}</div>
    </div>
  );
}

/// The review of the copies: what will happen, stepping through them, and the
/// two ways out.
function ReviewBar({
  copied,
  review,
  currentText,
  busy,
  error,
  onCancel,
  onDone,
}: {
  copied: CopiedLines;
  review: CopyReview;
  currentText: string | undefined;
  busy: boolean;
  error: string | null;
  onCancel: () => void;
  onDone: (hiding: string[], kept: string[]) => void;
}) {
  const { copies, partlyCopied, step } = copied;
  const kept = copies.filter((id) => review.kept.has(id));
  const hiding = copies.filter((id) => !review.kept.has(id));
  return (
    <div
      role="group"
      aria-label="Copied lines"
      className="shrink-0 space-y-1 border-b px-4 py-1.5 text-xs text-muted-foreground"
    >
      <p>
        Hide your copy of these lines? <span aria-hidden>{REVIEW_CAUTION}</span>
        {partlyCopied > 0 && ` ${lines(partlyCopied)} only partly copied will stay.`}
      </p>
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
        <div className="-ml-1.5 flex items-center">
          <Button
            size="icon-xs"
            variant="quiet"
            aria-label="Previous copied line"
            disabled={copies.length < 2}
            onClick={() => step(-1)}
          >
            <ChevronLeft />
          </Button>
          <p role="status" className="px-1 tabular-nums">
            {copies.indexOf(review.currentId) + 1} of {copies.length}
            <span className="sr-only">: {currentText}</span>
          </p>
          <Button
            size="icon-xs"
            variant="quiet"
            aria-label="Next copied line"
            autoFocus
            disabled={copies.length < 2}
            onClick={() => step(1)}
          >
            <ChevronRight />
          </Button>
        </div>
        <div className="flex flex-wrap items-center gap-1">
          <Button
            size="xs"
            variant="quiet"
            autoFocus={copies.length < 2}
            disabled={busy}
            onClick={onCancel}
          >
            Cancel
          </Button>
          <Button
            size="xs"
            variant="outline"
            className="text-foreground"
            disabled={busy}
            onClick={() => onDone(hiding, kept)}
          >
            {hiding.length > 0 ? `Hide ${lines(hiding.length)}` : "Keep them all"}
          </Button>
        </div>
      </div>
      {error !== null && (
        <p role="alert" className="text-foreground">
          Couldn't hide the lines: {error}
        </p>
      )}
    </div>
  );
}

/// The button that was pressed leaves with its bar. The keyboard's place goes to
/// what takes the bar's place, not to the top of the window. Call `leaveBar`
/// before a change that takes the bar away.
function useBarFocus(busy: boolean) {
  const barRef = useRef<HTMLDivElement>(null);
  const keepPlace = useRef(false);
  const leaveBar = () => {
    keepPlace.current = !!barRef.current?.contains(document.activeElement);
  };
  useEffect(() => {
    if (!keepPlace.current || busy) return;
    keepPlace.current = false;
    if (barRef.current?.contains(document.activeElement)) return;
    (barRef.current?.querySelector("button") ?? barRef.current)?.focus();
  });
  return { barRef, leaveBar };
}

/// The copies with the lines they repeat, so the two can be compared.
function withOriginals(segments: DbSegment[], copies: ReadonlySet<string>): DbSegment[] {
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
/// the speakers, a line above it offers to hide those copies, goes through them
/// first, and afterwards shows them or brings them back.
export function CompletedTranscript({
  sessionId,
  segments,
  copied,
  isEditable,
  ...chat
}: ComponentProps<typeof ChatView> & { sessionId: string; copied: CopiedLines }) {
  const hideDuplicateLines = useAppStore((s) => s.hideDuplicateLines);
  const showDuplicateLines = useAppStore((s) => s.showDuplicateLines);
  const dismissCopiedLines = useAppStore((s) => s.dismissCopiedLines);
  const clearSegmentSelection = useAppStore((s) => s.clearSegmentSelection);
  const dismissed = useAppStore((s) => s.settings.dismissedCopiedLines.includes(sessionId));
  const [shownIn, setShownIn] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [hideError, setHideError] = useState<string | null>(null);

  const { copies, review } = copied;
  const reviewing = review !== null;
  const reviewedIds = review?.copies;
  const hidden = segments.filter(isHiddenByApp);
  const rest = useMemo(() => withoutHiddenByApp(segments), [segments]);
  // With nothing else left, an empty transcript would look like a lost one.
  const showHidden = shownIn === sessionId || rest.length === 0;
  const visible = useMemo(
    () => (reviewedIds ? withOriginals(rest, reviewedIds) : showHidden ? segments : rest),
    [reviewedIds, rest, showHidden, segments],
  );

  // Lines leave the list here; none may stay selected out of sight.
  useEffect(() => {
    if (reviewing || !showHidden) clearSegmentSelection();
  }, [reviewing, showHidden, clearSegmentSelection]);
  useEffect(() => setHideError(null), [reviewing, sessionId]);

  const { barRef, leaveBar } = useBarFocus(busy);

  const hide = async (hiding: string[], kept: string[]) => {
    leaveBar();
    setBusy(true);
    setHideError(null);
    try {
      await hideDuplicateLines(sessionId, hiding, kept);
      copied.endReview();
    } catch (e) {
      setHideError(commandErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const bringBack = async () => {
    leaveBar();
    setBusy(true);
    const runs = new Set(hidden.flatMap((s) => s.auto_hidden_by ?? []));
    await showDuplicateLines(sessionId, [...runs]);
    setBusy(false);
  };

  return (
    <>
      <div ref={barRef} tabIndex={-1} className="shrink-0 outline-none">
        {/* Always here, so its text is announced when a review opens. */}
        <p role="status" className="sr-only">
          {reviewing && REVIEW_CAUTION}
        </p>
        {copied.failed && (
          <Bar text="Couldn't check for copied lines.">
            <Button size="xs" variant="quiet" onClick={copied.retry}>
              Try again
            </Button>
          </Bar>
        )}
        {hidden.length > 0 && !review && (
          <Bar
            text={`${lines(hidden.length)} copied from your speakers ${hidden.length === 1 ? "is" : "are"} ${showHidden ? "dimmed" : "hidden"}.`}
          >
            {rest.length > 0 && (
              <Button
                size="xs"
                variant="quiet"
                onClick={() => setShownIn(showHidden ? null : sessionId)}
              >
                {showHidden ? "Hide" : "Show"}
              </Button>
            )}
            <Button
              size="xs"
              variant="quiet"
              disabled={busy}
              onClick={() => void bringBack()}
            >
              Bring back
            </Button>
          </Bar>
        )}
        {copied.offered && !dismissed && !review && (
          <Bar text={`${lines(copies.length)} from your speakers also appear as yours.`}>
            <Button size="xs" variant="quiet" onClick={copied.startReview}>
              Review
            </Button>
            <Button
              size="icon-xs"
              variant="quiet"
              aria-label="Dismiss"
              onClick={() => {
                leaveBar();
                dismissCopiedLines(sessionId);
              }}
            >
              <X />
            </Button>
          </Bar>
        )}
        {review && (
          <ReviewBar
            copied={copied}
            review={review}
            currentText={segments.find((s) => s.id === review.currentId)?.text}
            busy={busy}
            error={hideError}
            onCancel={() => {
              leaveBar();
              copied.endReview();
            }}
            onDone={(hiding, kept) => void hide(hiding, kept)}
          />
        )}
      </div>
      <CopyReviewContext.Provider value={review}>
        <ChatView
          {...chat}
          sessionId={sessionId}
          segments={visible}
          isEditable={isEditable && !review}
          focusSegmentId={review?.currentId}
        />
      </CopyReviewContext.Provider>
    </>
  );
}
