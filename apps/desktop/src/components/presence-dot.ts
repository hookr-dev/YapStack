import type { PresenceState } from "@/lib/tauri";

/// Status tokens per presence: green (`ready`) while Rewind is on and
/// nothing is wrong, amber only while capture is in progress.
export const PRESENCE_DOT: Record<PresenceState, string> = {
  idle: "bg-muted-foreground/60",
  rewind_on: "bg-ready",
  capture: "bg-capture",
  needs_you: "bg-destructive",
};
