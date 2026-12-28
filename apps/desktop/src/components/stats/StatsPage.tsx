import { useEffect, useRef, type ReactNode } from "react";
import { ArrowLeft, ChartNoAxesColumn } from "lucide-react";
import { SettingDescription, SettingRow, SettingsSection } from "@/components/settings/SettingRow";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { useCallStats, usePersonalStats } from "@/hooks/usePersonalStats";
import { useScrollPositionMemory } from "@/hooks/useScrollPositionMemory";
import type { PersonalStats, StatsCall, StatsDevice, StatsPeriod } from "@/lib/types";
import { cn } from "@/lib/utils";
import { useAppStore, type StatsPeriodKey } from "@/stores/appStore";
import { DayGrid } from "./DayGrid";
import { minutes, percent, shortDate, usualRange } from "./format";

const PERIODS: { value: StatsPeriodKey; label: string }[] = [
  { value: "thisWeek", label: "This week" },
  { value: "fourWeeks", label: "Last 4 weeks" },
];

/** What `stats.rs` needs before it gives a pace. */
const PACE_NEEDS = { dictations: 10, words: 200 };

/** Recordings listed before "Show all". */
const LISTED = 5;

export function StatsPage() {
  const { stats, error, reload } = usePersonalStats();
  const listFilter = useAppStore((s) => s.listFilter);
  const setListFilter = useAppStore((s) => s.setListFilter);
  const openSession = useAppStore((s) => s.openSession);
  const sessions = useAppStore((s) => s.sessions);
  const { backTo, backToSession } = listFilter;
  const periodKey = listFilter.period ?? "fourWeeks";
  const nothingYet = stats && !stats.hasDictations && !stats.hasRecordings;

  let body: ReactNode;
  if (error) {
    body = (
      <Centered>
        <p role="alert" className="text-center text-sm text-foreground">
          Couldn&apos;t load your stats
        </p>
        <p className="max-w-[60ch] text-center text-xs break-words text-muted-foreground select-text">
          {error}
        </p>
        <Button variant="outline" size="sm" onClick={() => void reload()}>
          Try again
        </Button>
      </Centered>
    );
  } else if (!stats) {
    body = <Loading />;
  } else if (nothingYet) {
    body = (
      <Centered>
        <ChartNoAxesColumn className="h-8 w-8 text-muted-foreground/40" />
        <p className="text-center text-sm text-muted-foreground">Nothing to show yet</p>
        <p className="text-center text-xs text-muted-foreground">
          Dictate or record something to start.
        </p>
      </Centered>
    );
  } else {
    body = <Loaded stats={stats} periodKey={periodKey} />;
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className="flex shrink-0 items-center justify-between border-b px-4 py-2 text-xs">
        <div className="flex items-center gap-2">
          {backToSession && (
            <Button
              variant="ghost"
              size="icon-xs"
              aria-label="Back"
              onClick={async () => {
                // Deleted since: only the list under it is left to go back to.
                if (!sessions.some((s) => s.id === backToSession)) {
                  setListFilter(backTo ?? { type: "all" });
                  return;
                }
                await openSession(backToSession);
                // Only once it has opened: while this page shows, it would change.
                if (useAppStore.getState().currentView === "note-detail") {
                  setListFilter(backTo ?? { type: "all" });
                }
              }}
            >
              <ArrowLeft />
            </Button>
          )}
          <h2 className="flex h-6 items-center gap-1 font-medium text-foreground">
            <ChartNoAxesColumn className="h-3 w-3" />
            Stats
          </h2>
        </div>
        {stats && !error && !nothingYet && (
          <SegmentedControl
            aria-label="Period"
            value={periodKey}
            onValueChange={(period) => setListFilter({ ...listFilter, period })}
            options={PERIODS}
          />
        )}
      </header>
      {body}
    </div>
  );
}

function Centered({ children }: { children: ReactNode }) {
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-4 p-8 pb-20">
      {children}
    </div>
  );
}

/** The column's own top padding, in pixels. */
const TOP_GAP = 24;
const COLUMN = "mx-auto flex w-full max-w-170 flex-col gap-8 px-6 pt-6 pb-12 text-sm";

function Loading() {
  return (
    <div role="status" className={COLUMN}>
      <span className="sr-only">Loading your stats</span>
      {["h-87", "h-64"].map((height) => (
        <div
          key={height}
          className={`${height} animate-pulse rounded-lg border bg-muted/50 motion-reduce:animate-none`}
        />
      ))}
    </div>
  );
}

