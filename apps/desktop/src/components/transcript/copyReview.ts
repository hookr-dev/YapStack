import { createContext } from "react";

/// The review of copied lines, for the rows it marks. Null outside a review.
export interface CopyReview {
  copies: ReadonlySet<string>;
  /// Copies the user chose to leave in the transcript.
  kept: ReadonlySet<string>;
  /// The copy the user has stepped to.
  currentId: string | null;
  toggleKept: (segmentId: string) => void;
}

export const CopyReviewContext = createContext<CopyReview | null>(null);
