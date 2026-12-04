import type { PresenceState } from "@/lib/tauri";

/// Status tokens per presence: amber only while capture is in progress;
/// Rewind on stays a neutral ink dot.
export const PRESENCE_DOT: Record<PresenceState, string> = {
  idle: "bg-muted-foreground/60",
  rewind_on: "bg-listening",
  capture: "bg-capture",
  needs_you: "bg-destructive",
};
