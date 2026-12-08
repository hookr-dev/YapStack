import { useEffect, useState, type ComponentProps, type ReactNode } from "react";
import { Square } from "lucide-react";
import { cn, formatTime, press } from "@/lib/utils";
import type { PresenceActionKind, ShellPresence } from "@/lib/tauri";
import type { Activity } from "./model";
import type { DrawerActions } from "./drawer";

export interface AmbientActions extends DrawerActions {
  stop: () => void;
  fix: (kind: PresenceActionKind) => void;
  open: () => void;
  installUpdate: () => void;
  /** Opens the provider a dictation's AI rewrite failed on, in main. */
  openAISettings: () => void;
}

/** Time since `since`, ticking each second; the ambient pill's amber
 *  13px timer unless `className` says otherwise. */
export function Elapsed({
  since,
  className = "text-[13px] text-hud-capture",
}: {
  since: number;
  className?: string;
}) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);
  return (
    <span className={cn("tabular-nums", className)}>{formatTime((now - since) / 1000)}</span>
  );
}

/** Work under way: a quarter arc turning, slower under Reduce Motion. */
export function Spinner() {
  return (
    <svg
      viewBox="0 0 16 16"
      className="size-3.5 shrink-0 animate-spin fill-none stroke-current [stroke-linecap:round] [stroke-width:1.6] motion-reduce:[animation-duration:2.4s]"
      aria-hidden
    >
      <circle cx="8" cy="8" r="6" opacity="0.25" />
      <path d="M8 2a6 6 0 0 1 6 6" />
    </svg>
  );
}

/** The amber capture dot: one 600 ms fade in, then still. */
export function CaptureDot() {
  return (
    <span
      aria-hidden
      className="size-2 shrink-0 animate-in rounded-full bg-hud-capture fade-in duration-600 motion-reduce:duration-150"
    />
  );
}

/** A text button inside a wing: the one thing to do about what it says. */
export function WingButton({ label, onPress }: { label: string; onPress: () => void }) {
  return (
    <button
      type="button"
      data-act
      onClick={(e) => {
        e.stopPropagation();
        onPress();
      }}
      className="-mx-1.5 rounded-[6px] px-1.5 py-0.5 text-hud-foreground outline-none hover:bg-hud-foreground/12 focus-visible:ring-2 focus-visible:ring-hud-foreground/50"
    >
      {label}
    </button>
  );
}

/** Filled button on the black card: light ink, dark label. */
function InkButton({ className, ...props }: ComponentProps<"button">) {
  return (
    <button
      type="button"
      data-act
      className={cn(
        "inline-flex h-[26px] items-center gap-[7px] rounded-[6px] bg-hud-foreground pr-[11px] pl-[9px] text-[13px] font-medium text-notch outline-none transition-opacity duration-[120ms] hover:opacity-90 focus-visible:ring-2 focus-visible:ring-hud-foreground/50 focus-visible:ring-offset-1 focus-visible:ring-offset-notch active:opacity-80",
        className,
      )}
      {...props}
    />
  );
}

function GhostButton({ className, ...props }: ComponentProps<"button">) {
  return (
    <button
      type="button"
      data-act
      className={cn(
        "inline-flex h-[26px] items-center rounded-[6px] bg-hud-foreground/10 px-[11px] text-[13px] font-medium text-hud-foreground outline-none transition-colors duration-[120ms] hover:bg-hud-foreground/16 focus-visible:ring-2 focus-visible:ring-hud-foreground/50",
        className,
      )}
      {...props}
    />
  );
}

/** The card under its top band: the status in one sentence, then the one
 *  thing to do about it. */
export function CardBody({
  activity,
  presence,
  actions,
}: {
  activity: Activity;
  presence: ShellPresence | null;
  actions: AmbientActions;
}) {
  let title: string;
  let detail: string | null = null;
  let action: ReactNode = null;
  switch (activity.kind) {
    case "idle":
      title = presence?.title ?? "";
      detail = presence?.kept ?? null;
      action = <GhostButton onClick={press(actions.open)}>Open YapStack</GhostButton>;
      break;
    case "recording":
      title = activity.title || "Recording";
      detail = presence?.kept ?? null;
      action = (
        <InkButton onClick={press(actions.stop)}>
          <Square aria-hidden className="size-3 fill-current" />
          Stop
        </InkButton>
      );
      break;
    case "dictating":
      title = "Dictating";
      detail = "Esc to cancel";
      break;
    case "finishing":
      title = activity.step === "processing" ? "Processing" : "Transcribing";
      detail = "Esc to cancel";
      break;
    case "blocked":
      title = activity.title;
      if (activity.action) {
        const { kind } = activity.action;
        action = <InkButton onClick={press(() => actions.fix(kind))}>{activity.action.label}</InkButton>;
      }
      break;
  }
  return (
    <div className="px-[13px] pt-1 pb-3.5">
      <p className="truncate text-[13px] leading-4 font-semibold text-hud-foreground">{title}</p>
      {detail && <p className="mt-0.5 truncate text-[11px] leading-[14px] text-hud-muted">{detail}</p>}
      {action && <div className="mt-2.5 flex gap-2">{action}</div>}
    </div>
  );
}
