import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import type { StatsDay } from "@/lib/types";
import { localDay, plural, shortDate } from "./format";

/// The outline stays full strength at every level, so the lightest day is as
/// easy to see as the darkest.
const FILL = ["", "bg-chart-5/25", "bg-chart-5/60", "bg-chart-5"];

function Mark({ level, className }: { level: number; className?: string }) {
  return (
    <span
      data-level={level}
      className={cn("block h-2 rounded-full border border-chart-5", FILL[level], className)}
    />
  );
}

function describe(day: StatsDay): string {
  const date = localDay(day.date).toLocaleDateString(undefined, {
    weekday: "long",
    month: "long",
    day: "numeric",
  });
  return day.dictations === 0
    ? `${date}: no dictations`
    : `${date}: ${plural(day.dictations, "dictation")}, ${plural(day.words, "word")}`;
}

function DayCell({
  day,
  first,
  today,
  showWords,
  onOpen,
}: {
  day: StatsDay;
  first: boolean;
  today: boolean;
  showWords: boolean;
  onOpen: (day: StatsDay) => void;
}) {
  const date = localDay(day.date);
  const label = today
    ? "Today"
    : first || date.getDate() === 1
      ? shortDate(day.date)
      : date.getDate();
  const body = (
    <>
      <span className="sr-only">{describe(day)}</span>
      <span aria-hidden="true">
        <span className={cn("block truncate", today && "font-semibold text-foreground")}>
          {label}
        </span>
        <Mark level={day.level} className="my-0.5" />
        {showWords && (
          <span className="block">{day.dictations > 0 ? day.words.toLocaleString() : "\u00a0"}</span>
        )}
      </span>
    </>
  );
  const cell = "block w-full rounded-sm p-1 text-left text-2xs/4 tabular-nums text-muted-foreground";
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        {day.dictations > 0 ? (
          <button
            type="button"
            data-focus={day.date}
            onClick={() => onOpen(day)}
            className={cn(
              cell,
              "outline-none transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50",
            )}
          >
            {body}
          </button>
        ) : (
          <div className={cell}>{body}</div>
        )}
      </TooltipTrigger>
      <TooltipContent aria-hidden="true">{describe(day)}</TooltipContent>
    </Tooltip>
  );
}

/// A row per week from Monday, one mark per day, and each week's words at its end
/// when there are several to compare. `days` starts on a Monday and
/// ends today, so the rest of this week stays blank.
export function DayGrid({
  days,
  onOpenDay,
}: {
  days: StatsDay[];
  onOpenDay: (day: StatsDay) => void;
}) {
  const weeks: StatsDay[][] = [];
  for (let i = 0; i < days.length; i += 7) weeks.push(days.slice(i, i + 7));
  const oneWeek = weeks.length === 1;
  // Any Monday will do: only the weekday names are read.
  const weekdays = Array.from({ length: 7 }, (_, i) => new Date(2024, 0, 1 + i));

  return (
    <div className="py-3">
      <table className="-mx-1 w-[calc(100%+0.5rem)] table-fixed border-separate border-spacing-0">
        <caption className="sr-only">Words dictated each day</caption>
        <thead>
          <tr>
            {weekdays.map((d) => (
              <th
                key={d.getDay()}
                scope="col"
                className="px-1 pb-1 text-left text-2xs/4 font-normal text-muted-foreground"
              >
                {d.toLocaleDateString(undefined, { weekday: "short" })}
              </th>
            ))}
            {!oneWeek && (
              <th
                scope="col"
                className="px-1 pb-1 text-right text-2xs/4 font-normal text-muted-foreground"
              >
                Words
              </th>
            )}
          </tr>
        </thead>
        <tbody>
          {weeks.map((week, w) => (
            <tr key={week[0].date}>
              {weekdays.map((_, i) => {
                const day = week[i];
                return (
                  <td key={i} className="p-0 align-top">
                    {day && (
                      <DayCell
                        day={day}
                        first={w === 0 && i === 0}
                        today={day === days[days.length - 1]}
                        showWords={oneWeek}
                        onOpen={onOpenDay}
                      />
                    )}
                  </td>
                );
              })}
              {!oneWeek && (
                <td className="p-1 text-right align-top text-2xs/4 tabular-nums">
                  <span className="sr-only">Week of {shortDate(week[0].date)}: </span>
                  {week.reduce((n, day) => n + day.words, 0).toLocaleString()}
                </td>
              )}
            </tr>
          ))}
        </tbody>
      </table>
      <div
        aria-hidden="true"
        className="mt-2 flex flex-wrap items-center gap-x-4 gap-y-1 text-2xs/4 text-muted-foreground"
      >
        <span className="flex items-center gap-1.5">
          <Mark level={0} className="w-4" />
          No dictation
        </span>
        <span className="flex items-center gap-1.5">
          Fewer words
          {[1, 2, 3].map((level) => (
            <Mark key={level} level={level} className="w-4" />
          ))}
          More
        </span>
        {oneWeek && <span>Numbers are words</span>}
      </div>
    </div>
  );
}
