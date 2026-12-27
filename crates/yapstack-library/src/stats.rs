//! The person's own stats: how much they dictated and recorded, by local day.
//! Counts and durations only. Nothing here is sent anywhere; the anonymous
//! product analytics is a separate thing and never sees these numbers.
//!
//! A row belongs to the local day its UTC timestamp falls on in the zone of
//! `now`, using the offset in force at that moment, so a day is 23 or 25 hours
//! long when the clocks change. The database doesn't keep the zone a row was
//! made in, so after travel older rows are read in the new zone.

use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone};
use rusqlite::Connection;
use unicode_segmentation::UnicodeSegmentation;

use crate::sql::Sql;
use crate::time::{at, db_time, parse_db};
use crate::Result;

const WEEKS: i64 = 4;

/// Pace covers the newest dictations at least this long, in seconds and words.
const PACE_MIN_SECONDS: f64 = 3.0;
const PACE_MIN_WORDS: u32 = 5;
const PACE_SAMPLE: u32 = 100;
/// Below either of these, pace swings too much to show.
const PACE_SHOWN_FROM_DICTATIONS: u32 = 10;
const PACE_SHOWN_FROM_WORDS: u32 = 200;

/// Shades a day with dictations can have; a day without any is level 0.
const SHADES: u32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct Stats {
    /// Whether the library holds any dictation or recording at all, however old.
    pub has_dictations: bool,
    pub has_recordings: bool,
    pub this_week: Period,
    /// This week and the three before it.
    pub four_weeks: Period,
    /// Every day of the four weeks up to today, oldest first. The first is a
    /// Monday.
    pub days: Vec<Day>,
    pub pace: Pace,
    /// The recordings of the four weeks, newest first.
    pub recordings: Vec<Recording>,
}

/// Totals from a Monday up to today.
#[derive(Clone, Debug, PartialEq)]
pub struct Period {
    pub start: NaiveDate,
    /// Days so far, today included.
    pub days: u32,
    pub dictations: u32,
    pub words: u32,
    pub active_days: u32,
    pub recordings: u32,
    pub recorded_seconds: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Day {
    pub date: NaiveDate,
    pub dictations: u32,
    pub words: u32,
    /// 0 without a dictation, else 1 to 3 by thirds of the busiest day's words.
    pub level: u8,
    /// The day as a half-open span of database timestamps.
    pub start_utc: String,
    pub end_utc: String,
}

/// Total words over total minutes, pauses included, for the newest dictations
/// that have a duration. iPhone dictations have none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pace {
    /// `None` until there is enough to go on.
    pub words_per_minute: Option<u32>,
    pub dictations: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recording {
    pub id: String,
    pub title: String,
    pub date: NaiveDate,
    pub seconds: f64,
}

/// Words by Unicode segmentation (UAX #29), not by spaces. Scripts written
/// without spaces, such as Chinese, count by character.
pub fn word_count(text: &str) -> u32 {
    text.unicode_words().count() as u32
}

fn monday_of(date: NaiveDate) -> NaiveDate {
    date - Duration::days(date.weekday().num_days_from_monday().into())
}

/// The first day of the four weeks up to `today`.
pub(crate) fn first_day(today: NaiveDate) -> NaiveDate {
    monday_of(today) - Duration::weeks(WEEKS - 1)
}

pub fn stats<Tz: TimeZone>(conn: &Connection, now: &DateTime<Tz>) -> Result<Stats> {
    let tz = now.timezone();
    let today = now.date_naive();
    let monday = monday_of(today);
    let first = first_day(today);
    let midnight = |date| db_time(&at(&tz, date, 0));
    let local_date = |db: &str| parse_db(db).map(|t| t.with_timezone(&tz).date_naive());

    let mut days: Vec<Day> = first
        .iter_days()
        .take_while(|date| *date <= today)
        .map(|date| Day {
            date,
            dictations: 0,
            words: 0,
            level: 0,
            start_utc: midnight(date),
            end_utc: midnight(date + Duration::days(1)),
        })
        .collect();

    let since = midnight(first);
    for (created_at, text) in dictations_since(&since).rows(conn, |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        if text.trim().is_empty() {
            continue;
        }
        // A clock ahead of this one can put a row after today; it shows then.
        let day = local_date(&created_at)
            .and_then(|date| usize::try_from((date - first).num_days()).ok())
            .and_then(|i| days.get_mut(i));
        if let Some(day) = day {
            day.dictations += 1;
            day.words += word_count(&text);
        }
    }
    let busiest = days.iter().map(|d| d.words).max().unwrap_or(0);
    for day in days.iter_mut().filter(|d| d.dictations > 0) {
        day.level = (day.words * SHADES)
            .div_ceil(busiest.max(1))
            .clamp(1, SHADES) as u8;
    }

    let recordings: Vec<Recording> = recordings_since(&since)
        .rows(conn, |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<f64>>(3)?,
            ))
        })?
        .into_iter()
        .filter_map(|(id, title, created_at, seconds)| {
            Some(Recording {
                id,
                title,
                date: local_date(&created_at).filter(|date| *date <= today)?,
                seconds: seconds.unwrap_or(0.0),
            })
        })
        .collect();

    let exists = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, bool>(0));
    Ok(Stats {
        has_dictations: exists(
            "SELECT EXISTS (SELECT 1 FROM dictation_history \
             WHERE trim(input_text, char(9, 10, 13, 32)) <> '')",
        )?,
        has_recordings: exists(&format!("SELECT EXISTS ({FINISHED_RECORDINGS})"))?,
        this_week: period(monday, &days, &recordings),
        four_weeks: period(first, &days, &recordings),
        pace: pace(conn)?,
        days,
        recordings,
    })
}

