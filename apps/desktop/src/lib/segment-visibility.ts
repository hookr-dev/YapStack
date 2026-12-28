import type { DbSegment } from "@/lib/db";

/**
 * Whether a segment is hidden, by the user (`hidden`) or by the app
 * (`auto_hidden_by`). The user's choice wins: `keep_visible` is set when they
 * show a line, and the app's mark no longer counts (ADR 0016). Rust and the
 * search index use the same rule, `yapstack_schema::VISIBLE_SEGMENT`.
 */
export function isSegmentHidden(
  seg: Pick<DbSegment, "hidden" | "auto_hidden_by" | "keep_visible">,
): boolean {
  return (
    seg.hidden === 1 || (seg.auto_hidden_by != null && seg.keep_visible !== 1)
  );
}

/** Hidden by the app alone. A line the user hid is theirs, whatever the app did. */
export function isHiddenByApp(
  seg: Pick<DbSegment, "hidden" | "auto_hidden_by" | "keep_visible">,
): boolean {
  return seg.hidden !== 1 && isSegmentHidden(seg);
}

/** What the transcript shows by default. The same array when nothing is left out. */
export function withoutHiddenByApp(segments: DbSegment[]): DbSegment[] {
  return segments.some(isHiddenByApp)
    ? segments.filter((s) => !isHiddenByApp(s))
    : segments;
}
