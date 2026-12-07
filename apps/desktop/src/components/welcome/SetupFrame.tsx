import { useEffect, useRef, type ReactNode } from "react";
import { Loader2 } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { stepStatus } from "@/lib/setup-checklist";
import { cn } from "@/lib/utils";
import { useSetupFlow } from "./setup-flow";
import * as copy from "./welcome-copy";

export interface StepAction {
  label: string;
  run: () => void;
  disabled?: boolean;
}

/// One setup screen: the glyph, the headline, the body, the step's content,
/// and the footer with progress and this step's actions.
export function StepScreen({
  glyph,
  mark = false,
  title,
  body,
  primary,
  secondary,
  children,
}: {
  glyph: ReactNode;
  /// The glyph is the app mark, drawn larger.
  mark?: boolean;
  title: string;
  body?: string;
  primary: StepAction;
  secondary?: StepAction | null;
  children?: ReactNode;
}) {
  const { step, wentBack } = useSetupFlow();
  const titleRef = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    titleRef.current?.focus({ preventScroll: true });
  }, []);

  return (
    <>
      <main className="min-h-0 overflow-y-auto pb-3">
        <div
          key={step}
          className={cn("mx-auto w-full max-w-[440px] px-4 pt-7 pb-2", wentBack ? "setup-step-back" : "setup-step-in")}
        >
          <div className={cn("text-foreground", mark ? "mb-5 [&>svg]:size-11" : "mb-4 [&>svg]:size-[30px]")}>{glyph}</div>
          <h1
            ref={titleRef}
            id="setup-title"
            tabIndex={-1}
            className="mb-2 text-[22px] leading-[1.2] font-bold tracking-[-0.012em] text-balance outline-none"
          >
            {title}
          </h1>
          {body && <p className="max-w-[52ch] text-pretty text-muted-foreground">{body}</p>}
          {children}
        </div>
      </main>
      <Footer primary={primary} secondary={secondary ?? null} />
    </>
  );
}

function Footer({ primary, secondary }: { primary: StepAction; secondary: StepAction | null }) {
  const { steps, step, back, resumed } = useSetupFlow();
  const index = steps.indexOf(step);
  return (
    <footer className="flex h-16 shrink-0 items-center gap-2 px-5">
      <ProgressDots />
      <SpeechChip />
      {resumed && <span className="setup-fade-out ml-3.5 text-2xs text-muted-foreground">{copy.RESUMED}</span>}
      <span className="flex-1" />
      {index > 0 && step !== "done" && (
        <Button variant="ghost" className={TEXT_BUTTON} onClick={back}>
          {copy.BACK}
        </Button>
      )}
      {secondary && (
        <Button variant="ghost" className={TEXT_BUTTON} onClick={secondary.run} disabled={secondary.disabled}>
          {secondary.label}
        </Button>
      )}
      <Button className="h-7 rounded-[7px] px-3.5 text-[13px] font-normal" onClick={primary.run} disabled={primary.disabled}>
        {primary.label}
      </Button>
    </footer>
  );
}

const TEXT_BUTTON = "h-7 rounded-[7px] px-2.5 text-[13px] font-normal text-muted-foreground hover:text-foreground";

function ProgressDots() {
  const { steps, step, rows } = useSetupFlow();
  const index = steps.indexOf(step);
  return (
    <div
      role="progressbar"
      aria-label={copy.PROGRESS_LABEL}
      aria-valuemin={1}
      aria-valuemax={steps.length}
      aria-valuenow={index + 1}
      className="flex items-center gap-2"
    >
      {steps.map((s, i) => {
        const status = stepStatus(rows, s);
        const done = status === null ? i < index : status === "done";
        return (
          <i
            key={s}
            className={cn(
              "h-1.5 w-1.5 rounded-full transition-[width,background-color] duration-(--duration-state) ease-(--ease-state)",
              s === step ? "w-[18px] bg-foreground" : done ? "bg-muted-foreground" : "bg-foreground/15",
            )}
          />
        );
      })}
    </div>
  );
}

/// The model download, shown on every step except the two that show it
/// themselves.
function SpeechChip() {
  const { step } = useSetupFlow();
  const downloading = useAppStore((s) => s.enginePhase === "downloading");
  const percent = useAppStore((s) => Math.round(s.modelDownloadProgress ?? 0));
  if (!downloading || step === "speech" || step === "practice") return null;
  return (
    <div className="ml-3.5 flex items-center gap-2 text-2xs text-muted-foreground tabular-nums">
      <span>{copy.SPEECH_CHIP}</span>
      <ProgressBar percent={percent} className="w-14" />
      <span>{percent}%</span>
    </div>
  );
}

export function ProgressBar({ percent, className }: { percent: number; className?: string }) {
  return (
    <div className={cn("h-1 overflow-hidden rounded-full bg-foreground/15", className)}>
      <div className="h-full rounded-full bg-foreground transition-[width] duration-(--duration-state) ease-linear" style={{ width: `${percent}%` }} />
    </div>
  );
}

/// Grouped inset rows on a card surface.
export function Group({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn("mt-[22px] rounded-lg bg-card", className)}>{children}</div>;
}

export function Row({
  lead,
  title,
  detail,
  end,
  children,
}: {
  lead?: ReactNode;
  title?: ReactNode;
  detail?: ReactNode;
  end?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className="relative flex min-h-11 items-center gap-3 px-3 py-2.5 not-first:before:absolute not-first:before:top-0 not-first:before:right-0 not-first:before:left-3 not-first:before:h-px not-first:before:bg-foreground/10">
      {lead && <span className="mt-px w-5 shrink-0 self-start text-muted-foreground [&>svg]:size-5">{lead}</span>}
      <div className="min-w-0 flex-1">
        {title && <span className="block">{title}</span>}
        {detail && <span className="mt-0.5 block text-2xs leading-[14px] text-muted-foreground">{detail}</span>}
        {children}
      </div>
      {end && <div className="flex shrink-0 items-center gap-2 text-muted-foreground">{end}</div>}
    </div>
  );
}

export function Note({ children }: { children: ReactNode }) {
  return <p className="mt-2.5 text-2xs leading-[14px] text-muted-foreground">{children}</p>;
}

/// A short status line: a mark and words. `ok` sets it in ink.
export function Status({
  mark,
  ok = false,
  big = false,
  children,
}: {
  mark?: ReactNode;
  ok?: boolean;
  big?: boolean;
  children: ReactNode;
}) {
  return (
    <span
      className={cn(
        "flex items-center gap-1.5",
        big ? "gap-2" : "text-2xs leading-[14px]",
        ok ? "text-foreground" : "text-muted-foreground",
      )}
    >
      {mark}
      <span>{children}</span>
    </span>
  );
}

/// A check that draws itself in once.
export function DrawnCheck({ className }: { className?: string }) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2.2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
      className={cn("setup-check size-3.5 shrink-0", className)}
    >
      <path d="M5 12.5l4.5 4.5L19 7.5" />
    </svg>
  );
}

export function Spinner({ className }: { className?: string }) {
  return <Loader2 className={cn("size-3.5 shrink-0 animate-spin text-muted-foreground", className)} aria-hidden />;
}

export const SMALL_BUTTON = "h-6 rounded-[7px] px-2.5 text-[13px] font-normal";
