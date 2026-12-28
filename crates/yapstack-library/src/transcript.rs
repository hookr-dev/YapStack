//! One session's transcript as speaker turns, paged by size.

use std::collections::HashMap;

use serde::Serialize;
use yapstack_schema::VISIBLE_SEGMENT;

use crate::sessions::SessionStatus;
use crate::speakers::{speaker_label, ME};
use crate::sql::Sql;
use crate::time::{format_offset, local_time};
use crate::view::{Scope, View};
use crate::{bad_cursor, Error, Library, Result};

/// Text per page. A page ends on a turn boundary unless one turn is longer.
const PAGE_CHARS: usize = 24_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeakerFilter {
    Me,
    Others,
    /// A label as the transcript shows it ("Speaker 2", "Them").
    Label(String),
}

impl SpeakerFilter {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "me" => SpeakerFilter::Me,
            "others" => SpeakerFilter::Others,
            _ => SpeakerFilter::Label(s.trim().to_owned()),
        }
    }

    fn keeps(&self, label: &str) -> bool {
        match self {
            SpeakerFilter::Me => label == ME,
            SpeakerFilter::Others => label != ME,
            SpeakerFilter::Label(l) => label.eq_ignore_ascii_case(l),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TranscriptQuery {
    pub session_id: String,
    /// Seconds into the recording.
    pub from: Option<f64>,
    pub to: Option<f64>,
    pub speaker: Option<SpeakerFilter>,
    /// Keeps only segments containing this text (case-insensitive).
    pub contains: Option<String>,
    pub cursor: Option<String>,
}

/// Consecutive segments by one speaker.
#[derive(Debug, Serialize)]
pub struct Turn {
    pub at: String,
    pub speaker: String,
    /// The first segment's id, for a `[seg:ID]` citation.
    pub seg: String,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct SpeakerTime {
    pub speaker: String,
    pub seconds: u64,
}

#[derive(Debug, Serialize)]
pub struct TranscriptPage {
    pub session_id: String,
    pub title: String,
    pub start: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
    pub status: SessionStatus,
    /// Everyone in the session, most talk time first.
    pub speakers: Vec<SpeakerTime>,
    pub turns: Vec<Turn>,
    pub more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl Library {
    pub fn transcript(&self, view: &View, q: &TranscriptQuery) -> Result<TranscriptPage> {
        if !view.transcripts {
            return Err(Error::Invalid(
                "This connection can't see transcripts.".into(),
            ));
        }
        let conn = self.open()?;
        let scope = Scope::load(&conn, view)?;
        let mut sql =
            Sql::new("SELECT s.title, s.created_at, s.duration_seconds, s.status FROM sessions s");
        sql.bind(" WHERE s.id = ?", q.session_id.clone());
        scope.session_visible(&mut sql, "s");
        let (title, created_at, duration_seconds, status): (String, String, Option<f64>, String) =
            sql.rows(&conn, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .into_iter()
                .next()
                .ok_or_else(|| {
                    Error::NotFound(format!(
                        "No session \"{}\" in this connection's view.",
                        q.session_id
                    ))
                })?;

        let mut talk: HashMap<String, f64> = HashMap::new();
        Sql::new(&format!(
            "SELECT source, speaker_id, SUM(chunk_duration_seconds) FROM segments \
             WHERE session_id = ?1 AND {VISIBLE_SEGMENT} GROUP BY source, speaker_id",
        ))
        .with(q.session_id.clone())
        .rows(&conn, |r| {
            Ok((
                speaker_label(&r.get::<_, String>(0)?, r.get(1)?),
                r.get::<_, f64>(2)?,
            ))
        })?
        .into_iter()
        .for_each(|(label, secs)| *talk.entry(label).or_default() += secs);
        let mut speakers: Vec<SpeakerTime> = talk
            .into_iter()
            .map(|(speaker, s)| SpeakerTime {
                speaker,
                seconds: s.round() as u64,
            })
            .collect();
        speakers.sort_by(|a, b| b.seconds.cmp(&a.seconds).then(a.speaker.cmp(&b.speaker)));

        let mut seg_sql =
            Sql::new("SELECT id, source, speaker_id, text, audio_offset_seconds FROM segments");
        seg_sql
            .bind(" WHERE session_id = ?", q.session_id.clone())
            .push(" AND ")
            .push(VISIBLE_SEGMENT);
        if let Some(from) = q.from {
            seg_sql.bind(" AND audio_offset_seconds >= ?", from);
        }
        if let Some(to) = q.to {
            seg_sql.bind(" AND audio_offset_seconds < ?", to);
        }
        if let Some(cursor) = &q.cursor {
            let (at, id) = cursor.split_once('|').ok_or_else(bad_cursor)?;
            let at: f64 = at.parse().map_err(|_| bad_cursor())?;
            seg_sql
                .bind(" AND (audio_offset_seconds > ?", at)
                .bind(" OR (audio_offset_seconds = ?", at)
                .bind(" AND id >= ?))", id.to_owned());
        }
        seg_sql.push(" ORDER BY audio_offset_seconds, id");

        let contains = q.contains.as_ref().map(|c| c.to_lowercase());
        let mut pager = Pager::default();
        let mut stmt = conn.prepare(&seg_sql.text)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(&seg_sql.params))?;
        while let Some(r) = rows.next()? {
            let seg = Segment {
                id: r.get(0)?,
                label: speaker_label(&r.get::<_, String>(1)?, r.get(2)?),
                text: r.get(3)?,
                offset: r.get(4)?,
            };
            if q.speaker.as_ref().is_some_and(|f| !f.keeps(&seg.label))
                || contains
                    .as_ref()
                    .is_some_and(|c| !seg.text.to_lowercase().contains(c))
            {
                continue;
            }
            if !pager.add(seg) {
                break;
            }
        }

        Ok(TranscriptPage {
            session_id: q.session_id.clone(),
            title,
            start: local_time(&created_at),
            duration_seconds,
            status: if status == "recording" {
                SessionStatus::Recording
            } else {
                SessionStatus::Complete
            },
            speakers,
            more: pager.next.is_some(),
            next_cursor: pager.next,
            turns: pager.turns,
        })
    }
}

struct Segment {
    id: String,
    label: String,
    text: String,
    offset: f64,
}

#[derive(Default)]
struct Pager {
    turns: Vec<Turn>,
    /// Where the open (last) turn started, as a cursor.
    open_turn_cursor: String,
    chars: usize,
    next: Option<String>,
}

impl Pager {
    /// Adds a segment; `false` once the page is full and `next` is set.
    fn add(&mut self, seg: Segment) -> bool {
        let cursor = format!("{}|{}", seg.offset, seg.id);
        let same_speaker = self.turns.last().is_some_and(|t| t.speaker == seg.label);
        let cost = seg.text.chars().count() + 1;
        if self.chars + cost > PAGE_CHARS && !self.turns.is_empty() {
            if self.turns.len() > 1 && same_speaker {
                // End the page on the previous turn boundary; the next page
                // starts with the whole open turn.
                self.turns.pop();
                self.next = Some(std::mem::take(&mut self.open_turn_cursor));
            } else {
                self.next = Some(cursor);
            }
            return false;
        }
        self.chars += cost;
        match self.turns.last_mut() {
            Some(turn) if same_speaker => {
                turn.text.push(' ');
                turn.text.push_str(seg.text.trim());
            }
            _ => {
                self.open_turn_cursor = cursor;
                self.turns.push(Turn {
                    at: format_offset(seg.offset),
                    speaker: seg.label,
                    seg: seg.id,
                    text: seg.text.trim().to_owned(),
                });
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;

    fn library() -> Fixture {
        let fx = Fixture::new();
        fx.recorded("call", "Call", "2026-12-02 09:00:00", 600.0);
        fx.segment("call", "a", "Mic", None, 0.0, "Hi all.");
        fx.segment("call", "b", "Mic", None, 5.0, "Quick agenda.");
        fx.segment("call", "c", "System", Some(0), 10.0, "Sounds good.");
        fx.segment("call", "d", "System", Some(1), 15.0, "Budget first?");
        fx.segment("call", "e", "Mic", None, 20.0, "Yes, budget.");
        fx.segment("call", "x", "Mic", None, 25.0, "deleted words");
        fx.exec("UPDATE segments SET deleted_at = datetime('now') WHERE id = 'x'");
        fx
    }

    fn read(fx: &Fixture, q: TranscriptQuery) -> TranscriptPage {
        fx.library().transcript(&View::default(), &q).unwrap()
    }

    fn q() -> TranscriptQuery {
        TranscriptQuery {
            session_id: "call".into(),
            ..Default::default()
        }
    }

    #[test]
    fn merges_consecutive_segments_into_turns() {
        let fx = library();
        let page = read(&fx, q());
        let turns: Vec<_> = page
            .turns
            .iter()
            .map(|t| {
                (
                    t.at.as_str(),
                    t.speaker.as_str(),
                    t.seg.as_str(),
                    t.text.as_str(),
                )
            })
            .collect();
        assert_eq!(
            turns,
            [
                ("0:00", "Me", "a", "Hi all. Quick agenda."),
                ("0:10", "Speaker 1", "c", "Sounds good."),
                ("0:15", "Speaker 2", "d", "Budget first?"),
                ("0:20", "Me", "e", "Yes, budget."),
            ]
        );
        assert!(!page.more);
        let speakers: Vec<_> = page
            .speakers
            .iter()
            .map(|s| (s.speaker.as_str(), s.seconds))
            .collect();
        assert_eq!(speakers, [("Me", 15), ("Speaker 1", 5), ("Speaker 2", 5)]);
    }

    #[test]
    fn filters_by_speaker_range_and_text() {
        let fx = library();
        let others = read(
            &fx,
            TranscriptQuery {
                speaker: Some(SpeakerFilter::parse("others")),
                ..q()
            },
        );
        assert_eq!(
            others
                .turns
                .iter()
                .map(|t| t.seg.as_str())
                .collect::<Vec<_>>(),
            ["c", "d"]
        );
        let label = read(
            &fx,
            TranscriptQuery {
                speaker: Some(SpeakerFilter::parse("speaker 2")),
                ..q()
            },
        );
        assert_eq!(label.turns.len(), 1);
        let range = read(
            &fx,
            TranscriptQuery {
                from: Some(10.0),
                to: Some(20.0),
                ..q()
            },
        );
        assert_eq!(
            range
                .turns
                .iter()
                .map(|t| t.seg.as_str())
                .collect::<Vec<_>>(),
            ["c", "d"]
        );
        let text = read(
            &fx,
            TranscriptQuery {
                contains: Some("BUDGET".into()),
                ..q()
            },
        );
        assert_eq!(
            text.turns
                .iter()
                .map(|t| t.seg.as_str())
                .collect::<Vec<_>>(),
            ["d", "e"]
        );
    }

    #[test]
    fn pages_end_on_turn_boundaries_and_resume_exactly() {
        let fx = Fixture::new();
        fx.recorded("long", "Long", "2026-12-02 09:00:00", 6000.0);
        let line = "word ".repeat(199);
        for i in 0..400 {
            // Turns of five segments, alternating speakers; a page holds 24
            // segments, so every page boundary falls inside a turn.
            let source = if (i / 5) % 2 == 0 { "Mic" } else { "System" };
            fx.segment(
                "long",
                &format!("s{i:04}"),
                source,
                None,
                i as f64 * 5.0,
                &line,
            );
        }
        let lib = fx.library();
        let mut cursor = None;
        let mut segments = 0usize;
        let mut pages = 0;
        loop {
            let page = lib
                .transcript(
                    &View::default(),
                    &TranscriptQuery {
                        session_id: "long".into(),
                        cursor,
                        ..Default::default()
                    },
                )
                .unwrap();
            pages += 1;
            let chars: usize = page.turns.iter().map(|t| t.text.chars().count()).sum();
            assert!(chars <= PAGE_CHARS, "page {pages} has {chars} chars");
            for t in &page.turns {
                let n = t.text.matches("word").count() / 199;
                assert_eq!(n, 5, "page {pages} split a turn at {}", t.seg);
                segments += n;
            }
            if !page.more {
                break;
            }
            cursor = page.next_cursor;
        }
        assert!(pages > 2);
        assert_eq!(segments, 400);
    }

    #[test]
    fn lines_the_app_hid_are_left_out_until_the_person_shows_them() {
        let fx = Fixture::new();
        fx.recorded("a", "Call", "2026-12-01 10:00:00", 60.0);
        fx.segment("a", "them", "System", None, 0.0, "the budget is ready");
        fx.segment("a", "copy", "Mic", None, 0.1, "the budget is ready");
        let read = || {
            let q = TranscriptQuery {
                session_id: "a".into(),
                ..Default::default()
            };
            let page = fx.library().transcript(&View::default(), &q).unwrap();
            let turns: Vec<String> = page.turns.iter().map(|t| t.seg.clone()).collect();
            let q = crate::SessionQuery::default();
            let cards = fx.library().list_sessions(&View::default(), &q).unwrap();
            (turns, cards.items[0].words)
        };
        assert_eq!(read(), (vec!["them".into(), "copy".into()], Some(8)));
        fx.exec("UPDATE segments SET auto_hidden_by = 'duplicate:x' WHERE id = 'copy'");
        assert_eq!(read(), (vec!["them".into()], Some(4)));
        fx.exec("UPDATE segments SET keep_visible = 1 WHERE id = 'copy'");
        assert_eq!(read().1, Some(8));
    }

    #[test]
    fn hidden_sessions_read_as_missing() {
        let fx = library();
        fx.folder("p", "Personal", None);
        fx.file("call", "p");
        let view = View {
            hidden_folders: vec!["p".into()],
            ..View::default()
        };
        let err = fx.library().transcript(&view, &q()).unwrap_err();
        let missing = fx
            .library()
            .transcript(
                &View::default(),
                &TranscriptQuery {
                    session_id: "nope".into(),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(matches!(
            (&err, &missing),
            (Error::NotFound(_), Error::NotFound(_))
        ));
        let view = View {
            transcripts: false,
            ..View::default()
        };
        assert!(matches!(
            fx.library().transcript(&view, &q()),
            Err(Error::Invalid(_))
        ));
    }
}
