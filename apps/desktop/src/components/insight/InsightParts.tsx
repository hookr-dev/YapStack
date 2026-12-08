import { useEffect, useState, type ComponentProps, type ReactNode } from "react";
import { Check, ChevronDown } from "lucide-react";
import type { InsightStateEvent } from "@/lib/events";
import { RedactedText } from "@/components/RedactedText";
import { cn, press, relativeTime } from "@/lib/utils";

/** What the drawer and the torn-off card send back to main. */
export interface InsightActions {
  pick: (id: string) => void;
  /** Turn insights off for this recording. */
  off: () => void;
  openAISettings: () => void;
}

function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 5000);
    return () => window.clearInterval(timer);
  }, [active]);
  return now;
}

export function HudIconButton({ className, ...props }: ComponentProps<"button">) {
  return (
    <button
      type="button"
      data-act
      className={cn(
        "grid size-[26px] shrink-0 place-items-center rounded-[7px] text-hud-muted outline-none transition-colors duration-[120ms] hover:bg-hud-foreground/10 hover:text-hud-foreground focus-visible:ring-2 focus-visible:ring-hud-foreground/50 [&_svg]:size-3.5",
        className,
      )}
      {...props}
    />
  );
}

/**
 * The header row both surfaces share: the Insight picker's switch, how old
 * the result is, and the surface's own tools at the end. `lead` goes before
 * the switch (the card's grip).
 */
export function InsightHeader({
  insight,
  picking,
  onTogglePicker,
  lead,
  tools,
  className,
  ...props
}: {
  insight: InsightStateEvent;
  picking: boolean;
  onTogglePicker: () => void;
  lead?: ReactNode;
  tools: ReactNode;
} & ComponentProps<"div">) {
  const now = useNow(insight.generatedAt !== null);
  const updating = insight.status === "running";
  const age = updating ? (insight.content ? "Updating…" : "Writing…") : insight.generatedAt ? relativeTime(Date.parse(insight.generatedAt), now) : null;
  return (
    <div className={cn("flex h-[34px] items-center gap-2", className)} {...props}>
      {lead}
      <button
        type="button"
        data-act
        aria-expanded={picking}
        aria-haspopup="listbox"
        onClick={press(onTogglePicker)}
        className="-ml-1.5 inline-flex min-w-0 items-center gap-1 rounded-[6px] px-1.5 py-1 text-[13px] leading-4 font-semibold text-hud-foreground outline-none transition-colors duration-[120ms] hover:bg-hud-foreground/10 focus-visible:ring-2 focus-visible:ring-hud-foreground/50"
      >
        <span className="truncate">{insight.insightName}</span>
        <ChevronDown
          aria-hidden
          className={cn(
            "size-3 shrink-0 opacity-60 transition-transform duration-(--duration-state) ease-(--ease-state)",
            picking && "rotate-180",
          )}
        />
      </button>
      {age && (
        <span
          className={cn(
            "shrink-0 text-[11px] leading-[14px] text-hud-muted tabular-nums",
            updating && "animate-pulse motion-reduce:animate-none",
          )}
        >
          {age}
        </span>
      )}
      <span className="ml-auto flex shrink-0 items-center gap-0.5">{tools}</span>
    </div>
  );
}

/** Picks the Current Insight, or turns insights off for this recording. */
export function InsightPicker({
  insight,
  actions,
}: {
  insight: InsightStateEvent;
  actions: InsightActions;
}) {
  const row =
    "flex h-7 w-full items-center gap-2 rounded-[6px] px-2 text-left text-[13px] leading-4 outline-none transition-colors duration-[120ms] hover:bg-hud-foreground/10 focus-visible:ring-2 focus-visible:ring-hud-foreground/50";
  return (
    <div role="listbox" aria-label="Insights" className="-mx-2 flex flex-col gap-px pb-1">
      {insight.slots.map((slot) => {
        const current = slot.id === insight.currentInsightId;
        return (
          <button
            key={slot.id}
            type="button"
            role="option"
            aria-selected={current}
            data-act
            onClick={press(() => actions.pick(slot.id))}
            className={cn(row, current ? "font-semibold text-hud-foreground" : "text-hud-foreground/85")}
          >
            <span className="min-w-0 flex-1 truncate">{slot.name}</span>
            {current && <Check aria-hidden className="size-3.5 shrink-0" />}
          </button>
        );
      })}
      <span aria-hidden className="mx-2 my-1 h-px bg-hud-edge" />
      <button type="button" data-act onClick={press(actions.off)} className={cn(row, "text-hud-muted")}>
        Off for this recording
      </button>
    </div>
  );
}

/** The result, or what stands in for it: waiting, an error, or bars when
 *  Hide text is on. */
export function InsightContent({
  insight,
  actions,
}: {
  insight: InsightStateEvent;
  actions: InsightActions;
}) {
  if (insight.status === "error" && insight.error) {
    return (
      <div className="flex flex-col items-start gap-2.5 text-[13px] leading-[19px] text-hud-foreground">
        <p>
          <span className="font-semibold text-hud-destructive">Couldn't update the insight.</span>{" "}
          {insight.error} Your recording is fine.
        </p>
        <button
          type="button"
          data-act
          onClick={press(actions.openAISettings)}
          className="inline-flex h-[26px] items-center rounded-[6px] bg-hud-foreground px-[11px] text-[13px] font-medium text-notch outline-none transition-opacity duration-[120ms] hover:opacity-90 focus-visible:ring-2 focus-visible:ring-hud-foreground/50 active:opacity-80"
        >
          Open Settings
        </button>
      </div>
    );
  }
  if (!insight.content || !insight.html) {
    return (
      <p className="text-[13px] leading-[19px] text-hud-muted">
        {insight.status === "running" ? "Writing the first result…" : "The first result comes once there's enough to go on."}
      </p>
    );
  }
  if (insight.hideText) {
    return (
      <p className="text-[13px] leading-[19px]">
        <RedactedText text={insight.content} words={80} barClassName="bg-hud-foreground/16" />
      </p>
    );
  }
  return (
    <div
      className={cn(
        "ai-chat-markdown markdown-overlay markdown-hud text-[13px] leading-[19px] text-hud-foreground transition-opacity duration-(--duration-state) ease-(--ease-state)",
        insight.status === "running" && "opacity-50",
      )}
      // Sanitized in main by markdownToBasicHtml (DOMPurify).
      dangerouslySetInnerHTML={{ __html: insight.html }}
    />
  );
}
