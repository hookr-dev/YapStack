import type { ReactNode } from "react";
import { ArrowDownToLine, Check, EarOff, History, MicOff, TriangleAlert } from "lucide-react";
import { LevelBars } from "@/components/LevelBars";
import { cn, formatTime, isMac } from "@/lib/utils";
import type { AmbientFlash } from "@/lib/events";
import type { Activity, Parts } from "./model";
import { CaptureDot, Elapsed, Spinner, WingButton, type AmbientActions } from "./parts";
import { deliveryToast, issueToast } from "./toast";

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
          {on ? formatTime(rewindSeconds) : "Off"}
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
    case "dictating": {
      const live = activity.kind === "dictating" ? activity : null;
      return [
        <>
          <span className="sr-only">Dictating</span>
          <CaptureDot />
          <LevelBars count={4} className="text-hud-foreground" />
        </>,
        // The slot's name hangs below, in the notch's bottom hat.
        live && <Elapsed since={live.startedAt} />,
      ];
    }
    case "finishing":
      return [
        <Spinner />,
        <span className="text-hud-muted">
          {activity.kind === "finishing" && activity.step === "processing" ? "Processing" : "Transcribing"}
        </span>,
      ];
    case "blocked": {
      const speech = activity.kind === "blocked" && activity.action?.kind === "retry_speech";
      const glyph = speech ? (
        <TriangleAlert className={cn(GLYPH, "text-hud-destructive")} />
      ) : (
        <MicOff className={cn(GLYPH, "text-hud-destructive")} />
      );
      if (inCard) return [glyph, null];
      return [glyph, <span>{speech ? "Speech failed" : "Mic unavailable"}</span>];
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
    case "delivered": {
      if (flash?.kind !== "delivered") return [null, null];
      const toast = deliveryToast(flash, isMac ? "⌘V" : "Ctrl+V");
      const trail =
        toast.detail || toast.actions.length > 0 ? (
          // Wider than the wing's own gap: each button's hover fill reaches
          // 6 pt past its label.
          <span className="flex items-center gap-3.5">
            {toast.detail && <span className="font-medium text-hud-muted">{toast.detail}</span>}
            {toast.actions.map(({ action, label }) => (
              <WingButton key={action} label={label} onPress={() => actions.deliveryAction(action)} />
            ))}
          </span>
        ) : null;
      return [
        <>
          {toast.attention ? (
            <TriangleAlert aria-hidden className={cn(GLYPH, "text-hud-destructive")} />
          ) : (
            <Check aria-hidden className={GLYPH} />
          )}
          <span>{toast.title}</span>
        </>,
        trail,
      ];
    }
    case "dictation-issue": {
      if (flash?.kind !== "dictation-issue") return [null, null];
      const toast = issueToast(flash);
      const Icon = flash.issue === "error" ? TriangleAlert : flash.issue === "no-speech" ? EarOff : MicOff;
      return [
        <>
          <Icon
            aria-hidden
            className={cn(GLYPH, flash.issue === "error" ? "text-hud-destructive" : "text-hud-muted")}
          />
          <span>{toast.title}</span>
        </>,
        toast.detail && <span className="font-medium text-hud-muted">{toast.detail}</span>,
      ];
    }
    case "update":
      return [
        <>
          <ArrowDownToLine className={GLYPH} />
          <span>Update ready</span>
        </>,
        <WingButton label="Restart" onPress={actions.installUpdate} />,
      ];
  }
}
