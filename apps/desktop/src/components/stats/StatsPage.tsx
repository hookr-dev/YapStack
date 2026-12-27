import { useEffect, useRef, type ReactNode } from "react";
import { ChartNoAxesColumn } from "lucide-react";
import { SettingRow, SettingsSection } from "@/components/settings/SettingRow";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { useCallStats, usePersonalStats } from "@/hooks/usePersonalStats";
import { useScrollPositionMemory } from "@/hooks/useScrollPositionMemory";
import type { CallStats, PersonalStats, StatsPeriod } from "@/lib/types";
import { useAppStore, type StatsPeriodKey } from "@/stores/appStore";
import { DayGrid } from "./DayGrid";
import { minutes, percent, shortDate, usualRange } from "./format";
import { ShareBar } from "./marks";

const PERIODS: { value: StatsPeriodKey; label: string }[] = [
  { value: "thisWeek", label: "This week" },
  { value: "fourWeeks", label: "Last 4 weeks" },
];

/** Recordings and calls listed before "Show all". */
const LISTED = 5;

export function StatsPage() {
  const { stats, error, reload } = usePersonalStats();
  const listFilter = useAppStore((s) => s.listFilter);
  const setListFilter = useAppStore((s) => s.setListFilter);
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
        <h2 className="flex h-6 items-center gap-1 font-medium text-foreground">
          <ChartNoAxesColumn className="h-3 w-3" />
          Stats
        </h2>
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
  const calls = useCallStats();
  const columnRef = useRef<HTMLDivElement>(null);
  const listFilter = useAppStore((s) => s.listFilter);
  const setListFilter = useAppStore((s) => s.setListFilter);

  // Calls comes last, so it can only be scrolled to the top once it's in.
  const { focus } = listFilter;
  const ready = focus !== "calls" || !!calls.stats || !!calls.error;
  useEffect(() => {
    if (!focus || !ready) return;
    const target = columnRef.current?.querySelector<HTMLElement>(`[data-focus="${focus}"]`);
    if (target && focus === "calls") {
      // Only the page scrolls. `scrollIntoView` would move the window's frame too.
      const page = target.closest('[data-slot="scroll-area-viewport"]');
      const { top } = target.getBoundingClientRect();
      if (page) page.scrollTop += top - page.getBoundingClientRect().top - TOP_GAP;
    }
    target?.focus({ preventScroll: focus === "calls" });
    setListFilter({ ...listFilter, focus: undefined });
  }, [focus, ready, listFilter, setListFilter]);

  return (
    <ScrollArea ref={scrollRef} className="min-h-0 flex-1">
      <div ref={columnRef} className={COLUMN}>
        <Dictation stats={stats} period={period} />
        <Sessions stats={stats} period={period} />
        {stats.hasRecordings && (
          <Calls {...calls} period={period} thisWeek={period === stats.thisWeek} />
        )}
        <p className="-mt-4 px-1 text-xs text-muted-foreground">Worked out on this device.</p>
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
  const untimed = stats.fourWeeks.dictations >= 10 && stats.fourWeeks.words >= 200;
  return (
    <SettingsSection title="Dictation">
      <Figures>
        <Figure label="Dictations" value={period.dictations.toLocaleString()} />
        <Figure label="Words" value={period.words.toLocaleString()} />
        <Figure
          label="Active days"
          value={period.activeDays.toLocaleString()}
          of={`of ${period.days}`}
        />
      </Figures>
      <DayGrid
        days={stats.days.filter((d) => d.date >= period.start)}
        onOpenDay={(day) => 
          setListFilter({ type: "dictation", day, backTo: { ...listFilter, focus: day.date } })
        }
      />
      <SettingRow
        label="Pace, including pauses"
        description={
          wordsPerMinute !== null
            ? `From ${dictations} recent dictations of 3 seconds or more`
            : `Shown after 10 dictations and 200 words${
                untimed ? ". iPhone and very short dictations don't count." : ""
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

const ROW =
  "flex min-h-10 w-full items-center gap-4 px-4 py-2 text-left outline-none transition-colors hover:bg-accent/50 focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:ring-inset";

function Sessions({ stats, period }: { stats: PersonalStats; period: StatsPeriod }) {
  const openSession = useAppStore((s) => s.openSession);
  const listFilter = useAppStore((s) => s.listFilter);
  const setListFilter = useAppStore((s) => s.setListFilter);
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
      </SettingsSection>
    );
  }
  const recordings = stats.recordings.filter((r) => r.date >= period.start);
  const shown = listFilter.allRecordings ? recordings : recordings.slice(0, LISTED);
  const hours = period.recordedSeconds / 3600;
  return (
    <SettingsSection title="Sessions">
      <Figures>
        <Figure label="Recorded" value={period.recordings.toLocaleString()} />
        {hours >= 1 ? (
          <Figure
            label="Hours"
            value={hours.toLocaleString(undefined, {
              minimumFractionDigits: 1,
              maximumFractionDigits: 1,
            })}
          />
        ) : (
          <Figure
            label="Minutes"
            value={Math.round(period.recordedSeconds / 60).toLocaleString()}
          />
        )}
      </Figures>
      <ul className="-mx-4 divide-y">
        {shown.map((r) => (
          <li key={r.id}>
            <button
              type="button"
              onClick={() => void openSession(r.id)}
              className={ROW}
            >
              <span className="min-w-0 flex-1 truncate">{r.title || "Untitled"}</span>
              <span className="w-14 shrink-0 text-xs tabular-nums text-muted-foreground">
                {shortDate(r.date)}
              </span>
              <span className="w-14 shrink-0 text-right text-xs tabular-nums text-muted-foreground">
                {minutes(r.seconds)}
              </span>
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

function Calls({
  stats,
  error,
  reload,
  period,
  thisWeek,
}: ReturnType<typeof useCallStats> & { period: StatsPeriod; thisWeek: boolean }) {
  const openSession = useAppStore((s) => s.openSession);
  const setSessionStatsFor = useAppStore((s) => s.setSessionStatsFor);
  const listFilter = useAppStore((s) => s.listFilter);
  const setListFilter = useAppStore((s) => s.setListFilter);

  let body: ReactNode;
  if (error) {
    body = (
      <div className="flex min-h-12 items-center justify-between gap-4">
        <p role="alert">Couldn&apos;t load your calls</p>
        <Button variant="outline" size="xs" onClick={() => void reload()}>
          Try again
        </Button>
      </div>
    );
  } else if (!stats) {
    body = (
      <div role="status" className="h-64 animate-pulse motion-reduce:animate-none">
        <span className="sr-only">Loading your calls</span>
      </div>
    );
  } else {
    const calls = stats.calls.filter((c) => c.date >= period.start);
    const shown = listFilter.allCalls ? calls : calls.slice(0, LISTED);
    body = (
      <>
        <UsualShare stats={stats} />
        {calls.length === 0 ? (
          <None>{thisWeek ? "No calls this week" : "No calls in the last 4 weeks"}</None>
        ) : (
          <ul className="-mx-4 divide-y">
            {shown.map((c) => (
              <li key={c.id}>
                <button
                  type="button"
                  onClick={() => {
                    setSessionStatsFor(c.id);
                    void openSession(c.id);
                  }}
                  className={ROW}
                >
                  <span className="min-w-0 flex-1 truncate">{c.title || "Untitled"}</span>
                  <span className="w-14 shrink-0 text-xs tabular-nums text-muted-foreground">
                    {shortDate(c.date)}
                  </span>
                  {c.share === null ? (
                    <span className="w-56 shrink-0 text-right text-xs text-muted-foreground">
                      Copied lines
                    </span>
                  ) : (
                    <>
                      <ShareBar share={c.share} className="w-40 shrink-0" />
                      <span className="w-12 shrink-0 text-right text-xs tabular-nums">
                        <span className="sr-only">You spoke </span>
                        {percent(c.share)}
                      </span>
                    </>
                  )}
                </button>
              </li>
            ))}
          </ul>
        )}
        {calls.length > shown.length && (
          <div className="py-3">
            <Button
              variant="inline"
              size="inline"
              onClick={() => setListFilter({ ...listFilter, allCalls: true })}
            >
              Show all {calls.length}
              <span className="sr-only"> calls</span>
            </Button>
          </div>
        )}
      </>
    );
  }
  return (
    <SettingsSection
      title={
        <span tabIndex={-1} data-focus="calls" className="outline-none">
          Calls
        </span>
      }
      description="Your share of the talking, in calls of 10 minutes or more with both sides recorded"
    >
      {body}
    </SettingsSection>
  );
}

function UsualShare({ stats: { usual, usualCalls } }: { stats: CallStats }) {
  return (
    <SettingRow
      label="Your usual share"
      description={usual ? `Your last ${usualCalls} calls` : "Shown after 10 calls"}
      control={
        usual ? (
          <span className="font-semibold tabular-nums">{usualRange(usual)}</span>
        ) : (
          <span className="text-muted-foreground">Not yet</span>
        )
      }
    />
  );
}
