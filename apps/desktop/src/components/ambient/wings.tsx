import type { ReactNode } from "react";
import { ArrowDownToLine, Check, History, Mic, MicOff, TriangleAlert } from "lucide-react";
import { LevelBars } from "@/components/LevelBars";
import { cn, formatTime } from "@/lib/utils";
import type { AmbientFlash } from "@/lib/events";
import type { Activity, Parts } from "./model";
import { CaptureDot, Elapsed, type AmbientActions } from "./parts";

export interface PartsContext {
  activity: Activity;
  flash: AmbientFlash | null;
  rewindSeconds: number;
  actions: AmbientActions;
  /** The parts head the card, whose body already says it in words. */
  inCard: boolean;
  /** A folded drawer holds a result the user hasn't seen. */
  unseen?: boolean;
}

const GLYPH = "size-3.5 shrink-0";

/** The two halves of a wing pair (or of the pill's one row): leading and
 *  trailing content for each kind of thing the surface can say. */
export function wingParts(parts: Parts, ctx: PartsContext): [ReactNode, ReactNode] {
  const { activity, flash, rewindSeconds, actions, inCard, unseen } = ctx;
  switch (parts) {
    case "rewind": {
      const on = activity.kind !== "idle" || activity.rewindOn;
      return [
        // Ready green while Rewind is on, the status dot's colour on hud.
        <History aria-label="Rewind" className={cn(GLYPH, on ? "text-hud-ready" : "text-hud-muted")} />,
        <span className="tabular-nums text-hud-muted">
          {on ? formatTime(rewindSeconds) : "Paused"}
        </span>,
      ];
    }
    case "recording":
      return [
        <>
          <CaptureDot />
          <LevelBars count={4} className="text-hud-foreground" />
        </>,
        <>
          {unseen && (
            <span
              role="img"
              aria-label="New insight"
              className="size-1.5 shrink-0 animate-pulse rounded-full bg-hud-foreground motion-reduce:animate-none"
            />
          )}
          {activity.kind === "recording" && activity.startedAt !== null ? (
            <Elapsed since={activity.startedAt} />
          ) : (
            <span className="text-hud-capture">Recording</span>
          )}
        </>,
      ];
    case "dictating":
      return [
        <Mic aria-label="Dictating" className={cn(GLYPH, "text-hud-capture")} />,
        <LevelBars count={7} className="text-hud-foreground" />,
      ];
    case "blocked": {
      const speech = activity.kind === "blocked" && activity.action?.kind === "retry_speech";
      const glyph = speech ? (
        <TriangleAlert className={cn(GLYPH, "text-hud-destructive")} />
      ) : (
        <MicOff className={cn(GLYPH, "text-hud-destructive")} />
      );
      if (inCard) return [glyph, null];
      return [glyph, <span>{speech ? "Speech didn't load" : "Mic unavailable"}</span>];
    }
    case "saved":
      return [
        <>
          <Check className={GLYPH} />
          <span>Saved</span>
        </>,
        flash?.kind === "saved" && (
          <>
            <span className="max-w-36 truncate font-medium text-hud-muted">{flash.title || "Recording"}</span>
            <span className="tabular-nums">{formatTime(flash.seconds)}</span>
          </>
        ),
      ];
    case "pasted":
      return [
        <>
          <Check className={GLYPH} />
          <span>Pasted</span>
        </>,
        null,
      ];
    case "update":
      return [
        <>
          <ArrowDownToLine className={GLYPH} />
          <span>Update ready</span>
        </>,
        <button
          type="button"
          data-act
          onClick={(e) => {
            e.stopPropagation();
            actions.installUpdate();
          }}
          className="-mx-1.5 rounded-[6px] px-1.5 py-0.5 text-hud-foreground outline-none hover:bg-hud-foreground/12 focus-visible:ring-2 focus-visible:ring-hud-foreground/50"
        >
          Restart
        </button>,
      ];
  }
}
