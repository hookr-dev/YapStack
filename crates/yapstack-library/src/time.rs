//! Time windows in the user's local time, and the conversions between the
//! database's UTC text and what an agent reads.

use chrono::{
    DateTime, Datelike, Duration, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime,
    TimeZone, Utc, Weekday,
};
use serde::{Deserialize, Serialize, Serializer};

use crate::{Error, Result};

/// The database's timestamp format: SQLite `datetime('now')`, UTC.
const DB_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Newest,
    Oldest,
}

/// A half-open span of time, `[start, end)`, echoed back with every result
/// that used it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Window {
    #[serde(serialize_with = "iso")]
    pub start: DateTime<FixedOffset>,
    #[serde(serialize_with = "iso")]
    pub end: DateTime<FixedOffset>,
    pub described: String,
}

const ACCEPTED: &str = "Accepted: today, yesterday, this week, last week, last N days, \
     a weekday name (the most recent one), YYYY-MM-DD, and for a single day \
     a trailing morning, afternoon or evening (\"yesterday morning\"). \
     Or pass start and end as ISO dates or date-times.";

impl Window {
    /// The window a tool call asks for: a `when` keyword, or ISO `start` and
    /// `end`, or neither (no window).
    pub fn from_args<Tz: TimeZone>(
        when: Option<&str>,
        start: Option<&str>,
        end: Option<&str>,
        now: &DateTime<Tz>,
    ) -> Result<Option<Window>> {
        match (when, start, end) {
            (None, None, None) => Ok(None),
            (Some(when), None, None) => Window::when(when, now).map(Some),
            (None, start, end) => Window::iso(start, end, now).map(Some),
            (Some(_), _, _) => Err(Error::Invalid(
                "pass either when, or start and end, not both".into(),
            )),
        }
    }

    pub fn when<Tz: TimeZone>(text: &str, now: &DateTime<Tz>) -> Result<Window> {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let tz = now.timezone();
        let today = now.date_naive();
        let unknown =
            || Error::Invalid(format!("\"{text}\" isn't a time window I know. {ACCEPTED}"));

        let span = |from: NaiveDate, days: i64| {
            Window::new(
                at(&tz, from, 0),
                at(&tz, from + Duration::days(days), 0),
                Some(text),
            )
        };
        let monday = monday_of(today);
        match words.as_slice() {
            ["this", "week"] => return Ok(span(monday, 7)),
            ["last", "week"] => return Ok(span(monday - Duration::days(7), 7)),
            ["last", n, "days"] => {
                let n: i64 = n
                    .parse()
                    .ok()
                    .filter(|n| (1..=366).contains(n))
                    .ok_or_else(unknown)?;
                return Ok(span(today - Duration::days(n - 1), n));
            }
            _ => {}
        }

        let (day_words, part) = match words.as_slice() {
            ["this", part] => (&["today"][..], Some(*part)),
            [rest @ .., last] if day_part(last).is_some() => (rest, Some(*last)),
            all => (all, None),
        };
        let day = match day_words {
            ["today"] => today,
            ["yesterday"] => today - Duration::days(1),
            [word] => match (weekday(word), NaiveDate::parse_from_str(word, "%Y-%m-%d")) {
                (Some(wd), _) => {
                    let back = (today.weekday().num_days_from_monday() + 7
                        - wd.num_days_from_monday())
                        % 7;
                    today - Duration::days(back as i64)
                }
                (None, Ok(date)) => date,
                (None, Err(_)) => return Err(unknown()),
            },
            _ => return Err(unknown()),
        };
        match part {
            None => Ok(span(day, 1)),
            Some(part) => {
                let (from, to) = day_part(part).ok_or_else(unknown)?;
                Ok(Window::new(
                    at(&tz, day, from),
                    at(&tz, day, 0) + Duration::hours(to),
                    Some(text),
                ))
            }
        }
    }

    /// `start` and `end` as RFC 3339, a local `YYYY-MM-DDTHH:MM[:SS]`, or a
    /// local `YYYY-MM-DD`. A date-only `end` includes that whole day. A
    /// missing `start` means the beginning of the library; a missing `end`
    /// means now.
    pub fn iso<Tz: TimeZone>(
        start: Option<&str>,
        end: Option<&str>,
        now: &DateTime<Tz>,
    ) -> Result<Window> {
        let tz = now.timezone();
        let begin = match start {
            Some(s) => parse_instant(&tz, s, false)?,
            None => Utc.timestamp_opt(0, 0).unwrap().with_timezone(&tz),
        };
        let finish = match end {
            Some(s) => parse_instant(&tz, s, true)?,
            None => now.clone(),
        };
        if finish <= begin {
            return Err(Error::Invalid("end must be after start".into()));
        }
        Ok(Window::new(begin, finish, None))
    }