fn period(start: NaiveDate, days: &[Day], recordings: &[Recording]) -> Period {
    let days = days.iter().filter(|d| d.date >= start);
    let recordings = recordings.iter().filter(|r| r.date >= start);
    Period {
        start,
        days: days.clone().count() as u32,
        dictations: days.clone().map(|d| d.dictations).sum(),
        words: days.clone().map(|d| d.words).sum(),
        active_days: days.filter(|d| d.dictations > 0).count() as u32,
        recordings: recordings.clone().count() as u32,
        recorded_seconds: recordings.map(|r| r.seconds).sum(),
    }
}

fn dictations_since(since: &str) -> Sql {
    let mut sql = Sql::new("SELECT created_at, input_text FROM dictation_history");
    sql.bind(" WHERE created_at >= ?", since.to_owned());
    sql
}

/// Id, title, start, length in seconds and source of every finished recording.
/// Ends in a `WHERE` that takes more conditions.
///
/// A session's duration already adds up its parts when it was resumed. The
/// parts stand in where none was saved, as when another device marked a
/// stranded session complete.
pub(crate) const FINISHED_RECORDINGS: &str =
    "SELECT s.id, s.title, s.created_at, COALESCE(NULLIF(s.duration_seconds, 0), \
     (SELECT SUM(p.duration_seconds) FROM session_audio_parts p WHERE p.session_id = s.id)), \
     s.source FROM sessions s \
     WHERE s.session_type = 'transcription' AND s.status = 'completed'";

pub(crate) fn recordings_since(since: &str) -> Sql {
    let mut sql = Sql::new(FINISHED_RECORDINGS);
    sql.bind(" AND s.created_at >= ?", since.to_owned())
        .push(" ORDER BY s.created_at DESC, s.id DESC");
    sql
}

