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

use std::ops::Range;

mod words;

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
    /// time, from 0 to 1. A line with no words has 0.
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
    /// Most words a copy may have with nothing said on the system audio in
    /// their place. Those are likely the user talking over it.
    pub max_own_words: usize,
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
        })
        .collect()
}

/// One result per line of `mic`, in the same order. Neither list needs sorting.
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
    for (line, whole) in mic.iter().zip(&mut whole_short) {
        let heard = timed(line);
        let words: f64 = heard
            .iter()
            .map(|p| match p.piece.character {
                true => settings.word_per_character,
                false => 1.0,
            })
            .sum();
        let short = words < settings.min_words;
        let max_offset = match short {
            true => settings.max_offset_short,
            false => settings.max_offset,
        };
        let found = if line.duration > settings.max_line_seconds {
            Alignment::default()
        } else {
            align(&heard, &spoken, max_offset)
        };
        let share = found.matched as f64 / heard.len().max(1) as f64;
        *whole = short && !heard.is_empty() && found.matched == heard.len();
        let verdict = if short || share < settings.partial_share {
            Verdict::NotCopy
        } else if share >= settings.copy_share && found.own <= settings.max_own_words {
            Verdict::Copy
        } else {
            Verdict::Partial
        };
        results.push(LineMatch {
            verdict,
            share,
            words,
        });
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

#[derive(Default)]
struct Alignment {
    matched: usize,
    /// Unmatched words with no unmatched system word in their place.
    own: usize,
}

/// The longest common subsequence of `heard` and `spoken`, pairing only words
/// within `max_offset` seconds of each other.
fn align(heard: &[TimedPiece], spoken: &[TimedPiece], max_offset: f64) -> Alignment {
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

    let gap = |heard: Range<usize>, spoken: Range<usize>| heard.len().saturating_sub(spoken.len());
    let mut found = Alignment::default();
    let (mut i, mut j) = (0, 0);
    let (mut gap_i, mut gap_j) = (0, 0);
    while i < n && j < m {
        let here = best[i * width + j];
        if pairs(i, j) && here == best[(i + 1) * width + j + 1] + 1 {
            found.matched += 1;
            found.own += gap(gap_i..i, gap_j..j);
            (i, j) = (i + 1, j + 1);
            (gap_i, gap_j) = (i, j);
        } else if here == best[(i + 1) * width + j] {
            i += 1;
        } else {
            j += 1;
        }
    }
    found.own += gap(gap_i..n, gap_j..m);
    found
}

#[cfg(test)]
mod tests;
