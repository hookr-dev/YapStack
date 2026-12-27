import { useCallback, useEffect, useMemo, useState } from "react";
import type { CopyReview } from "@/components/transcript/copyReview";
import { findDuplicateLines, type DbSegment } from "@/lib/db";
import { isSegmentHidden } from "@/lib/segment-visibility";
import type { DuplicateLines } from "@/lib/types";

export interface CopiedLines {
  /// The user's copies of lines the speakers played, in time order.
  copies: string[];
  /// Whether there are enough of them to bring up unasked.
  offered: boolean;
  partlyCopied: number;
  failed: boolean;
  retry: () => void;
  /// Null when the copies aren't being reviewed.
  review: CopyReview | null;
  startReview: () => void;
  endReview: () => void;
  /// Moves to the next copy, or the previous one, going round at the ends.
  step: (by: 1 | -1) => void;
}

/// The copied lines of a finished recording, and the user's review of them.
/// `sessionId` is null for anything else, which has none.
export function useCopiedLines(
  sessionId: string | null,
  segments: DbSegment[],
): CopiedLines {
  const [found, setFound] = useState<{ sessionId: string; lines: DuplicateLines | "failed" } | null>(null);
  const [reviewed, setReviewed] = useState<
    (Pick<CopyReview, "kept" | "currentId"> & { sessionId: string }) | null
  >(null);
  const [attempt, setAttempt] = useState(0);

  // Again whenever the lines change: an edit, a hide or a synced change can add
  // a copy or take one away.
  const bothSides =
    segments.some((s) => s.source === "Mic") && segments.some((s) => s.source === "System");
  useEffect(() => {
    if (!sessionId || !bothSides) return;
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

  // A review belongs to one visit.
  useEffect(() => () => setReviewed(null), [sessionId]);

  const result = bothSides && found?.sessionId === sessionId ? found.lines : null;
  const lines = result === "failed" ? null : result;
  // Until the lines have been checked again, an answer can name some that have
  // just been hidden or kept.
  const copies = useMemo(() => {
    if (!lines) return [];
    const open = new Set(
      segments.filter((s) => !isSegmentHidden(s) && s.keep_visible !== 1).map((s) => s.id),
    );
    return lines.copies.filter((id) => open.has(id));
  }, [lines, segments]);

  const startReview = useCallback(() => {
    if (sessionId) setReviewed({ sessionId, kept: new Set(), currentId: copies[0] });
  }, [sessionId, copies]);
  const endReview = useCallback(() => setReviewed(null), []);
  const retry = useCallback(() => setAttempt((n) => n + 1), []);
  const toggleKept = useCallback((segmentId: string) => {
    setReviewed((r) => {
      if (!r) return r;
      const kept = new Set(r.kept);
      if (!kept.delete(segmentId)) kept.add(segmentId);
      return { ...r, kept };
    });
  }, []);
  const copyIds = useMemo(() => new Set(copies), [copies]);
  const review = useMemo<CopyReview | null>(
    () =>
      reviewed?.sessionId === sessionId && copyIds.size > 0
        ? { ...reviewed, copies: copyIds, toggleKept }
        : null,
    [reviewed, sessionId, copyIds, toggleKept],
  );
  const step = useCallback(
    (by: 1 | -1) =>
      setReviewed((r) => {
        if (!r) return r;
        const at = copies.indexOf(r.currentId);
        const next = at === -1 ? 0 : (at + by + copies.length) % copies.length;
        return { ...r, currentId: copies[next] };
      }),
    [copies],
  );

  return {
    copies,
    offered: !!lines?.offered && copies.length > 0,
    partlyCopied: lines?.partlyCopied ?? 0,
    failed: result === "failed",
    retry,
    review,
    startReview,
    endReview,
    step,
  };
}
