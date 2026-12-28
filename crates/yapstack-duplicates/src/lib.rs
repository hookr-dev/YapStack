// SPDX-License-Identifier: AGPL-3.0-only
//! Finds microphone lines that repeat what the system audio said at the same time.
//!
//! On laptop speakers the microphone also hears the other people in a call, so
//! their words are stored once from the system audio and again as the user's own.
//! [`match_lines`] says, for each microphone line, whether it is such a copy. It
//! works on text and times alone: no database, audio or UI.
//!
//! Hiding the user's own words is the worse mistake, so every doubt resolves to
//! "not a copy". Someone repeating what they just heard says it after the
//! original; a copy is heard while the original is playing. That difference in
//! time, not the words, is what tells the two apart.
//!
//! The opposite happens too: a call can send the user's voice back, and then the
//! microphone has the original. Times are too loose to tell that from one line, so
//! the typical delay of the whole session decides. It is taken from where lines
//! start, because the times of the words inside them are estimates.

use std::ops::Range;

mod alike;
mod words;

use alike::{alike, yes_or_no, MAX_JOINED};
use words::{pieces, Piece};

/// A transcribed line. Times are seconds from the start of the session.
#[derive(Clone, Copy, Debug)]
pub struct Line<'a> {
    pub text: &'a str,
    pub start: f64,
    pub duration: f64,
}

/// What a microphone line is to the system audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Repeats the system audio, near enough completely. Safe to hide.
    Copy,
    /// Has copied words and others too, which may be the user's own.
    Partial,
    NotCopy,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineMatch {
    pub verdict: Verdict,
    /// Share of the line's words the system audio also has, in order and in
    /// time, from 0 to 1. Words that are only written differently count, except
    /// in a line with little else in common. A line with no words has 0.
    pub share: f64,
    /// How many words the line has. Characters of unspaced scripts count for
    /// [`Settings::word_per_character`] each.
    pub words: f64,
}

/// Every threshold there is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Furthest apart, in seconds, a word may be on the two tracks. Word times
    /// are estimated from where the word is in its line, so this covers that
    /// error as well as the delay between the tracks.
    pub max_offset: f64,
    /// The same for lines under `min_words`, where a real answer is likelier.
    pub max_offset_short: f64,
    /// Lines with fewer words are only copies inside a run of copies.
    pub min_words: f64,
    /// Least share of matched words in a copy.
    pub copy_share: f64,
    /// Least share of matched words in a partial copy.
    pub partial_share: f64,
    /// Most words a copy may have that are likely the user talking over it: with
    /// nothing said on the system audio in their place, or something else at the
    /// start or end of the line, for more than `max_misheard` words in a row, or
    /// where either track has a yes or a no.
    pub max_own_words: usize,
    /// Most words in a row, inside a line, that the recogniser may have got
    /// wrong. More are the user's own.
    pub max_misheard: f64,
    /// Least typical delay, in seconds, of the session's copies behind the system
    /// audio, going by the starts of lines that begin with the same word. Below it,
    /// or with no such lines, the session has no copies: the call may have sent the
    /// user's voice back.
    pub min_session_delay: f64,
    /// Least typical delay, in seconds, of one line's words, in a session that has
    /// copies.
    pub min_line_delay: f64,
    /// Furthest, in seconds, a short line may be from the copies around it.
    pub run_gap: f64,
    /// Longer lines, in seconds, are never copies: with one line for a whole
    /// recording, a word's time can't be estimated.
    pub max_line_seconds: f64,
    /// How much of a word one character of an unspaced script is.
    pub word_per_character: f64,
    /// Fewest copies a session needs before it's worth offering to hide them.
    pub offer_copies: usize,
    /// Least share of the microphone's words those copies must be.
    pub offer_share: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            max_offset: 1.0,
            max_offset_short: 0.5,
            min_words: 4.0,
            copy_share: 0.85,
            partial_share: 0.3,
            max_own_words: 0,
            max_misheard: 1.0,
            min_session_delay: 0.03,
            min_line_delay: -0.5,
            run_gap: 10.0,
            max_line_seconds: 60.0,
            word_per_character: 0.5,
            offer_copies: 5,
            offer_share: 0.1,
        }
    }
}

impl Settings {
    /// Whether a session with these results has enough copies to bother the user
    /// about. Sessions recorded with headphones have none, or a stray one.
    pub fn worth_offering(&self, results: &[LineMatch]) -> bool {
        let copies = results.iter().filter(|m| m.verdict == Verdict::Copy);
        let copied: f64 = copies.clone().map(|m| m.words).sum();
        let all: f64 = results.iter().map(|m| m.words).sum();
        copies.count() >= self.offer_copies && copied >= self.offer_share * all
    }
}

struct TimedPiece {
    piece: Piece,
    at: f64,
    /// When the line starts, on its first piece.
    line_start: Option<f64>,
}

