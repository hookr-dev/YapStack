//! What the person's own part in a recorded call was: their share of the talking,
//! where they spoke and their longest stretch. Never about anyone else in it, and
//! never a score. Like [`crate::stats`], nothing here is sent anywhere.
//!
//! A line's length runs from its first word to its last. Where the recogniser
//! gives no word ends (Windows, Intel Macs) the last word's length is missing.
//! Both sides lose alike, so a share of the time holds up; it's nearer the truth
//! than a share of the words. Very short replies have next to no length there, so
//! how often the user spoke goes by words.

use chrono::{DateTime, Duration, NaiveDate, TimeZone};
use rusqlite::{Connection, OptionalExtension};

use crate::copied_lines::{find, lines, Line, Skew};
use crate::stats::{first_day, recordings_since, word_count};
use crate::time::{at, db_time, parse_db};
use crate::Result;

/// A shorter call, or one with less speech, says little: in the first ten minutes
/// a share is typically ten points from where it ends up.
const MIN_SECONDS: f64 = 600.0;
const MIN_SPEECH_SECONDS: f64 = 300.0;
/// Desktop lines are never this long. An iPhone recording is one line.
const ONE_TRACK_SECONDS: f64 = 60.0;

/// A pause this long ends a turn.
const PAUSE: f64 = 2.0;
/// A turn needs this many words to count, which leaves out "yeah" and "right".
const TURN_WORDS: u32 = 3;
/// Speech from the other side this long ends the user's stretch.
const INTERRUPTION: f64 = 1.0;

const PART_SECONDS: f64 = 300.0;
/// A shorter rest belongs to the part before it.
const MIN_PART_SECONDS: f64 = 60.0;
const PART_SPEECH_SECONDS: f64 = 5.0;

const USUAL_CALLS: usize = 20;
const USUAL_MIN_CALLS: usize = 10;
const USUAL_DAYS: i64 = 90;
/// Least distance from the middle of the usual range to its ends, as log-odds.
const USUAL_MIN_SPREAD: f64 = 0.35;

#[derive(Clone, Debug, PartialEq)]
pub struct Talk {
    /// The user's speech in all speech, from 0 to 1.
    pub share: f64,
    pub times_spoken: u32,
    /// For each five minutes, whether the user spoke for 5 seconds or more.
    pub parts: Vec<bool>,
    /// How long the last part is, as a share of five minutes.
    pub last_part: f64,
    pub longest: Option<Stretch>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stretch {
    /// Seconds from the start of the recording.
    pub start: f64,
    pub seconds: f64,
}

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

#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    start: f64,
    end: f64,
    words: u32,
}

impl Run {
    fn seconds(&self) -> f64 {
        self.end - self.start
    }

    fn overlap(&self, start: f64, end: f64) -> f64 {
        (self.end.min(end) - self.start.max(start)).max(0.0)
    }
}

/// One side's visible lines, joined where the pause between them is under `pause`.
/// Overlapping lines count once. `lines` is in time order.
fn runs(lines: &[Line], mic: bool, pause: f64) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for line in lines.iter().filter(|l| l.visible && l.mic == mic) {
        let end = line.start + line.seconds.max(0.0);
        let words = word_count(&line.text);
        match out.last_mut() {
            Some(last) if line.start <= last.end || line.start - last.end < pause => {
                last.end = last.end.max(end);
                last.words += words;
            }
            _ => out.push(Run {
                start: line.start,
                end,
                words,
            }),
        }
    }
    out
}

fn total(runs: &[Run]) -> f64 {
    runs.iter().map(Run::seconds).sum()
}

/// What a session was recorded with, and for how long.
struct Recorded {
    source: String,
    /// Null when none was saved.
    seconds: Option<f64>,
}

impl Recorded {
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
    let (you, others) = (runs(lines, true, 0.0), runs(lines, false, 0.0));
    if others.is_empty() {
        return Err(match recorded.source.as_str() {
            "MicOnly" => Without::OnlyYou,
            _ => Without::NoneFromOthers,
        });
    }
    if you.is_empty() {
        return Err(match recorded.source.as_str() {
            "SystemOnly" => Without::OnlyOthers,
            _ => Without::NoneFromYou,
        });
    }
    if recorded.length(lines) < MIN_SECONDS {
        return Err(Without::Short);
    }
    let (you, others) = (total(&you), total(&others));
    if you + others < MIN_SPEECH_SECONDS {
        return Err(Without::LittleSpeech);
    }
    Ok(you / (you + others))
}

