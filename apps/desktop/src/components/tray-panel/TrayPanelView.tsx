import { useEffect, useState, type ComponentProps, type ReactNode } from "react";
import {
  AppWindow,
  ArrowDownToLine,
  AudioLines,
  Check,
  ClipboardPaste,
  Copy,
  Eye,
  EyeOff,
  Mic,
  MicOff,
  Square,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { LevelBars } from "@/components/LevelBars";
import { RedactedText } from "@/components/RedactedText";
import { cn, formatElapsed } from "@/lib/utils";
import type { PresenceState, ShellPresence } from "@/lib/tauri";
import type {
  TrayPanelAction,
  TrayPanelDestination,
  TrayPanelItem,
  TrayPanelSnapshot,
} from "@/lib/events";
import { RewindStrip, type StartPoint } from "./RewindStrip";

/** What the last Copy or Paste did to one item, shown in place of its time. */
export type ItemOutcome = { id: string; label: string; ok: boolean };

export interface RewindWaveform {
  bins: number[];
  seconds: number;
}

export interface TrayPanelActions {
  record: () => void;
  stop: () => void;
  startFromEarlier: (at: StartPoint) => void;
  run: (action: TrayPanelAction) => void;
  copy: (item: TrayPanelItem) => void;
  paste: (item: TrayPanelItem) => void;
  openAccessibilitySettings: () => void;
  open: (destination: TrayPanelDestination) => void;
  setHideText: (hide: boolean) => void;
  close: () => void;
  quit: () => void;
}

export interface TrayPanelViewProps {
  presence: ShellPresence | null;
  snapshot: TrayPanelSnapshot | null;
  rewindSeconds: number;
  waveform: RewindWaveform | null;
  now: number;
  outcome: ItemOutcome | null;
  /** A paste fell back to copying because Accessibility is off. */
  needsAccessibility: boolean;
  /** Also gates Paste: Windows is Copy only. */
  isMac: boolean;
  actions: TrayPanelActions;
}

/** Recent rows under the latest dictation: fewer while something is live, so
 *  the capture block can grow without the panel growing. */
const RECENT_IDLE = 4;
const RECENT_LIVE = 3;

/** The status dot: hollow while Rewind listens, amber while capturing. */
const DOT: Record<Exclude<PresenceState, "needs_you">, string> = {
  idle: "bg-muted-foreground/60",
  rewind_on: "shadow-[inset_0_0_0_1.5px_var(--listening)]",
  capture: "bg-capture",
};

/** Row and control highlight: an inset fill, quick in and slower out. */
const HIGHLIGHT =
  "outline-none transition-colors duration-[120ms] hover:bg-foreground/8 hover:duration-[80ms] focus-visible:bg-foreground/8 focus-visible:ring-2 focus-visible:ring-ring/60 active:bg-foreground/12 motion-reduce:transition-none";

function relativeTime(at: number, now: number): string {
  const minutes = Math.floor((now - at) / 60_000);
  if (minutes < 1) return "Just now";
  if (minutes < 60) return `${minutes} min ago`;
  return clockTime(at, now);
}

function clockTime(at: number, now: number): string {
  const date = new Date(at);
  if (date.toDateString() === new Date(now).toDateString()) {
    return date.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  }
  return date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

function ItemText({ item, hideText, words }: { item: TrayPanelItem; hideText: boolean; words: number }) {
  if (hideText && item.kind === "dictation") {
    return <RedactedText text={item.text} words={words} />;
  }
  return <>{item.text || "Untitled"}</>;
}

function Keycap({ children }: { children: ReactNode }) {
  return (
    <kbd className="ml-0.5 inline-flex h-4 min-w-4 items-center justify-center rounded-[4px] px-1 font-sans text-2xs leading-none font-medium opacity-60 shadow-[inset_0_0_0_0.5px_currentColor]">
      {children}
    </kbd>
  );
}

/** The panel's filled button: ink in both themes, 26 pt tall. */
function InkButton({ className, ...props }: ComponentProps<typeof Button>) {
  return (
    <Button
      size="xs"
      className={cn(
        "h-[26px] gap-[7px] rounded-[6px] pr-[11px] pl-[9px] text-menu font-medium has-[>svg]:pl-[9px]",
        className,
      )}
      {...props}
    />
  );
}

function IconAction({
  label,
  shortcut,
  className,
  children,
  ...props
}: ComponentProps<"button"> & { label: string; shortcut?: string }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={shortcut ? `${label}  ${shortcut}` : label}
      className={cn(
        "grid size-6 place-items-center rounded-[6px] text-muted-foreground hover:text-foreground [&_svg]:size-3.5",
        HIGHLIGHT,
        className,
      )}
      {...props}
    >
      {children}
    </button>
  );
}

function Hairline({ isMac, className }: { isMac: boolean; className?: string }) {
  return <div aria-hidden className={cn("mx-3 bg-border", isMac ? "h-[0.5px]" : "h-px", className)} />;
}

export function TrayPanelView({
  presence,
  snapshot,
  rewindSeconds,
  waveform,
  now,
  outcome,
  needsAccessibility,
  isMac,
  actions,
}: TrayPanelViewProps) {
  const [cursor, setCursor] = useState(-1);

  const hideText = snapshot?.hideText ?? false;
  const session = snapshot?.session ?? null;
  const recording = session !== null && !session.saving;
  const dictating = !session && presence?.state === "capture";
  const needsYou = presence?.state === "needs_you";
  const dot = presence && presence.state !== "needs_you" ? presence.state : null;
  const live = recording || dictating;
  const recent = snapshot?.recent.slice(0, live ? RECENT_LIVE : RECENT_IDLE) ?? [];
  const items = [...(snapshot?.latest ? [snapshot.latest] : []), ...recent];
  const activeItem = cursor >= 0 ? items[cursor] : undefined;

  const activate = (item: TrayPanelItem) => {
    if (item.kind === "dictation") actions.copy(item);
    else actions.open({ session: item.id });
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (isMac && e.metaKey && e.key === "Enter") {
        if (e.repeat) return;
        const target = activeItem?.kind === "dictation" ? activeItem : snapshot?.latest;
        if (!target) return;
        e.preventDefault();
        actions.paste(target);
        return;
      }
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      switch (e.key) {
        case "Escape":
          e.preventDefault();
          actions.close();
          break;
        case "ArrowDown":
          e.preventDefault();
          setCursor((c) => Math.min(c + 1, items.length - 1));
          break;
        case "ArrowUp":
          e.preventDefault();
          setCursor((c) => Math.max(c - 1, 0));
          break;
        case "Enter":
          if (!activeItem) return;
          e.preventDefault();
          activate(activeItem);
          break;
        case "r":
        case "R":
          if (recording) actions.stop();
          else if (snapshot?.canRecord && !dictating) actions.record();
          break;
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  const outcomeFor = (item: TrayPanelItem) => (outcome?.id === item.id ? outcome : null);
  const latest = snapshot?.latest ?? null;
  const latestOutcome = latest ? outcomeFor(latest) : null;
  const detail = recording ? session.title : presence?.detail;

  const capture = !snapshot ? (
    <p className="text-menu-meta text-muted-foreground">Starting…</p>
  ) : recording ? (
    <div className="flex items-center gap-2">
      <InkButton onClick={actions.stop}>
        <Square className="size-3 fill-current" />
        Stop
        <Keycap>R</Keycap>
      </InkButton>
      <Button
        variant="ghost"
        size="xs"
        className="h-[26px] rounded-[6px] bg-foreground/6 px-[11px] text-menu font-medium hover:bg-foreground/10"
        onClick={() => actions.open({ session: session.id })}
      >
        Open
      </Button>
      <LevelBars count={7} className="ml-auto text-foreground" />
    </div>
  ) : dictating ? (
    <div className="flex items-center gap-2 text-menu-meta text-muted-foreground">
      <LevelBars count={7} className="text-foreground" />
      <span className="ml-auto">Esc to cancel</span>
    </div>
  ) : session?.saving ? null : (
    <>
      <InkButton disabled={!snapshot.canRecord} onClick={actions.record}>
        <span aria-hidden className="size-2 rounded-full bg-capture" />
        Record
        <Keycap>R</Keycap>
      </InkButton>
      {rewindSeconds > 0 ? (
        <RewindStrip
          bins={waveform?.bins ?? []}
          seconds={waveform?.seconds ?? 0}
          kept={rewindSeconds}
          onStart={actions.startFromEarlier}
        />
      ) : (
        presence?.state === "idle" && (
          <p className="mt-2.5 flex items-center gap-1.5 text-menu-meta text-muted-foreground">
            Turn on Rewind to keep recent audio.
            <Button
              variant="link"
              size="inline"
              className="text-menu-meta"
              onClick={() => actions.run("start_rewind")}
            >
              Turn on Rewind
            </Button>
          </p>
        )
      )}
    </>
  );

  return (
    <div
      className={cn(
        "flex max-h-[560px] w-full select-none flex-col overflow-hidden bg-panel text-menu text-foreground",
        isMac ? "rounded-[12px] shadow-[inset_0_0_0_0.5px_var(--border)]" : "rounded-[8px]",
      )}
    >
      <section aria-label="Status" className="shrink-0 px-3 pt-2.5">
        <div className="flex min-h-[22px] items-center gap-2">
          {needsYou ? (
            <MicOff aria-hidden className="size-3.5 shrink-0 text-destructive" />
          ) : (
            dot && (
              <span
                aria-hidden
                data-state={dot}
                className={cn(
                  "mx-[3px] size-2 shrink-0 rounded-full transition-colors duration-(--duration-state) ease-(--ease-state)",
                  DOT[dot],
                )}
              />
            )
          )}
          <span className="min-w-0 truncate font-semibold tracking-[-0.005em]">
            {presence?.title}
            {recording && session.startedAt !== null && (
              <span className="ml-1.5 font-medium tabular-nums">{formatElapsed(now - session.startedAt)}</span>
            )}
          </span>
          <div className="-mr-[5px] ml-auto flex shrink-0 gap-0.5">
            <IconAction
              label={hideText ? "Show text" : "Hide text"}
              aria-pressed={hideText}
              onClick={() => actions.setHideText(!hideText)}
              className="aria-pressed:bg-foreground/6 aria-pressed:text-foreground"
            >
              {hideText ? <EyeOff /> : <Eye />}
            </IconAction>
            <IconAction label="Open YapStack" onClick={() => actions.open("app")}>
              <AppWindow />
            </IconAction>
          </div>
        </div>
        {detail && <p className="ml-[22px] truncate text-menu-meta text-muted-foreground">{detail}</p>}
        {needsYou && presence.action && (
          <InkButton className="mt-2 ml-[22px]" onClick={() => actions.run(presence.action!.kind)}>
            {presence.action.label}
          </InkButton>
        )}
      </section>

      {!needsYou && (
        <section
          aria-label="Capture"
          key={recording ? "recording" : dictating ? "dictating" : "idle"}
          className="shrink-0 animate-in px-3 pt-3 pb-1 fade-in duration-[120ms]"
        >
          {capture}
        </section>
      )}

      <Hairline isMac={isMac} className="mt-3" />

      {latest && (
        <section aria-label="Latest dictation" className="shrink-0 px-3 pt-1.5">
          <div
            data-active={cursor === 0 || undefined}
            className={cn("-mx-1.5 flex gap-2 rounded-[8px] px-1.5 py-[7px] focus-within:bg-foreground/8 data-[active]:bg-foreground/8", HIGHLIGHT)}
          >
            <Mic aria-hidden className="mt-[1.5px] size-3.5 shrink-0 text-muted-foreground" />
            <div className="min-w-0 flex-1">
              <p className="line-clamp-2 text-pretty">
                <ItemText item={latest} hideText={hideText} words={16} />
              </p>
              <div className="mt-[3px] flex min-h-[22px] items-center gap-1.5 text-menu-meta text-muted-foreground">
                {latestOutcome ? (
                  <span
                    className={cn(
                      "inline-flex animate-in items-center gap-1 font-medium fade-in slide-in-from-bottom-0.5 duration-[180ms]",
                      latestOutcome.ok ? "text-foreground" : "text-destructive",
                    )}
                  >
                    {latestOutcome.ok && <Check aria-hidden className="size-3" />}
                    {latestOutcome.label}
                  </span>
                ) : (
                  <span className="truncate">
                    {[latest.meta ?? "Dictation", relativeTime(latest.at, now)].join(" · ")}
                  </span>
                )}
                <span className="ml-auto flex shrink-0 gap-0.5">
                  <IconAction label="Copy" shortcut={isMac ? "⌘C" : "Ctrl+C"} onClick={() => actions.copy(latest)}>
                    <Copy />
                  </IconAction>
                  {isMac && (
                    <IconAction
                      label="Paste"
                      shortcut="⌘↩"
                      aria-keyshortcuts="Meta+Enter"
                      onClick={() => actions.paste(latest)}
                    >
                      <ClipboardPaste />
                    </IconAction>
                  )}
                </span>
              </div>
            </div>
          </div>
        </section>
      )}

      {needsAccessibility && (
        <p role="status" className="shrink-0 px-3 pt-1.5 text-menu-meta text-muted-foreground">
          Copied. To paste straight into apps, allow YapStack in Accessibility.{" "}
          <Button
            variant="link"
            size="inline"
            className="text-menu-meta"
            onClick={actions.openAccessibilitySettings}
          >
            Open Accessibility Settings
          </Button>
        </p>
      )}

      <section aria-label="Recent" className="min-h-0 flex-1 overflow-y-auto px-3 py-2">
        {snapshot && snapshot.recent.length === 0 && !latest && (
          <p className="py-4 text-center text-menu-meta text-muted-foreground">
            Dictations and recordings show up here.
          </p>
        )}
        {recent.length > 0 && (
          <>
            <h2 className="mb-[3px] text-menu-meta font-semibold text-muted-foreground">Recent</h2>
            <ul className="-mx-1.5">
              {recent.map((item, i) => {
                const index = latest ? i + 1 : i;
                const flash = outcomeFor(item);
                const Icon = item.kind === "dictation" ? Mic : AudioLines;
                return (
                  <li key={item.id}>
                    <button
                      type="button"
                      data-active={cursor === index || undefined}
                      onClick={() => activate(item)}
                      onMouseMove={() => setCursor(index)}
                      title={item.kind === "dictation" ? "Copy" : "Open"}
                      className={cn(
                        "flex h-7 w-full items-center gap-2 rounded-[6px] px-1.5 text-left data-[active]:bg-foreground/8",
                        HIGHLIGHT,
                      )}
                    >
                      <Icon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                      <span className="min-w-0 flex-1 truncate">
                        <ItemText item={item} hideText={hideText} words={6} />
                      </span>
                      <span
                        className={cn(
                          "shrink-0 text-menu-meta tabular-nums text-muted-foreground",
                          flash && (flash.ok ? "font-medium text-foreground" : "text-destructive"),
                        )}
                      >
                        {flash?.label ??
                          [item.kind === "session" ? item.meta : null, clockTime(item.at, now)]
                            .filter(Boolean)
                            .join(" · ")}
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
          </>
        )}
      </section>

      <Hairline isMac={isMac} />
      <footer className="flex shrink-0 items-center gap-1 px-3 py-1.5 text-xs">
        {snapshot?.update && (
          <button
            type="button"
            onClick={() => actions.run("install_update")}
            className={cn("-ml-1.5 inline-flex h-6 min-w-0 items-center gap-[7px] rounded-[6px] px-1.5", HIGHLIGHT)}
          >
            {snapshot.update.queued ? (
              <Check aria-hidden className="size-3.5 shrink-0" />
            ) : (
              <ArrowDownToLine aria-hidden className="size-3.5 shrink-0" />
            )}
            <span className="truncate">{snapshot.update.label}</span>
          </button>
        )}
        <span className="flex-1" />
        <button
          type="button"
          onClick={() => actions.open("settings")}
          className={cn("h-6 rounded-[6px] px-[7px] text-muted-foreground hover:text-foreground", HIGHLIGHT)}
        >
          {isMac ? "Settings…" : "Settings"}
        </button>
        <button
          type="button"
          onClick={actions.quit}
          className={cn("-mr-[7px] h-6 rounded-[6px] px-[7px] text-muted-foreground hover:text-foreground", HIGHLIGHT)}
        >
          Quit
        </button>
      </footer>
    </div>
  );
}