function Loaded({ stats, periodKey }: { stats: PersonalStats; periodKey: StatsPeriodKey }) {
  const scrollRef = useScrollPositionMemory<HTMLDivElement>("stats");
  const period = stats[periodKey];
  const columnRef = useRef<HTMLDivElement>(null);
  const listFilter = useAppStore((s) => s.listFilter);
  const setListFilter = useAppStore((s) => s.setListFilter);
  const syncing = useAppStore((s) => s.syncConfig.syncEnabled);

  const { focus } = listFilter;
  useEffect(() => {
    if (!focus) return;
    const target = columnRef.current?.querySelector<HTMLElement>(`[data-focus="${focus}"]`);
    const section = target?.closest("section");
    if (section && focus === "usualShare") {
      // Only the page scrolls. `scrollIntoView` would move the window's frame too.
      const page = section.closest('[data-slot="scroll-area-viewport"]');
      const { top } = section.getBoundingClientRect();
      if (page) page.scrollTop += top - page.getBoundingClientRect().top - TOP_GAP;
    }
    target?.focus({ preventScroll: focus === "usualShare" });
    setListFilter({ ...listFilter, focus: undefined });
  }, [focus, listFilter, setListFilter]);

  return (
    <ScrollArea ref={scrollRef} className="min-h-0 flex-1">
      <div ref={columnRef} className={COLUMN}>
        <Dictation stats={stats} period={period} />
        <Sessions stats={stats} period={period} />
        <p className="-mt-4 px-1 text-xs text-muted-foreground">
          {syncing
            ? "Includes what has synced from your other devices."
            : "Only counts what's on this device."}
        </p>
      </div>
    </ScrollArea>
  );
}

function Figures({ children }: { children: ReactNode }) {
  return <dl className="grid grid-cols-3 gap-4 py-3">{children}</dl>;
}

function Figure({ label, value, of }: { label: string; value: string; of?: string }) {
  return (
    <div>
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="text-lg font-semibold tabular-nums">
        {value}
        {of && <span className="text-xs font-normal text-muted-foreground"> {of}</span>}
      </dd>
    </div>
  );
}

/** A length of time in hours, or in minutes below one. */
function LengthFigure({ seconds, of }: { seconds: number; of?: string }) {
  const hours = seconds / 3600;
  if (hours >= 1) {
    const value = hours.toLocaleString(undefined, {
      minimumFractionDigits: 1,
      maximumFractionDigits: 1,
    });
    return <Figure label="Hours" value={value} of={of} />;
  }
  const value = seconds > 0 && seconds < 60 ? "<1" : String(Math.round(seconds / 60));
  return <Figure label="Minutes" value={value} of={of} />;
}

function None({ children }: { children: ReactNode }) {
  return <p className="flex min-h-12 items-center text-muted-foreground">{children}</p>;
}

function Dictation({ stats, period }: { stats: PersonalStats; period: StatsPeriod }) {
  const listFilter = useAppStore((s) => s.listFilter);
  const setListFilter = useAppStore((s) => s.setListFilter);
  if (!stats.hasDictations) {
    return (
      <SettingsSection title="Dictation">
        <None>No dictations yet</None>
      </SettingsSection>
    );
  }
  const { wordsPerMinute, dictations } = stats.pace;
  // Enough was dictated, yet too little of it can be timed.
  const untimed =
    stats.fourWeeks.dictations >= PACE_NEEDS.dictations &&
    stats.fourWeeks.words >= PACE_NEEDS.words;
  return (
    <SettingsSection title="Dictation">
      <Figures>
        <Figure label="Dictations" value={period.dictations.toLocaleString()} />
        <Figure label="Words" value={period.words.toLocaleString()} />
        {(period.timedDictations > 0 || period.dictations === 0) && (
          <LengthFigure
            seconds={period.dictatedSeconds}
            of={
              period.timedDictations < period.dictations
                ? `from ${period.timedDictations.toLocaleString()} of ${period.dictations.toLocaleString()}`
                : undefined
            }
          />
        )}
      </Figures>
      <DayGrid
        days={stats.days.filter((d) => d.date >= period.start)}
        onOpenDay={(day) =>
          setListFilter({ type: "dictation", day, backTo: { ...listFilter, focus: day.date } })
        }
      />
      <Devices stats={stats} period={period} />
      <SettingRow
        label="Pace, including pauses"
        description={
          wordsPerMinute !== null
            ? `From ${dictations} recent dictations of 3 seconds or more`
            : `Shown after ${PACE_NEEDS.dictations} dictations and ${PACE_NEEDS.words} words${
                untimed ? ". Very short dictations don't count." : ""
              }`
        }
        control={
          wordsPerMinute !== null ? (
            <span className="font-semibold tabular-nums">
              {wordsPerMinute.toLocaleString()} words per minute
            </span>
          ) : (
            <span className="text-muted-foreground">Not yet</span>
          )
        }
      />
    </SettingsSection>
  );
}

const DEVICES: Record<StatsDevice, string> = {
  mac: "Mac",
  windows: "Windows",
  iphone: "iPhone",
};

/** Nothing until two kinds of device have dictated: one would repeat the total. */
function Devices({ stats, period }: { stats: PersonalStats; period: StatsPeriod }) {
  const known = stats.fourWeeks.devices.flatMap((d) => d.device ?? []);
  if (known.length < 2 || period.words === 0) return null;
  const words = (device: StatsDevice | null) =>
    period.devices.find((d) => d.device === device)?.words ?? 0;
  const unknown = words(null);
  return (
    <div className="py-3">
      <h4 id="words-by-device">Words by device</h4>
      <dl aria-labelledby="words-by-device" className="mt-1">
        {known.map((device) => (
          <DeviceRow key={device} name={DEVICES[device]} words={words(device)} />
        ))}
        {unknown > 0 && <DeviceRow name="Not known" words={unknown} muted />}
      </dl>
      {unknown > 0 && (
        <SettingDescription>
          Dictated before YapStack noted the device, or on one that needs an update.
        </SettingDescription>
      )}
    </div>
  );
}

