//! Which microphone lines of a session came in through the speakers, read from
//! the library (ADR 0016). `yapstack_duplicates` decides; this only reads.

use rusqlite::{Connection, OptionalExtension};
use yapstack_duplicates::{match_lines, Line as Heard, LineMatch, Settings, Verdict};
use yapstack_schema::VISIBLE_SEGMENT;

/// A session's lines, except those the user deleted or hid.
#[derive(Clone, Debug)]
pub(crate) struct Line {
    id: String,
    pub mic: bool,
    /// What was heard, not what an edit made of it.
    pub text: String,
    pub start: f64,
    /// From the start of the first word to the end of the last, in seconds.
    pub seconds: f64,
    edited: bool,
    /// The user chose to keep it.
    kept: bool,
    /// The app hid it, whether or not it was brought back.
    marked: bool,
    pub visible: bool,
}

/// The session's lines in time order.
pub(crate) fn lines(conn: &Connection, session_id: &str) -> rusqlite::Result<Vec<Line>> {
    conn.prepare_cached(&format!(
        "SELECT id, source, COALESCE(original_text, text), audio_offset_seconds, \
         chunk_duration_seconds, edited_at IS NOT NULL, keep_visible IS 1, \
         auto_hidden_by IS NOT NULL, {VISIBLE_SEGMENT} \
         FROM segments WHERE session_id = ?1 AND deleted_at IS NULL AND hidden = 0 \
         ORDER BY audio_offset_seconds, id"
    ))?
    .query_map([session_id], |r| {
        Ok(Line {
            id: r.get(0)?,
            mic: r.get_ref(1)?.as_str()? == "Mic",
            text: r.get(2)?,
            start: r.get(3)?,
            seconds: r.get(4)?,
            edited: r.get(5)?,
            kept: r.get(6)?,
            marked: r.get(7)?,
            visible: r.get(8)?,
        })
    })?
    .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CopiedLines {
    /// The segments that can be hidden, in time order.
    pub copies: Vec<String>,
    /// Whether there are enough of them to offer it.
    pub offered: bool,
    /// How many more lines are partly copied. They are never hidden.
    pub partly_copied: u32,
    /// Whether so many of the words shown as the user's are someone else's that
    /// their share of the talking would be wrong.
    pub skews_share: bool,
}

/// Nothing for a session that is still recording, here or on another device: its
/// lines are still arriving.
pub fn copied_lines(conn: &Connection, session_id: &str) -> rusqlite::Result<CopiedLines> {
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM sessions WHERE id = ?1",
            [session_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match status.as_deref() {
        Some("completed") => find(&lines(conn, session_id)?),
        _ => CopiedLines::default(),
    })
}

fn heard(line: &Line) -> Heard<'_> {
    Heard {
        text: &line.text,
        start: line.start,
        duration: line.seconds,
    }
}

pub(crate) fn find(lines: &[Line]) -> CopiedLines {
    // Marked lines are matched too: a short line's neighbours may be among them.
    let mic: Vec<&Line> = lines.iter().filter(|l| l.mic).collect();
    let mic_heard: Vec<Heard> = mic.iter().map(|l| heard(l)).collect();
    let system: Vec<Heard> = lines
        .iter()
        .filter(|l| !l.mic && !l.marked)
        .map(heard)
        .collect();
    if mic.is_empty() || system.is_empty() {
        return CopiedLines::default();
    }

    let settings = Settings::default();
    let results = match_lines(&mic_heard, &system, &settings);
    let mut found = CopiedLines::default();
    let mut open = Vec::new();
    let mut shown = Vec::new();
    for (line, result) in mic.into_iter().zip(results) {
        // A line the user kept is their own, whatever it resembles.
        if line.visible {
            shown.push(if line.kept {
                LineMatch {
                    verdict: Verdict::NotCopy,
                    ..result
                }
            } else {
                result
            });
        }
        if line.edited || line.kept || line.marked {
            continue;
        }
        open.push(result);
        match result.verdict {
            Verdict::Copy => found.copies.push(line.id.clone()),
            Verdict::Partial => found.partly_copied += 1,
            Verdict::NotCopy => {}
        }
    }
    found.offered = settings.worth_offering(&open);
    found.skews_share = found.offered || skews(&shown, &settings);
    found
}

/// The bar for offering to hide copies, with partly copied lines counted for the
/// words that are copied. They can't be hidden, but they skew a share as much.
fn skews(shown: &[LineMatch], settings: &Settings) -> bool {
    let copied = || shown.iter().filter(|m| m.verdict != Verdict::NotCopy);
    let words: f64 = copied().map(|m| m.words * m.share).sum();
    let all: f64 = shown.iter().map(|m| m.words).sum();
    copied().count() >= settings.offer_copies && words >= settings.offer_share * all
}
