import { useEffect, useState } from "react";
import {
  AppWindow,
  AudioLines,
  Check,
  ChevronDown,
  ClipboardPaste,
  Copy,
  Eye,
  EyeOff,
  Mic,
  Power,
  RotateCw,
  Settings,
  Square,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { RedactedText } from "@/components/RedactedText";
import { YapStackIcon } from "@/components/YapStackIcon";
import { BACKFILL_STEPS_SECONDS } from "@/lib/backfill";
import { rewindKeeping } from "@/lib/rewind-copy";
import { cn, formatElapsed, formatTime } from "@/lib/utils";
import type { PresenceState, ShellPresence } from "@/lib/tauri";
import type {
  TrayPanelAction,
  TrayPanelDestination,
  TrayPanelItem,
  TrayPanelSnapshot,
} from "@/lib/events";

/** What the last Copy or Paste did to one item, shown in place of its time. */
export type ItemOutcome = { id: string; label: string; ok: boolean };

export interface TrayPanelActions {
  record: () => void;
  stop: () => void;
  startFromEarlier: (seconds: number | "all") => void;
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
  /** Rewind's set length in seconds, for what Ready means on hover. */
  rewindCapacity: number;
  now: number;
  outcome: ItemOutcome | null;
  /** A paste fell back to copying because Accessibility is off. */
  needsAccessibility: boolean;
  /** Also gates Paste: Windows is Copy only. */
  isMac: boolean;
  actions: TrayPanelActions;
}

/** The status dot: green while Rewind is on and nothing is wrong, amber
 *  while capturing. */
const DOT: Record<PresenceState, string> = {
  idle: "bg-muted-foreground/60",
  rewind_on: "bg-ready",
  capture: "bg-capture",
  needs_you: "bg-destructive",
};

const EARLIER_LABEL: Record<(typeof BACKFILL_STEPS_SECONDS)[number], string> = {
  30: "30 s",
  60: "1 min",
  120: "2 min",
  300: "5 min",
};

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

function ItemText({
  item,
  hideText,
  words,
}: {
  item: TrayPanelItem;
  hideText: boolean;
  words: number;
}) {
  if (hideText && item.kind === "dictation") {
    return <RedactedText text={item.text} words={words} />;
  }
  return <>{item.text || "Untitled"}</>;
}

export function TrayPanelView({
  presence,
  snapshot,
  rewindSeconds,
  rewindCapacity,
  now,
  outcome,
  needsAccessibility,
  isMac,
  actions,
}: TrayPanelViewProps) {
  const [earlierOpen, setEarlierOpen] = useState(false);
  const [cursor, setCursor] = useState(-1);

  const hideText = snapshot?.hideText ?? false;
  const session = snapshot?.session ?? null;
  const recording = session !== null && !session.saving;
  const dictating = !session && presence?.state === "capture";
  const items = snapshot
    ? [...(snapshot.latest ? [snapshot.latest] : []), ...snapshot.recent]
    : [];
  const canStartEarlier = !!snapshot?.canRecord && rewindSeconds > 0;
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
          if (earlierOpen) setEarlierOpen(false);
          else actions.close();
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
  const latestOutcome = snapshot?.latest ? outcomeFor(snapshot.latest) : null;

  return (
    <div
      className={cn(
        "flex h-full w-full select-none flex-col overflow-hidden bg-popover text-popover-foreground",
        isMac && "rounded-xl border border-border",
      )}
    >
      <header className="flex h-10 shrink-0 items-center justify-between pl-3 pr-2">
        <div className="flex items-center gap-1.5 text-foreground">
          <YapStackIcon className="size-3.5" />
          <span className="text-sm font-semibold tracking-tight">YapStack</span>
        </div>
        <div className="flex items-center gap-0.5 text-muted-foreground">
          <Button
            variant="ghost"
            size="icon-xs"
            aria-label={hideText ? "Show text" : "Hide text"}
            aria-pressed={hideText}
            title={hideText ? "Show text" : "Hide text"}
            onClick={() => actions.setHideText(!hideText)}
          >
            {hideText ? <EyeOff /> : <Eye />}
          </Button>
          <Button
            variant="ghost"
            size="icon-xs"
            aria-label="Open YapStack"
            title="Open YapStack"
            onClick={() => actions.open("app")}
          >
            <AppWindow />
          </Button>
        </div>
      </header>

      <section aria-label="Status" className="shrink-0 px-3 pb-3">
        {presence && (
          <div
            className="flex min-h-7 items-center gap-2"
            title={
              presence.state === "rewind_on" && rewindCapacity > 0
                ? rewindKeeping(rewindCapacity)
                : undefined
            }
          >
            <span
              aria-hidden
              data-state={presence.state}
              className={cn(
                "size-2 shrink-0 rounded-full transition-colors duration-(--duration-state) ease-(--ease-state)",
                DOT[presence.state],
              )}
            />
            <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
              {presence.title}
              {recording && session.startedAt !== null && (
                <span className="ml-1.5 font-normal tabular-nums">
                  {formatElapsed(now - session.startedAt)}
                </span>
              )}
            </span>
            {presence.action && (
              <Button
                variant="outline"
                size="xs"
                onClick={() => actions.run(presence.action!.kind)}
              >
                {presence.action.label}
              </Button>
            )}
          </div>
        )}
        {(recording ? session.title : presence?.detail) && (
          <p className="truncate pl-4 text-xs text-muted-foreground">
            {recording ? session.title : presence?.detail}
          </p>
        )}

        <div className="mt-2.5">
          {!snapshot ? (
            <p className="text-xs text-muted-foreground">Starting…</p>
          ) : recording ? (
            <div className="flex items-center gap-2">
              <Button size="sm" onClick={actions.stop}>
                <Square className="fill-current" />
                Stop
              </Button>
              <Button
                variant="ghost"
                size="sm"
                onClick={() => actions.open({ session: session.id })}
              >
                Open
              </Button>
            </div>
          ) : session?.saving ? null : dictating ? (
            <p className="text-xs text-muted-foreground">Esc to cancel</p>
          ) : (
            <>
              <div className="flex items-center gap-2">
                <Button
                  size="sm"
                  disabled={!snapshot.canRecord}
                  onClick={actions.record}
                >
                  <span aria-hidden className="size-2 rounded-full bg-capture" />
                  Record
                </Button>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={!canStartEarlier}
                  aria-expanded={earlierOpen}
                  onClick={() => setEarlierOpen((o) => !o)}
                >
                  Start from earlier
                  {rewindSeconds > 0 && (
                    <span className="tabular-nums text-muted-foreground">
                      {formatTime(rewindSeconds)}
                    </span>
                  )}
                  <ChevronDown
                    className={cn(
                      "transition-transform duration-(--duration-state) ease-(--ease-state)",
                      earlierOpen && canStartEarlier && "rotate-180",
                    )}
                  />
                </Button>
              </div>
              {earlierOpen && canStartEarlier && (
                <div className="mt-2 flex flex-wrap items-center gap-1">
                  {BACKFILL_STEPS_SECONDS.filter((s) => s < rewindSeconds).map((s) => (
                    <Button
                      key={s}
                      variant="secondary"
                      size="xs"
                      onClick={() => actions.startFromEarlier(s)}
                    >
                      {EARLIER_LABEL[s]}
                    </Button>
                  ))}
                  <Button
                    variant="secondary"
                    size="xs"
                    onClick={() => actions.startFromEarlier("all")}
                  >
                    All
                    <span className="tabular-nums text-muted-foreground">
                      {formatTime(rewindSeconds)}
                    </span>
                  </Button>
                </div>
              )}
              {presence?.state === "idle" && (
                <p className="mt-2 flex items-center gap-1.5 text-xs text-muted-foreground">
                  Turn on Rewind to keep recent audio.
                  <Button
                    variant="link"
                    size="inline"
                    className="text-xs"
                    onClick={() => actions.run("start_rewind")}
                  >
                    Turn on Rewind
                  </Button>
                </p>
              )}
            </>
          )}
        </div>
      </section>

      {snapshot?.latest && (
        <section
          aria-label="Latest dictation"
          data-active={cursor === 0 || undefined}
          className="shrink-0 border-t border-border px-3 py-2.5 data-[active]:bg-accent/60"
        >
          <p className="line-clamp-2 text-sm leading-snug text-foreground">
            <ItemText item={snapshot.latest} hideText={hideText} words={16} />
          </p>
          <div className="mt-1.5 flex items-center justify-between gap-2">
            <span
              className={cn(
                "truncate text-xs text-muted-foreground",
                latestOutcome && (latestOutcome.ok ? "text-success" : "text-destructive"),
              )}
            >
              {latestOutcome?.label ??
                [snapshot.latest.meta, relativeTime(snapshot.latest.at, now)]
                  .filter(Boolean)
                  .join(" · ")}
            </span>
            <div className="flex shrink-0 items-center gap-1">
              <Button
                variant="outline"
                size="xs"
                onClick={() => actions.copy(snapshot.latest!)}
              >
                <Copy />
                Copy
              </Button>
              {isMac && (
                <Button
                  variant="outline"
                  size="xs"
                  title="Paste into the app you were using (⌘↩)"
                  aria-keyshortcuts="Meta+Enter"
                  onClick={() => actions.paste(snapshot.latest!)}
                >
                  <ClipboardPaste />
                  Paste
                </Button>
              )}
            </div>
          </div>
        </section>
      )}

      {needsAccessibility && (
        <p
          role="status"
          className="shrink-0 border-t border-border px-3 py-2.5 text-xs text-muted-foreground"
        >
          Copied. To paste straight into apps, allow YapStack in Accessibility.{" "}
          <Button
            variant="link"
            size="inline"
            className="text-xs"
            onClick={actions.openAccessibilitySettings}
          >
            Open Accessibility Settings
          </Button>
        </p>
      )}

      <section
        aria-label="Recent"
        className="min-h-0 flex-1 overflow-y-auto border-t border-border py-1"
      >
        {snapshot && snapshot.recent.length === 0 && (
          <p className="px-3 py-6 text-center text-xs text-muted-foreground">
            Dictations and recordings show up here.
          </p>
        )}
        <ul>
          {snapshot?.recent.map((item, i) => {
            const index = snapshot.latest ? i + 1 : i;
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
                  className="flex h-8 w-full items-center gap-2 px-3 text-left outline-none data-[active]:bg-accent"
                >
                  <Icon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                  <span className="min-w-0 flex-1 truncate text-xs text-foreground">
                    <ItemText item={item} hideText={hideText} words={6} />
                  </span>
                  <span
                    className={cn(
                      "shrink-0 text-2xs tabular-nums text-muted-foreground",
                      flash && (flash.ok ? "text-foreground" : "text-destructive"),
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
      </section>

      <footer className="flex h-10 shrink-0 items-center justify-between gap-2 border-t border-border px-2">
        {snapshot?.update ? (
          <Button
            variant="outline"
            size="xs"
            className="min-w-0 rounded-full border-primary/25 px-2.5"
            onClick={() => actions.run("install_update")}
          >
            {snapshot.update.queued ? <Check /> : <RotateCw />}
            <span className="truncate">{snapshot.update.label}</span>
          </Button>
        ) : (
          <span />
        )}
        <div className="flex items-center gap-0.5">
          <Button
            variant="ghost"
            size="xs"
            className="text-muted-foreground"
            onClick={() => actions.open("settings")}
          >
            <Settings />
            Settings
          </Button>
          <Button
            variant="ghost"
            size="xs"
            className="text-muted-foreground"
            onClick={actions.quit}
          >
            <Power />
            Quit
          </Button>
        </div>
      </footer>
    </div>
  );
}