/// The line's pieces, each at the time it would be said if they were even.
fn timed(line: &Line) -> Vec<TimedPiece> {
    let pieces = pieces(line.text);
    let step = line.duration.max(0.0) / pieces.len().max(1) as f64;
    pieces
        .into_iter()
        .enumerate()
        .map(|(i, piece)| TimedPiece {
            piece,
            at: line.start + (i as f64 + 0.5) * step,
            line_start: (i == 0).then_some(line.start),
        })
        .collect()
}

/// One result per line of `mic`, in the same order. Neither list needs sorting.
/// Both must be the whole session, whose typical delay decides whose voice came
/// first.
pub fn match_lines(mic: &[Line], system: &[Line], settings: &Settings) -> Vec<LineMatch> {
    let mut spoken: Vec<TimedPiece> = in_time_order(system)
        .into_iter()
        .flat_map(|i| timed(&system[i]))
        .collect();
    // Lines can overlap where a recording was resumed. The sort is stable, so
    // words keep their order within a line.
    spoken.sort_by(|a, b| a.at.total_cmp(&b.at));

    let mut results = Vec::with_capacity(mic.len());
    let mut whole_short = vec![false; mic.len()];
    let mut delays = Vec::with_capacity(mic.len());
    let mut start_delays = Vec::new();
    for (line, whole) in mic.iter().zip(&mut whole_short) {
        let heard = timed(line);
        let words = weight(&heard, settings);
        let short = words < settings.min_words;
        let max_offset = match short {
            true => settings.max_offset_short,
            false => settings.max_offset,
        };
        let found = if line.duration > settings.max_line_seconds {
            Alignment::default()
        } else {
            align(&heard, &spoken, max_offset, settings)
        };
        let share = (found.matched + found.rewritten) as f64 / heard.len().max(1) as f64;
        *whole = short && !heard.is_empty() && found.matched == heard.len();
        let verdict = if short || share < settings.partial_share {
            Verdict::NotCopy
        } else if share >= settings.copy_share && found.own <= settings.max_own_words {
            Verdict::Copy
        } else {
            Verdict::Partial
        };
        if verdict == Verdict::Copy {
            start_delays.extend(found.start_delay);
        }
        results.push(LineMatch {
            verdict,
            share,
            words,
        });
        delays.push(found.delay);
    }

    let copy = |m: &LineMatch| m.verdict == Verdict::Copy;
    let behind = median(start_delays).is_some_and(|delay| delay >= settings.min_session_delay);
    if results.iter().any(copy) && !behind {
        for result in &mut results {
            result.verdict = Verdict::NotCopy;
        }
        return results;
    }
    for (result, delay) in results.iter_mut().zip(&delays) {
        if copy(result) && *delay < settings.min_line_delay {
            result.verdict = Verdict::NotCopy;
        }
    }

    for i in short_lines_in_runs(mic, &results, &whole_short, settings) {
        results[i].verdict = Verdict::Copy;
    }
    results
}

fn in_time_order(lines: &[Line]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by(|&a, &b| lines[a].start.total_cmp(&lines[b].start));
    order
}

/// Short lines with a longer copy close by on both sides and nothing but copies
/// in between.
fn short_lines_in_runs(
    mic: &[Line],
    results: &[LineMatch],
    whole_short: &[bool],
    settings: &Settings,
) -> Vec<usize> {
    let order = in_time_order(mic);
    let copy = |i: usize| results[i].verdict == Verdict::Copy;
    let blank = |i: usize| results[i].words == 0.0;
    let mut out = Vec::new();
    for (at, &i) in order.iter().enumerate() {
        if !whole_short[i] {
            continue;
        }
        let end = |i: usize| mic[i].start + mic[i].duration;
        let before = order[..at]
            .iter()
            .rev()
            .find(|&&j| !whole_short[j] && !blank(j));
        let after = order[at + 1..]
            .iter()
            .find(|&&j| !whole_short[j] && !blank(j));
        if let (Some(&before), Some(&after)) = (before, after) {
            if copy(before)
                && copy(after)
                && mic[i].start - end(before) <= settings.run_gap
                && mic[after].start - end(i) <= settings.run_gap
            {
                out.push(i);
            }
        }
    }
    out
}

/// How many words these are.
fn weight(pieces: &[TimedPiece], settings: &Settings) -> f64 {
    pieces
        .iter()
        .map(|p| match p.piece.character {
            true => settings.word_per_character,
            false => 1.0,
        })
        .sum()
}

fn texts(pieces: &[TimedPiece]) -> Vec<&str> {
    pieces.iter().map(|p| p.piece.text.as_str()).collect()
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let (low, high) = (values.len().checked_sub(1)? / 2, values.len() / 2);
    Some((values[low] + values[high]) / 2.0)
}

#[derive(Default)]
struct Alignment {
    matched: usize,
    /// Words written differently on the two tracks.
    rewritten: usize,
    /// Words that are likely the user's own.
    own: usize,
    /// How long after the system audio the matched words typically are.
    delay: f64,
    /// How long after a line of the system audio this one starts, if their first
    /// words match.
    start_delay: Option<f64>,
}