function DeviceRow({ name, words, muted }: { name: string; words: number; muted?: boolean }) {
  return (
    <div className="flex items-center justify-between py-1 text-muted-foreground">
      <dt>{name}</dt>
      <dd className={cn("tabular-nums", !muted && "font-semibold text-foreground")}>
        {words.toLocaleString()}
      </dd>
    </div>
  );
}

function Sessions({ stats, period }: { stats: PersonalStats; period: StatsPeriod }) {
  const openSession = useAppStore((s) => s.openSession);
  const listFilter = useAppStore((s) => s.listFilter);
  const setListFilter = useAppStore((s) => s.setListFilter);
  const shares = useCallStats();
  const open = async (id: string) => {
    await openSession(id);
    // Only once it has opened: while this page shows, the focus would move now.
    const now = useAppStore.getState();
    if (now.currentView === "note-detail" && now.selectedSessionId === id) {
      setListFilter({ ...listFilter, focus: id });
    }
  };
  if (period.recordings === 0) {
    return (
      <SettingsSection title="Sessions">
        <None>
          {!stats.hasRecordings
            ? "No recordings yet"
            : period === stats.thisWeek
              ? "No recordings this week"
              : "No recordings in the last 4 weeks"}
        </None>
        {stats.hasRecordings && <UsualShare {...shares} />}
      </SettingsSection>
    );
  }
  const recordings = stats.recordings.filter((r) => r.date >= period.start);
  const shown = listFilter.allRecordings ? recordings : recordings.slice(0, LISTED);
  const calls = new Map(shares.stats?.calls.map((c) => [c.id, c]));
  return (
    <SettingsSection title="Sessions">
      <Figures>
        <Figure label="Recorded" value={period.recordings.toLocaleString()} />
        <LengthFigure seconds={period.recordedSeconds} />
      </Figures>
      <UsualShare {...shares} />
      <ul className="-mx-4 divide-y">
        {shown.map((r) => (
          <li key={r.id}>
            <button
              type="button"
              data-focus={r.id}
              onClick={() => void open(r.id)}
              className="flex min-h-10 w-full items-center gap-4 px-4 py-2 text-left outline-none transition-colors hover:bg-accent/50 focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:ring-inset"
            >
              <span className="min-w-0 flex-1 truncate">{r.title || "Untitled"}</span>
              <span className="w-14 shrink-0 text-xs tabular-nums text-muted-foreground">
                {shortDate(r.date)}
              </span>
              <span className="w-14 shrink-0 text-right text-xs tabular-nums text-muted-foreground">
                {minutes(r.seconds)}
              </span>
              <Share call={calls.get(r.id)} />
            </button>
          </li>
        ))}
      </ul>
      {recordings.length > shown.length && (
        <div className="py-3">
          <Button
            variant="inline"
            size="inline"
            onClick={() => setListFilter({ ...listFilter, allRecordings: true })}
          >
            Show all {recordings.length}
          </Button>
        </div>
      )}
    </SettingsSection>
  );
}

/** Also what the share beside each session means. */
const SHARE_IS = "How much of the talking was you or anyone near you";

function UsualShare({ stats, error, reload }: ReturnType<typeof useCallStats>) {
  const label = (
    <span tabIndex={-1} data-focus="usualShare" className="outline-none">
      Your usual share
    </span>
  );
  if (error) {
    return (
      <SettingRow
        label={label}
        description={<span role="alert">Couldn&apos;t work it out</span>}
        control={
          <Button variant="outline" size="xs" onClick={() => void reload()}>
            Try again
          </Button>
        }
      />
    );
  }
  return (
    <SettingRow
      label={label}
      description={
        !stats
          ? SHARE_IS
          : stats.usual
            ? `${SHARE_IS}, across ${stats.usualCalls} recent calls`
            : `${SHARE_IS}. ${stats.usualCalls} of the 10 calls it needs. Calls from the last 90 days count if they last 10 minutes or more, with 5 minutes of talking between the two sides and no copied lines.`
      }
      control={
        stats?.usual ? (
          <span className="font-semibold tabular-nums">{usualRange(stats.usual)}</span>
        ) : (
          stats && <span className="text-muted-foreground">Not yet</span>
        )
      }
    />
  );
}

/** The user's share of one session, blank where it has none. */
function Share({ call }: { call: StatsCall | undefined }) {
  return (
    <span className="w-19 shrink-0 text-right text-xs tabular-nums">
      {call && call.share === null && <span className="text-muted-foreground">Copied lines</span>}
      {call && call.share !== null && `You ${percent(call.share)}`}
    </span>
  );
}