    fn new<Tz: TimeZone>(start: DateTime<Tz>, end: DateTime<Tz>, asked: Option<&str>) -> Window {
        let (start, end) = (start.fixed_offset(), end.fixed_offset());
        let span = if start.date_naive() == end.date_naive()
            || end.time() == NaiveTime::MIN
                && end.date_naive() == start.date_naive().succ_opt().unwrap()
        {
            let to = if end.time() == NaiveTime::MIN {
                "24:00".to_owned()
            } else {
                end.format("%H:%M").to_string()
            };
            format!(
                "{}, {}–{to}",
                start.format("%a %-d %b %Y"),
                start.format("%H:%M")
            )
        } else {
            format!(
                "{} to {}",
                start.format("%a %-d %b %Y %H:%M"),
                end.format("%a %-d %b %Y %H:%M")
            )
        };
        Window {
            start,
            end,
            described: match asked {
                Some(asked) => format!("{asked}: {span} (UTC{})", start.format("%:z")),
                None => format!("{span} (UTC{})", start.format("%:z")),
            },
        }
    }

    pub(crate) fn db_start(&self) -> String {
        db_time(&self.start)
    }

    pub(crate) fn db_end(&self) -> String {
        db_time(&self.end)
    }
}

fn day_part(word: &str) -> Option<(u32, i64)> {
    match word {
        "morning" => Some((5, 12)),
        "afternoon" => Some((12, 17)),
        "evening" => Some((17, 24)),
        _ => None,
    }
}

fn weekday(word: &str) -> Option<Weekday> {
    match word {
        "monday" | "mon" => Some(Weekday::Mon),
        "tuesday" | "tue" | "tues" => Some(Weekday::Tue),
        "wednesday" | "wed" => Some(Weekday::Wed),
        "thursday" | "thu" | "thurs" => Some(Weekday::Thu),
        "friday" | "fri" => Some(Weekday::Fri),
        "saturday" | "sat" => Some(Weekday::Sat),
        "sunday" | "sun" => Some(Weekday::Sun),
        _ => None,
    }
}

/// The Monday that opens `date`'s week.
pub(crate) fn monday_of(date: NaiveDate) -> NaiveDate {
    date - Duration::days(date.weekday().num_days_from_monday().into())
}

/// `hour` o'clock local time on `date`, or the first valid instant after it
/// when a daylight-saving jump skips that hour.
pub(crate) fn at<Tz: TimeZone>(tz: &Tz, date: NaiveDate, hour: u32) -> DateTime<Tz> {
    (hour..hour + 3)
        .find_map(|h| {
            date.and_hms_opt(h, 0, 0)
                .and_then(|t| tz.from_local_datetime(&t).earliest())
        })
        .unwrap_or_else(|| tz.from_utc_datetime(&date.and_hms_opt(hour, 0, 0).unwrap()))
}

fn parse_instant<Tz: TimeZone>(tz: &Tz, s: &str, is_end: bool) -> Result<DateTime<Tz>> {
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Ok(t.with_timezone(tz));
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(s, fmt) {
            if let Some(t) = tz.from_local_datetime(&naive).earliest() {
                return Ok(t);
            }
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let date = if is_end {
            date + Duration::days(1)
        } else {
            date
        };
        return Ok(at(tz, date, 0));
    }
    Err(Error::Invalid(format!(
        "\"{s}\" isn't an ISO date or date-time, such as 2026-12-02 or 2026-12-02T14:30"
    )))
}

pub(crate) fn db_time<Tz: TimeZone>(t: &DateTime<Tz>) -> String {
    t.with_timezone(&Utc).format(DB_FORMAT).to_string()
}

/// The instant a database timestamp names, or `None` for any other text.
pub(crate) fn parse_db(db: &str) -> Option<DateTime<Utc>> {
    NaiveDateTime::parse_from_str(db, DB_FORMAT)
        .ok()
        .map(|naive| Utc.from_utc_datetime(&naive))
}

/// A database timestamp as local ISO 8601 with offset. Text that isn't a
/// database timestamp passes through unchanged.
pub(crate) fn local_time(db: &str) -> String {
    match parse_db(db) {
        Some(t) => iso_text(&t.with_timezone(&Local)),
        None => db.to_owned(),
    }
}

