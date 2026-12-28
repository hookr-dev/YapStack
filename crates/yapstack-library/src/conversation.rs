//! The person's own share of the talking in a recorded call. Never about anyone
//! else in it, and never a score. Like [`crate::stats`], nothing here is sent anywhere.
//!
//! A line's length runs from its first word to its last. Where the recogniser
//! gives no word ends (Windows, Intel Macs) the last word's length is missing.
//! Both sides lose alike, so a share of the time holds up; it's nearer the truth
//! than a share of the words.

use chrono::{DateTime, Duration, NaiveDate, TimeZone};
use rusqlite::{Connection, OptionalExtension, Row};

use crate::copied_lines::{find, lines, Line, Skew};
use crate::stats::{first_day, recordings_since, FINISHED_RECORDINGS};
use crate::time::{at, db_time, parse_db};
use crate::Result;

/// A shorter call, or one with less speech, says little: in the first ten minutes
/// a share is typically ten points from where it ends up. The app's copy names
/// both, and the usual share's days and calls.
const MIN_SECONDS: f64 = 600.0;
const MIN_SPEECH_SECONDS: f64 = 300.0;
/// Desktop lines are never this long. An iPhone recording is one line.
const ONE_TRACK_SECONDS: f64 = 60.0;

const USUAL_CALLS: usize = 20;
const USUAL_MIN_CALLS: usize = 10;
const USUAL_DAYS: i64 = 90;
/// Least distance from the middle of the usual range to its ends, as log-odds.
const USUAL_MIN_SPREAD: f64 = 0.35;

/// Why a session has no stats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Without {
    /// Still recording, a typed note, or not there.
    NotRecorded,
    NothingSaid,
    /// Recorded on an iPhone, with everyone in one line.
    OneTrack,
    /// Only the microphone was recorded.
    OnlyYou,
    /// Only the system audio was recorded.
    OnlyOthers,
    /// Both were recorded, and no line shown is the user's. They may have said
    /// something: they can hide or delete lines.
    NoneFromYou,
    NoneFromOthers,
    Short,
    LittleSpeech,
    /// Words shown as the user's came in through the speakers. Hiding those lines
    /// brings the stats back.
    CopiedLines,
    /// The same, but hiding what can be hidden wouldn't bring them back: copied
    /// words remain in lines with the user's own, or too little is left.
    CopiesWithoutShare,
}

/// How long one side speaks in the visible lines, or `None` without any.
/// Overlapping lines count once. `lines` is in time order.
fn speech(lines: &[Line], mic: bool) -> Option<f64> {
    let mut spoken = None;
    let mut until = f64::NEG_INFINITY;
    for line in lines.iter().filter(|l| l.visible && l.mic == mic) {
        let end = line.start + line.seconds.max(0.0);
        *spoken.get_or_insert(0.0) += (end - line.start.max(until)).max(0.0);
        until = until.max(end);
    }
    spoken
}

/// What a session was recorded with, and for how long.
struct Recorded {
    source: String,
    /// Null when none was saved.
    seconds: Option<f64>,
}

impl Recorded {
    /// From a row of [`FINISHED_RECORDINGS`].
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Recorded {
            seconds: row.get(3)?,
            source: row.get(4)?,
        })
    }

    /// The recording's length, or where its last line ends.
    fn length(&self, lines: &[Line]) -> f64 {
        self.seconds.unwrap_or_else(|| {
            lines
                .iter()
                .map(|l| l.start + l.seconds)
                .fold(0.0, f64::max)
        })
    }
}

/// The user's share, or why there is none.
fn share(lines: &[Line], recorded: &Recorded) -> std::result::Result<f64, Without> {
    let share = share_as_shown(lines, recorded)?;
    // Last, being the only slow part.
    let found = find(lines);
    match found.skew {
        Skew::None => Ok(share),
        Skew::Lasting => Err(Without::CopiesWithoutShare),
        Skew::UntilHidden => {
            let mut left = lines.to_vec();
            left.retain(|l| !found.copies.contains(&l.id));
            Err(match share_as_shown(&left, recorded) {
                Ok(_) => Without::CopiedLines,
                Err(_) => Without::CopiesWithoutShare,
            })
        }
    }
}

/// The user's share if every visible line is whose it says.
fn share_as_shown(lines: &[Line], recorded: &Recorded) -> std::result::Result<f64, Without> {
    let mut visible = lines.iter().filter(|l| l.visible).peekable();
    if visible.peek().is_none() {
        return Err(Without::NothingSaid);
    }
    if visible.any(|l| l.mic && l.seconds > ONE_TRACK_SECONDS) {
        return Err(Without::OneTrack);
    }
    let (you, others) = (speech(lines, true), speech(lines, false));
    let Some(others) = others else {
        return Err(match recorded.source.as_str() {
            "MicOnly" => Without::OnlyYou,
            _ => Without::NoneFromOthers,
        });
    };
    let Some(you) = you else {
        return Err(match recorded.source.as_str() {
            "SystemOnly" => Without::OnlyOthers,
            _ => Without::NoneFromYou,
        });
    };
    if recorded.length(lines) < MIN_SECONDS {
        return Err(Without::Short);
    }
    if you + others < MIN_SPEECH_SECONDS {
        return Err(Without::LittleSpeech);
    }
    Ok(you / (you + others))
}