/// The longest common subsequence of `heard` and `spoken`, pairing only words
/// within `max_offset` seconds of each other.
fn align(
    heard: &[TimedPiece],
    spoken: &[TimedPiece],
    max_offset: f64,
    settings: &Settings,
) -> Alignment {
    let (Some(first), Some(last)) = (heard.first(), heard.last()) else {
        return Alignment::default();
    };
    let from = spoken.partition_point(|p| p.at < first.at - max_offset);
    let to = spoken.partition_point(|p| p.at <= last.at + max_offset);
    let spoken = &spoken[from..to];
    let (n, m) = (heard.len(), spoken.len());
    let pairs = |i: usize, j: usize| {
        (heard[i].at - spoken[j].at).abs() <= max_offset && heard[i].piece == spoken[j].piece
    };

    // best[i][j]: most pairs between heard[i..] and spoken[j..].
    let width = m + 1;
    let mut best = vec![0u32; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let skip = best[(i + 1) * width + j].max(best[i * width + j + 1]);
            best[i * width + j] = match pairs(i, j) {
                true => skip.max(best[(i + 1) * width + j + 1] + 1),
                false => skip,
            };
        }
    }

    let mut found = Alignment::default();
    let mut delays = Vec::new();
    let mut gaps = Vec::new();
    let (mut i, mut j) = (0, 0);
    let (mut gap_i, mut gap_j) = (0, 0);
    while i < n && j < m {
        let here = best[i * width + j];
        if pairs(i, j) && here == best[(i + 1) * width + j + 1] + 1 {
            delays.push(heard[i].at - spoken[j].at);
            if let (Some(mic), Some(system)) = (heard[i].line_start, spoken[j].line_start) {
                found.start_delay = Some(mic - system);
            }
            gaps.push((gap_i..i, gap_j..j));
            (i, j) = (i + 1, j + 1);
            (gap_i, gap_j) = (i, j);
        } else if here == best[(i + 1) * width + j] {
            i += 1;
        } else {
            j += 1;
        }
    }
    gaps.push((gap_i..n, gap_j..m));
    found.matched = delays.len();
    found.delay = median(delays).unwrap_or_default();

    // What the rest is only matters for a line with enough in common.
    if found.matched as f64 >= settings.partial_share * n as f64 {
        for (i, j) in gaps {
            compare_gap(heard, i, &spoken[j], max_offset, settings, &mut found);
        }
    }
    found
}

/// Sorts the words `gap` of `heard`, none of which are in `spoken`, the system
/// audio in their place, into rewritten, misheard and the user's own.
fn compare_gap(
    heard: &[TimedPiece],
    gap: Range<usize>,
    spoken: &[TimedPiece],
    max_offset: f64,
    settings: &Settings,
    found: &mut Alignment,
) {
    let (n, m) = (gap.len(), spoken.len());
    let words = &heard[gap.clone()];
    // The words of either track that stand for each other from here on.
    let rewritten = |i: usize, j: usize| -> Option<(usize, usize)> {
        if (words[i].at - spoken[j].at).abs() > max_offset {
            return None;
        }
        let a = texts(&words[i..n.min(i + MAX_JOINED)]);
        let b = texts(&spoken[j..m.min(j + MAX_JOINED)]);
        // One word against as many as it takes, the longest first.
        let ones = (1..=b.len()).rev().map(|to| (1, to));
        let many = (2..=a.len()).rev().map(|to| (to, 1));
        many.chain(ones).find(|&(x, y)| alike(&a[..x], &b[..y]))
    };

    // best[i][j]: most words of `words[i..]` that stand for some of `spoken[j..]`.
    let width = m + 1;
    let mut best = vec![0usize; (n + 1) * width];
    let mut pairs = vec![None; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let at = i * width + j;
            best[at] = best[at + width].max(best[at + 1]);
            if let Some((x, y)) = rewritten(i, j) {
                let with = best[(i + x) * width + j + y] + x;
                if with >= best[at] {
                    best[at] = with;
                    pairs[at] = Some((x, y));
                }
            }
        }
    }

    let mut judge = |left: Range<usize>, instead: Range<usize>| {
        if left.is_empty() {
            return;
        }
        let at_edge = gap.start + left.start == 0 || gap.start + left.end == heard.len();
        let own = left.len() > instead.len()
            || at_edge
            || words[left.clone()]
                .iter()
                .chain(&spoken[instead])
                .any(|p| yes_or_no(&p.piece.text))
            || weight(&words[left.clone()], settings) > settings.max_misheard;
        if own {
            found.own += left.len();
        }
    };
    let (mut i, mut j) = (0, 0);
    let (mut from_i, mut from_j) = (0, 0);
    while i < n && j < m {
        let at = i * width + j;
        if let Some((x, y)) = pairs[at] {
            judge(from_i..i, from_j..j);
            found.rewritten += x;
            (i, j) = (i + x, j + y);
            (from_i, from_j) = (i, j);
        } else if best[at] == best[at + width] {
            i += 1;
        } else {
            j += 1;
        }
    }
    judge(from_i..n, from_j..m);
}

#[cfg(test)]
mod tests;