fn talk(lines: &[Line], recorded: &Recorded) -> std::result::Result<Talk, Without> {
    let share = share(lines, recorded)?;
    let seconds = recorded.length(lines);
    let speech = runs(lines, true, 0.0);

    let mut count = (seconds / PART_SECONDS).ceil().max(1.0) as usize;
    if count > 1 && seconds - (count - 1) as f64 * PART_SECONDS < MIN_PART_SECONDS {
        count -= 1;
    }
    let parts = (0..count)
        .map(|i| {
            let start = i as f64 * PART_SECONDS;
            let end = match i + 1 == count {
                true => f64::INFINITY,
                false => start + PART_SECONDS,
            };
            speech.iter().map(|r| r.overlap(start, end)).sum::<f64>() >= PART_SPEECH_SECONDS
        })
        .collect();

    Ok(Talk {
        share,
        times_spoken: runs(lines, true, PAUSE)
            .iter()
            .filter(|r| r.words >= TURN_WORDS)
            .count() as u32,
        parts,
        last_part: (seconds - (count - 1) as f64 * PART_SECONDS) / PART_SECONDS,
        longest: longest(&speech, &runs(lines, false, 0.0)),
    })
}

/// The user's longest speech with no long pause and nobody else speaking for long
/// in it. Someone who talks over them ends it there.
fn longest(you: &[Run], others: &[Run]) -> Option<Stretch> {
    let mut cuts = others
        .iter()
        .filter(|r| r.seconds() >= INTERRUPTION)
        .peekable();
    let mut best: Option<Stretch> = None;
    let mut open: Option<(f64, f64)> = None;
    let mut extend = |start: f64, end: f64, cut: bool| {
        let from = match open {
            Some((from, last)) if !cut && start - last < PAUSE => from,
            _ => start,
        };
        open = Some((from, end));
        let seconds = end - from;
        if seconds > 0.0 && best.is_none_or(|b| seconds > b.seconds) {
            best = Some(Stretch {
                start: from,
                seconds,
            });
        }
    };
    let mut cut = false;
    for run in you {
        let mut start = run.start;
        // Every interruption that begins before this run ends.
        while let Some(other) = cuts.peek().filter(|o| o.start < run.end) {
            if other.start > start {
                extend(start, other.start, cut);
            }
            start = start.max(other.end);
            cut = true;
            if other.end > run.end {
                break;
            }
            cuts.next();
        }
        if start < run.end {
            extend(start, run.end, cut);
            cut = false;
        }
    }
    best
}

/// A finished recording's stats. Null durations are the parts' when they have one.
pub fn conversation(
    conn: &Connection,
    session_id: &str,
) -> Result<std::result::Result<Talk, Without>> {
    let recorded = conn
        .query_row(
            "SELECT COALESCE(NULLIF(s.duration_seconds, 0), (SELECT SUM(p.duration_seconds) \
             FROM session_audio_parts p WHERE p.session_id = s.id)), s.source FROM sessions s \
             WHERE s.id = ?1 AND s.session_type = 'transcription' AND s.status = 'completed'",
            [session_id],
            |r| {
                Ok(Recorded {
                    seconds: r.get(0)?,
                    source: r.get(1)?,
                })
            },
        )
        .optional()?;
    let Some(recorded) = recorded else {
        return Ok(Err(Without::NotRecorded));
    };
    Ok(talk(&lines(conn, session_id)?, &recorded))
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
    recent(conn, now, first_day(now.date_naive()), None)
}

/// The user's usual share in their other calls, to set one call against.
pub fn usual_in_others<Tz: TimeZone>(
    conn: &Connection,
    now: &DateTime<Tz>,
    session_id: &str,
) -> Result<Usual> {
    let list_none = now.date_naive() + Duration::days(1);
    Ok(recent(conn, now, list_none, Some(session_id))?.usual)
}

fn recent<Tz: TimeZone>(
    conn: &Connection,
    now: &DateTime<Tz>,
    listed_from: NaiveDate,
    except: Option<&str>,
) -> Result<Calls> {
    let tz = now.timezone();
    let today = now.date_naive();
    let since = db_time(&at(&tz, today - Duration::days(USUAL_DAYS), 0));
    let recordings = recordings_since(&since).rows(conn, |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(2)?,
            Recorded {
                seconds: r.get(3)?,
                source: r.get(4)?,
            },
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
        let listed = date >= listed_from;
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