fn pace(conn: &Connection) -> Result<Pace> {
    let mut stmt = conn.prepare(
        "SELECT input_text, wav_duration_seconds FROM dictation_history \
         WHERE wav_duration_seconds >= ?1 ORDER BY created_at DESC, id DESC",
    )?;
    let mut rows = stmt.query([PACE_MIN_SECONDS])?;
    let (mut dictations, mut words, mut seconds) = (0, 0, 0.0);
    while dictations < PACE_SAMPLE {
        let Some(row) = rows.next()? else { break };
        let spoken = word_count(&row.get::<_, String>(0)?);
        if spoken >= PACE_MIN_WORDS {
            dictations += 1;
            words += spoken;
            seconds += row.get::<_, f64>(1)?;
        }
    }
    let enough = dictations >= PACE_SHOWN_FROM_DICTATIONS && words >= PACE_SHOWN_FROM_WORDS;
    Ok(Pace {
        words_per_minute: enough.then(|| (f64::from(words) * 60.0 / seconds).round() as u32),
        dictations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{seed_large, Fixture};
    use crate::sql::assert_no_full_scan;
    use chrono::{FixedOffset, NaiveDateTime, Offset, Utc};
    use rusqlite::params;

    /// A zone whose clocks change once, at `change` UTC.
    #[derive(Clone, Copy, Debug)]
    struct Zone {
        change: NaiveDateTime,
        before: i32,
        after: i32,
    }

    #[derive(Clone, Copy, Debug)]
    struct ZoneOffset {
        zone: Zone,
        fixed: FixedOffset,
    }

    impl Offset for ZoneOffset {
        fn fix(&self) -> FixedOffset {
            self.fixed
        }
    }

    impl Zone {
        fn new(change: &str, before: i32, after: i32) -> Self {
            Zone {
                change: NaiveDateTime::parse_from_str(change, "%Y-%m-%d %H:%M:%S").unwrap(),
                before,
                after,
            }
        }

        fn offset(self, hours: i32) -> ZoneOffset {
            ZoneOffset {
                zone: self,
                fixed: FixedOffset::east_opt(hours * 3600).unwrap(),
            }
        }

        fn now(self, utc: &str) -> DateTime<Zone> {
            parse_db(utc).unwrap().with_timezone(&self)
        }
    }

    impl TimeZone for Zone {
        type Offset = ZoneOffset;
        fn from_offset(offset: &ZoneOffset) -> Self {
            offset.zone
        }
        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> ZoneOffset {
            self.offset(if *utc < self.change {
                self.before
            } else {
                self.after
            })
        }
        fn offset_from_utc_date(&self, utc: &NaiveDate) -> ZoneOffset {
            self.offset_from_utc_datetime(&utc.and_hms_opt(0, 0, 0).unwrap())
        }
        fn offset_from_local_datetime(
            &self,
            local: &NaiveDateTime,
        ) -> chrono::LocalResult<ZoneOffset> {
            let before = *local - Duration::hours(self.before.into()) < self.change;
            let after = *local - Duration::hours(self.after.into()) >= self.change;
            match (before, after) {
                (true, true) => chrono::LocalResult::Ambiguous(
                    self.offset(self.before),
                    self.offset(self.after),
                ),
                (true, false) => chrono::LocalResult::Single(self.offset(self.before)),
                (false, true) => chrono::LocalResult::Single(self.offset(self.after)),
                (false, false) => chrono::LocalResult::None,
            }
        }
        fn offset_from_local_date(&self, local: &NaiveDate) -> chrono::LocalResult<ZoneOffset> {
            self.offset_from_local_datetime(&local.and_hms_opt(0, 0, 0).unwrap())
        }
    }

    fn date(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn day<'a>(stats: &'a Stats, on: &str) -> &'a Day {
        stats.days.iter().find(|d| d.date == date(on)).unwrap()
    }

    /// `words` words of text.
    fn say(words: usize) -> String {
        vec!["word"; words].join(" ")
    }

    impl Fixture {
        fn heard(&self, id: &str, at: &str, heard: &str, seconds: Option<f64>) {
            self.dictation(
                id,
                "paste",
                at,
                "Polished into something else entirely.",
                heard,
            );
            self.conn()
                .execute(
                    "UPDATE dictation_history SET wav_duration_seconds = ?2 WHERE id = ?1",
                    params![id, seconds],
                )
                .unwrap();
        }
    }

    /// Thursday 3 December 2026, 15:20 at UTC+01:00.
    fn thursday() -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339("2026-12-03T15:20:00+01:00").unwrap()
    }

    #[test]
    fn words_follow_unicode_not_spaces() {
        assert_eq!(word_count("I can't make 3.5 pm, sorry!"), 6);
        assert_eq!(word_count("one\u{a0}two\nthree—four"), 4);
        assert_eq!(word_count(" … ?! "), 0);
        assert_eq!(word_count("Zażółć gęślą jaźń"), 3);
        assert_eq!(word_count("今日は"), 3);
    }

    #[test]
    fn a_hand_counted_library() {
        let fx = Fixture::new();
        // Local midnight is 23:00 UTC. The four weeks open on Monday 9 November.
        fx.heard("before", "2026-11-08 22:59:59", "not counted", Some(9.0));
        fx.heard("first", "2026-11-08 23:00:00", "just in time", Some(9.0));
        // Monday 30 November opens this week.
        fx.heard("sunday", "2026-11-29 22:59:59", "last week still", None);
        fx.heard("monday", "2026-11-29 23:00:00", "this week now then", None);
        // Two devices on one day; the iPhone's has no duration.
        fx.heard(
            "mac",
            "2026-12-03 08:00:00",
            "one two three four five",
            Some(4.0),
        );
        fx.heard("iphone", "2026-12-03 08:00:00", "six seven", None);
        // Nothing was said.
        fx.heard("empty", "2026-12-03 09:00:00", "", Some(5.0));
        fx.heard("blank", "2026-12-02 09:00:00", " \n\t ", Some(5.0));
        // Another device's clock runs a day ahead.
        fx.heard("ahead", "2026-12-04 09:00:00", "from tomorrow", None);

        let s = stats(fx.conn(), &thursday()).unwrap();
        assert_eq!(s.days.len(), 25, "9 November to 3 December");
        assert_eq!(s.days[0].date, date("2026-11-09"));
        assert_eq!(s.days.last().unwrap().date, date("2026-12-03"));
        assert_eq!(
            s.this_week,
            Period {
                start: date("2026-11-30"),
                days: 4,
                dictations: 3,
                words: 11,
                active_days: 2,
                recordings: 0,
                recorded_seconds: 0.0,
            }
        );
        assert_eq!(
            s.four_weeks,
            Period {
                start: date("2026-11-09"),
                days: 25,
                dictations: 5,
                words: 17,
                active_days: 4,
                recordings: 0,
                recorded_seconds: 0.0,
            }
        );
        let counts = |on| (day(&s, on).dictations, day(&s, on).words);
        assert_eq!(counts("2026-11-09"), (1, 3));
        assert_eq!(counts("2026-11-29"), (1, 3));
        assert_eq!(counts("2026-11-30"), (1, 4));
        assert_eq!(counts("2026-12-02"), (0, 0));
        assert_eq!(counts("2026-12-03"), (2, 7));
        assert_eq!(day(&s, "2026-12-03").start_utc, "2026-12-02 23:00:00");
        assert_eq!(day(&s, "2026-12-03").end_utc, "2026-12-03 23:00:00");
        assert!(s.has_dictations && !s.has_recordings);
    }

    #[test]
    fn a_monday_starts_a_new_week_and_a_sunday_ends_one() {
        let fx = Fixture::new();
        fx.heard("d", "2026-12-06 12:00:00", "on a sunday", None);
        let at = |t: &str| stats(fx.conn(), &parse_db(t).unwrap()).unwrap();
        let sunday = at("2026-12-06 23:59:59");
        assert_eq!((sunday.this_week.days, sunday.this_week.words), (7, 3));
        assert_eq!(sunday.days.len(), 28);
        let monday = at("2026-12-07 00:00:00");
        assert_eq!((monday.this_week.days, monday.this_week.words), (1, 0));
        assert_eq!((monday.days.len(), monday.four_weeks.words), (22, 3));
    }

    #[test]
    fn days_change_length_with_the_clocks() {
        // New York goes from UTC-5 to UTC-4 on Sunday 8 March 2026.
        let spring = Zone::new("2026-03-08 07:00:00", -5, -4);
        let fx = Fixture::new();
        fx.heard("sat", "2026-03-08 04:59:59", "a", None);
        fx.heard("sun-first", "2026-03-08 05:00:00", "a b", None);
        fx.heard("sun-last", "2026-03-09 03:59:59", "a b c", None);
        // The offset from before the change would still call this Sunday.
        fx.heard("mon", "2026-03-09 04:00:00", "a b c d", None);
        let s = stats(fx.conn(), &spring.now("2026-03-10 12:00:00")).unwrap();
        let words = |s: &Stats, on| day(s, on).words;
        assert_eq!(words(&s, "2026-03-07"), 1);
        assert_eq!(words(&s, "2026-03-08"), 5);
        assert_eq!(words(&s, "2026-03-09"), 4);
        assert_eq!(s.this_week.words, 4);
        let sunday = day(&s, "2026-03-08");
        assert_eq!(sunday.start_utc, "2026-03-08 05:00:00");
        assert_eq!(sunday.end_utc, "2026-03-09 04:00:00", "23 hours");

        // And back on Sunday 1 November 2026: 01:30 comes twice, both Sunday.
        let autumn = Zone::new("2026-11-01 06:00:00", -4, -5);
        let fx = Fixture::new();
        fx.heard("once", "2026-11-01 05:30:00", "a", None);
        fx.heard("twice", "2026-11-01 06:30:00", "a b", None);
        fx.heard("late", "2026-11-02 04:59:59", "a b c", None);
        let s = stats(fx.conn(), &autumn.now("2026-11-02 12:00:00")).unwrap();
        assert_eq!(day(&s, "2026-11-01").dictations, 3);
        assert_eq!(words(&s, "2026-11-01"), 6);
        assert_eq!(
            day(&s, "2026-11-01").end_utc,
            "2026-11-02 05:00:00",
            "25 hours"
        );
    }

    #[test]
    fn a_day_without_a_midnight_starts_at_its_first_moment() {
        // The clocks jump from 00:00 to 01:00 on Sunday 6 September 2026.
        let zone = Zone::new("2026-09-06 04:00:00", -4, -3);
        let fx = Fixture::new();
        fx.heard("sat", "2026-09-06 03:59:59", "a", None);
        fx.heard("sun", "2026-09-06 04:00:00", "a b", None);
        let s = stats(fx.conn(), &zone.now("2026-09-06 15:00:00")).unwrap();
        assert_eq!(day(&s, "2026-09-05").words, 1);
        assert_eq!(day(&s, "2026-09-05").end_utc, "2026-09-06 04:00:00");
        assert_eq!(day(&s, "2026-09-06").words, 2);
    }

    #[test]
    fn levels_are_thirds_of_the_busiest_day() {
        let fx = Fixture::new();
        for (id, at, words) in [
            ("a", "2026-11-30 12:00:00", 1),
            ("b", "2026-12-01 12:00:00", 100),
            ("c", "2026-12-02 12:00:00", 101),
            ("d", "2026-12-03 12:00:00", 300),
        ] {
            fx.heard(id, at, &say(words), None);
        }
        // Something was said, but no words.
        fx.heard("e", "2026-11-20 12:00:00", "?!", None);
        let s = stats(fx.conn(), &thursday()).unwrap();
        let levels = |s: &Stats| {
            [
                "2026-11-20",
                "2026-11-30",
                "2026-12-01",
                "2026-12-02",
                "2026-12-03",
            ]
            .map(|on| day(s, on).level)
        };
        assert_eq!(levels(&s), [1, 1, 1, 2, 3]);
        assert_eq!(day(&s, "2026-11-21").level, 0);
        fx.exec("DELETE FROM dictation_history WHERE id <> 'e'");
        assert_eq!(
            levels(&stats(fx.conn(), &thursday()).unwrap()),
            [1, 0, 0, 0, 0]
        );
    }

    #[test]
    fn pace_divides_the_totals_and_waits_for_enough() {
        let fx = Fixture::new();
        let pace = || stats(fx.conn(), &thursday()).unwrap().pace;
        // Nine of 20 words in 10 s, one of 20 words in 30 s: 200 words in 2 minutes.
        // The average of each one's own pace would be 112.
        for i in 0..9 {
            fx.heard(
                &format!("d{i}"),
                "2026-01-05 12:00:00",
                &say(20),
                Some(10.0),
            );
        }
        let waiting = Pace {
            words_per_minute: None,
            dictations: 9,
        };
        assert_eq!(pace(), waiting);
        // None of these can be used: no duration, too short, too few words, empty.
        fx.heard("iphone", "2026-12-01 12:00:00", &say(500), None);
        fx.heard("short", "2026-12-01 12:00:00", &say(20), Some(2.99));
        fx.heard("few", "2026-12-01 12:00:00", &say(4), Some(10.0));
        fx.heard("empty", "2026-12-01 12:00:00", "", Some(10.0));
        assert_eq!(pace(), waiting);
        fx.heard("d9", "2026-01-05 12:00:00", &say(19), Some(30.0));
        assert_eq!(pace().words_per_minute, None, "199 words");
        fx.exec("DELETE FROM dictation_history WHERE id = 'd9'");
        fx.heard("d9", "2026-01-05 12:00:00", &say(20), Some(30.0));
        assert_eq!(
            pace(),
            Pace {
                words_per_minute: Some(100),
                dictations: 10
            }
        );
        // The edges count: 3 s and 5 words. Then only the newest hundred.
        for i in 0..100 {
            fx.heard(&format!("n{i}"), "2026-11-30 12:00:00", &say(5), Some(3.0));
        }
        fx.heard("newest-iphone", "2026-12-02 12:00:00", &say(50), None);
        assert_eq!(
            pace(),
            Pace {
                words_per_minute: Some(100),
                dictations: 100
            }
        );
        fx.exec(
            "UPDATE dictation_history SET wav_duration_seconds = 6 WHERE wav_duration_seconds = 3",
        );
        assert_eq!(pace().words_per_minute, Some(50));
    }

    #[test]
    fn recordings_are_finished_sessions_with_their_whole_length() {
        let fx = Fixture::new();
        fx.recorded("old", "Before", "2026-11-08 22:00:00", 600.0);
        fx.recorded("last-week", "Planning", "2026-11-25 10:00:00", 1200.0);
        fx.recorded("resumed", "Interview", "2026-12-01 10:00:00", 900.0);
        fx.recorded("stranded", "Recovered", "2026-12-02 10:00:00", 0.0);
        fx.recorded("live", "Now", "2026-12-03 14:00:00", 60.0);
        fx.recorded("unknown", "No length", "2026-12-03 09:00:00", 0.0);
        fx.note_only("note", "Typed", "2026-12-01 11:00:00");
        fx.exec(
            "UPDATE sessions SET status = 'recording' WHERE id = 'live'; \
             UPDATE sessions SET duration_seconds = NULL WHERE id IN ('stranded', 'unknown'); \
             INSERT INTO session_audio_parts (id, session_id, part_index, file_path, format, \
             duration_seconds, sample_rate, created_at) VALUES \
             ('p1', 'resumed', 0, 'a', 'wav', 300, 16000, ''), \
             ('p2', 'resumed', 1, 'b', 'wav', 600, 16000, ''), \
             ('p3', 'stranded', 0, 'c', 'wav', 100, 16000, ''), \
             ('p4', 'stranded', 1, 'd', 'wav', 50, 16000, '');",
        );
        let s = stats(fx.conn(), &thursday()).unwrap();
        let listed: Vec<_> = s
            .recordings
            .iter()
            .map(|r| (r.id.as_str(), r.seconds))
            .collect();
        assert_eq!(
            listed,
            [
                ("unknown", 0.0),
                ("stranded", 150.0),
                ("resumed", 900.0),
                ("last-week", 1200.0)
            ]
        );
        assert_eq!(
            (s.this_week.recordings, s.this_week.recorded_seconds),
            (3, 1050.0)
        );
        assert_eq!(
            (s.four_weeks.recordings, s.four_weeks.recorded_seconds),
            (4, 2250.0)
        );
        assert!(s.has_recordings && !s.has_dictations);
    }

    #[test]
    fn an_empty_library_has_nothing_and_an_old_one_says_so() {
        let fx = Fixture::new();
        fx.heard("blank", "2026-12-01 12:00:00", " \n", None);
        fx.note_only("note", "Typed", "2026-12-01 11:00:00");
        let s = stats(fx.conn(), &thursday()).unwrap();
        assert!(!s.has_dictations && !s.has_recordings);
        fx.heard("old", "2025-01-01 12:00:00", "long ago", None);
        fx.recorded("old", "Old", "2025-01-01 12:00:00", 60.0);
        let s = stats(fx.conn(), &thursday()).unwrap();
        assert!(s.has_dictations && s.has_recordings);
        assert_eq!((s.four_weeks.dictations, s.four_weeks.recordings), (0, 0));
    }

    #[test]
    fn the_queries_use_the_time_indexes() {
        let fx = Fixture::new();
        for sql in [
            dictations_since("2026-11-09 00:00:00"),
            recordings_since("2026-11-09 00:00:00"),
        ] {
            assert_no_full_scan(&sql.plan(fx.conn()));
        }
    }

    /// `cargo test --release -p yapstack-library -- --ignored --nocapture stats_timing`
    #[test]
    #[ignore]
    fn stats_timing() {
        let fx = Fixture::new();
        seed_large(&fx, 4_900, 1_000);
        fx.exec("DELETE FROM dictation_history");
        let text = say(120);
        let tx = fx.conn().unchecked_transaction().unwrap();
        for i in 0..3_000 {
            tx.execute(
                "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, \
                 output_action, wav_duration_seconds, created_at) \
                 VALUES ('t' || ?1, 's', 'Quick', ?2, ?2, 'paste', 40, datetime('now', ?3))",
                params![i, text, format!("-{} minutes", i * 9)],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        let count = |table: &str| -> i64 {
            fx.conn()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        let mut took: Vec<_> = (0..21)
            .map(|_| {
                let start = std::time::Instant::now();
                stats(fx.conn(), &Utc::now()).unwrap();
                start.elapsed()
            })
            .collect();
        let first = took[0];
        took.sort();
        println!(
            "{} segments, {} dictations of 120 words: first {first:?}, median {:?}, slowest {:?}",
            count("segments"),
            count("dictation_history"),
            took[10],
            took[20]
        );
    }
}