/// The user's share of a finished recording, or why there is none.
pub fn session_share(
    conn: &Connection,
    session_id: &str,
) -> Result<std::result::Result<f64, Without>> {
    let recorded = conn
        .query_row(
            &format!("{FINISHED_RECORDINGS} AND s.id = ?1"),
            [session_id],
            Recorded::read,
        )
        .optional()?;
    let Some(recorded) = recorded else {
        return Ok(Err(Without::NotRecorded));
    };
    Ok(share(&lines(conn, session_id)?, &recorded))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Calls {
    pub usual: Usual,
    /// The calls of the last four weeks, newest first.
    pub calls: Vec<Call>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Usual {
    /// The user's usual share, lowest and highest. `None` until there are enough
    /// calls to say.
    pub range: Option<(f64, f64)>,
    /// How many calls it covers.
    pub calls: u32,
}

/// A recording with a share, or one that will have it.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub id: String,
    /// `None` until its copied lines are hidden.
    pub share: Option<f64>,
}

/// The user's share of their recent calls. Reads the lines of the calls it needs
/// and no others: those of the last four weeks, and older ones until there are
/// enough for the usual range.
pub fn calls<Tz: TimeZone>(conn: &Connection, now: &DateTime<Tz>) -> Result<Calls> {
    recent(conn, now, Some(first_day(now.date_naive())), None)
}

/// The user's usual share in their other calls, to set one call against.
pub fn usual_in_others<Tz: TimeZone>(
    conn: &Connection,
    now: &DateTime<Tz>,
    session_id: &str,
) -> Result<Usual> {
    Ok(recent(conn, now, None, Some(session_id))?.usual)
}

/// The usual share, and the calls from `listed_from` on: none without a date.
fn recent<Tz: TimeZone>(
    conn: &Connection,
    now: &DateTime<Tz>,
    listed_from: Option<NaiveDate>,
    except: Option<&str>,
) -> Result<Calls> {
    let tz = now.timezone();
    let today = now.date_naive();
    let since = db_time(&at(&tz, today - Duration::days(USUAL_DAYS), 0));
    let recordings = recordings_since(&since).rows(conn, |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(2)?,
            Recorded::read(r)?,
        ))
    })?;

    let mut calls = Vec::new();
    let mut shares = Vec::new();
    for (id, created_at, recorded) in recordings {
        if except == Some(id.as_str()) {
            continue;
        }
        let Some(date) = parse_db(&created_at)
            .map(|t| t.with_timezone(&tz).date_naive())
            .filter(|date| *date <= today)
        else {
            continue;
        };
        let listed = listed_from.is_some_and(|from| date >= from);
        if !listed && shares.len() >= USUAL_CALLS {
            break;
        }
        if recorded.seconds.is_some_and(|s| s < MIN_SECONDS) {
            continue;
        }
        let lines = lines(conn, &id)?;
        let share = match share(&lines, &recorded) {
            Ok(share) => Some(share),
            Err(Without::CopiedLines) => None,
            Err(_) => continue,
        };
        shares.extend(share.filter(|_| shares.len() < USUAL_CALLS));
        if listed {
            calls.push(Call { id, share });
        }
    }
    Ok(Calls {
        usual: Usual {
            range: usual(&shares),
            calls: shares.len() as u32,
        },
        calls,
    })
}

/// Where the user's share usually falls: the median, and as far either side as
/// calls typically are from it. Worked out as log-odds, so that a few points mean
/// more near nothing than near half.
fn usual(shares: &[f64]) -> Option<(f64, f64)> {
    if shares.len() < USUAL_MIN_CALLS {
        return None;
    }
    let odds: Vec<f64> = shares
        .iter()
        .map(|s| s.clamp(0.005, 0.995))
        .map(|s| (s / (1.0 - s)).ln())
        .collect();
    let middle = median(odds.clone());
    // 1.4826 makes it a standard deviation when calls vary evenly.
    let spread = 1.4826 * median(odds.iter().map(|o| (o - middle).abs()).collect());
    let spread = spread.max(USUAL_MIN_SPREAD);
    let share = |odds: f64| 1.0 / (1.0 + (-odds).exp());
    Some((share(middle - spread), share(middle + spread)))
}

/// Of a list that isn't empty.
fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let half = values.len() / 2;
    match values.len() % 2 {
        0 => (values[half - 1] + values[half]) / 2.0,
        _ => values[half],
    }
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;