fn iso_text<Tz: TimeZone>(t: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    t.format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

fn iso<S: Serializer>(t: &DateTime<FixedOffset>, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_str(&iso_text(t))
}

/// An offset into a recording as `m:ss`, or `h:mm:ss` from an hour on.
pub fn format_offset(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `90`, `1:30` or `1:01:30` as seconds into a recording.
pub fn parse_offset(text: &str) -> Result<f64> {
    let parts: Option<Vec<u64>> = text.trim().split(':').map(|p| p.parse().ok()).collect();
    let seconds = match parts.as_deref() {
        Some([s]) => Some(*s),
        Some([m, s]) if *s < 60 => Some(m * 60 + s),
        Some([h, m, s]) if *m < 60 && *s < 60 => Some(h * 3600 + m * 60 + s),
        _ => None,
    };
    seconds.map(|s| s as f64).ok_or_else(|| {
        Error::Invalid(format!(
            "\"{text}\" isn't an offset; use seconds, m:ss or h:mm:ss"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Thursday 3 December 2026, 15:20 at UTC+01:00.
    fn now() -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339("2026-12-03T15:20:00+01:00").unwrap()
    }

    fn span(when: &str) -> (String, String) {
        let w = Window::when(when, &now()).unwrap();
        (iso_text(&w.start), iso_text(&w.end))
    }

    #[test]
    fn keywords_resolve_to_local_day_spans() {
        let day = |d: &str, e: &str| (format!("{d}T00:00:00+01:00"), format!("{e}T00:00:00+01:00"));
        assert_eq!(span("today"), day("2026-12-03", "2026-12-04"));
        assert_eq!(span("Yesterday"), day("2026-12-02", "2026-12-03"));
        assert_eq!(span("this week"), day("2026-11-30", "2026-12-07"));
        assert_eq!(span("last week"), day("2026-11-23", "2026-11-30"));
        assert_eq!(span("last 7 days"), day("2026-11-27", "2026-12-04"));
        assert_eq!(span("tuesday"), day("2026-12-01", "2026-12-02"));
        assert_eq!(span("wednesday"), day("2026-12-02", "2026-12-03"));
        assert_eq!(span("thu"), day("2026-12-03", "2026-12-04"));
        assert_eq!(span("fri"), day("2026-11-27", "2026-11-28"));
        assert_eq!(span("2026-10-31"), day("2026-10-31", "2026-11-01"));
    }

    #[test]
    fn day_parts_narrow_a_single_day() {
        assert_eq!(
            span("yesterday morning"),
            (
                "2026-12-02T05:00:00+01:00".into(),
                "2026-12-02T12:00:00+01:00".into()
            )
        );
        assert_eq!(
            span("this evening"),
            (
                "2026-12-03T17:00:00+01:00".into(),
                "2026-12-04T00:00:00+01:00".into()
            )
        );
        assert_eq!(
            span("monday afternoon"),
            (
                "2026-11-30T12:00:00+01:00".into(),
                "2026-11-30T17:00:00+01:00".into()
            )
        );
    }

    #[test]
    fn unknown_phrases_are_refused_with_the_accepted_forms() {
        for bad in [
            "last fortnight",
            "next week",
            "last 0 days",
            "morning",
            "tuesday next",
            "",
        ] {
            match Window::when(bad, &now()) {
                Err(Error::Invalid(msg)) => assert!(msg.contains("Accepted:"), "{bad}: {msg}"),
                other => panic!("{bad}: expected Invalid, got {other:?}"),
            }
        }
    }

    #[test]
    fn iso_bounds_take_dates_and_date_times() {
        let w = Window::iso(Some("2026-12-01"), Some("2026-12-02"), &now()).unwrap();
        assert_eq!(iso_text(&w.start), "2026-12-01T00:00:00+01:00");
        assert_eq!(iso_text(&w.end), "2026-12-03T00:00:00+01:00");
        let w = Window::iso(Some("2026-12-01T09:30"), None, &now()).unwrap();
        assert_eq!(iso_text(&w.start), "2026-12-01T09:30:00+01:00");
        assert_eq!(w.end, now());
        assert_eq!(w.db_start(), "2026-12-01 08:30:00");
        assert!(Window::iso(Some("2026-12-02"), Some("2026-12-01"), &now()).is_err());
        assert!(Window::from_args(Some("today"), Some("2026-12-01"), None, &now()).is_err());
    }

    #[test]
    fn window_describes_itself() {
        let w = Window::when("yesterday", &now()).unwrap();
        assert_eq!(
            w.described,
            "yesterday: Wed 2 Dec 2026, 00:00–24:00 (UTC+01:00)"
        );
        let w = Window::when("this week", &now()).unwrap();
        assert_eq!(
            w.described,
            "this week: Mon 30 Nov 2026 00:00 to Mon 7 Dec 2026 00:00 (UTC+01:00)"
        );
    }

    #[test]
    fn offsets_round_trip() {
        assert_eq!(format_offset(0.0), "0:00");
        assert_eq!(format_offset(905.7), "15:05");
        assert_eq!(format_offset(3725.0), "1:02:05");
        assert_eq!(parse_offset("15:05").unwrap(), 905.0);
        assert_eq!(parse_offset("1:02:05").unwrap(), 3725.0);
        assert_eq!(parse_offset("90").unwrap(), 90.0);
        assert!(parse_offset("1:75").is_err());
        assert!(parse_offset("soon").is_err());
    }
}
