import { useContext } from "react";
import { Eye, EyeOff } from "lucide-react";
import { Button } from "@/components/ui/button";
import { CopyReviewContext } from "@/components/transcript/copyReview";

/// Under a copied line during its review: what will happen to it, and the way
/// to change that. Nothing anywhere else.
export function CopyMark({ segmentId, text }: { segmentId: string; text: string }) {
  const review = useContext(CopyReviewContext);
  if (!review?.copies.has(segmentId)) return null;
  const kept = review.kept.has(segmentId);
  const Icon = kept ? Eye : EyeOff;
  const action = kept ? "Hide" : "Keep";
  return (
    <span className="ml-1 flex items-center gap-1 text-foreground">
      <Icon className="h-2.5 w-2.5" aria-hidden />
      {kept ? "Will stay" : "Will be hidden"}
      <Button
        size="inline"
        variant="inline"
        className="ml-1 underline underline-offset-2"
        aria-label={`${action}: ${text}`}
        onClick={() => review.toggleKept(segmentId)}
      >
        {action}
      </Button>
    </span>
  );
}
