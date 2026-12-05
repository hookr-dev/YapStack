//! AI chat over one session: the context the model reads, and the messages in
//! the desktop's `chat_messages` rows, so a conversation started here reads the
//! same on the desktop once the library syncs.

use rusqlite::{params, OptionalExtension};
use yapstack_library::speakers::speaker_label;

use crate::library::{LibraryDatabase, LibraryError};
use crate::write::poisoned;

/// What a chat over one session reads: the transcript in the desktop's chat
/// lines and the notes as Markdown, cut to a budget.
#[derive(Debug, PartialEq, uniffi::Record)]
pub struct ChatContext {
    pub title: String,
    pub pinned: bool,
    /// `[seg:ID m:ss] (Speaker) text`, one visible segment per line, as the
    /// desktop's `assembleTranscriptContext` writes them.
    pub transcript: String,
    pub notes: String,
    /// The notes alone passed the budget and were cut.
    pub notes_truncated: bool,
    /// Segments left off the end of the transcript to fit; 0 when all fit.
    pub segments_left_out: u32,
    /// Seconds into the recording where the transcript stops, when cut.
    pub transcript_cut_at_seconds: Option<f64>,
    /// The segments the transcript holds, for resolving `[[seg:ID]]` citations.
    pub cited: Vec<CitedSegment>,
}

#[derive(Debug, PartialEq, uniffi::Record)]
pub struct CitedSegment {
    pub id: String,
    pub offset_seconds: f64,
}

/// One `chat_messages` row, in the desktop's load order.
#[derive(Debug, PartialEq, uniffi::Record)]
pub struct ChatMessageRow {
    pub id: String,
    pub role: String,
    pub content: String,
    pub action: Option<String>,
    /// Null only on rows older than the desktop's v14 shape; each is its own send.
    pub send_id: Option<String>,
    pub sequence: Option<i64>,
}

/// A row this device writes. `created_at` takes the column's default, as the
/// desktop's insert does.
#[derive(Debug, uniffi::Record)]
pub struct ChatMessageWrite {
    pub id: String,
    pub context_key: String,
    pub session_id: Option<String>,
    pub role: String,
    pub content: String,
    pub action: Option<String>,
    pub send_id: String,
    pub sequence: i64,
}

#[uniffi::export]
impl LibraryDatabase {
    /// The session's chat context within `budget_chars` characters (see [`fit`]).
    pub fn chat_context(
        &self,
        session_id: String,
        budget_chars: u32,
    ) -> Result<ChatContext, LibraryError> {
        let (title, pinned, segments) = {
            let conn = self.writer.lock().map_err(poisoned)?;
            let (title, pinned): (String, bool) = conn
                .query_row(
                    "SELECT title, is_pinned FROM sessions WHERE id = ?1",
                    [&session_id],
                    |r| Ok((r.get(0)?, r.get::<_, i64>(1)? == 1)),
                )
                .optional()?
                .ok_or_else(|| LibraryError::new("This session isn't in the library."))?;
            // The desktop's AI gate: hidden and deleted segments never reach a model.
            let mut stmt = conn.prepare(
                "SELECT id, source, speaker_id, text, audio_offset_seconds FROM segments \
                 WHERE session_id = ?1 AND deleted_at IS NULL AND hidden != 1 \
                 ORDER BY audio_offset_seconds ASC",
            )?;
            let rows = stmt.query_map([&session_id], |r| {
                Ok(Segment {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    speaker_id: r.get(2)?,
                    text: r.get(3)?,
                    offset: r.get(4)?,
                })
            })?;
            let segments = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            (title, pinned, segments)
        };
        let notes = self.note_markdown(session_id)?.unwrap_or_default();
        let lines: Vec<String> = segments.iter().map(Segment::line).collect();
        let fitted = fit(&lines, &notes, budget_chars as usize);
        Ok(ChatContext {
            title,
            pinned,
            transcript: lines[..fitted.lines_kept].join("\n"),
            notes: fitted.notes,
            notes_truncated: fitted.notes_truncated,
            segments_left_out: (segments.len() - fitted.lines_kept) as u32,
            transcript_cut_at_seconds: segments.get(fitted.lines_kept).map(|s| s.offset),
            cited: segments[..fitted.lines_kept]
                .iter()
                .map(|s| CitedSegment {
                    id: s.id.clone(),
                    offset_seconds: s.offset,
                })
                .collect(),
        })
    }

    /// The conversation's rows in the desktop's order: by `created_at`, then
    /// by `sequence` within a send.
    pub fn chat_messages(&self, context_key: String) -> Result<Vec<ChatMessageRow>, LibraryError> {
        let conn = self.writer.lock().map_err(poisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, role, content, action, send_id, sequence FROM chat_messages \
             WHERE context_key = ?1 ORDER BY created_at ASC, COALESCE(sequence, 0) ASC",
        )?;
        let rows = stmt.query_map([context_key], |r| {
            Ok(ChatMessageRow {
                id: r.get(0)?,
                role: r.get(1)?,
                content: r.get(2)?,
                action: r.get(3)?,
                send_id: r.get(4)?,
                sequence: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn insert_chat_message(&self, message: ChatMessageWrite) -> Result<(), LibraryError> {
        let conn = self.writer.lock().map_err(poisoned)?;
        conn.execute(
            "INSERT INTO chat_messages (id, context_key, session_id, role, content, action, \
             send_id, sequence) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                message.id,
                message.context_key,
                message.session_id,
                message.role,
                message.content,
                message.action,
                message.send_id,
                message.sequence,
            ],
        )?;
        Ok(())
    }

    /// Deletes the conversation, as the desktop's Clear does. Returns how many rows went.
    pub fn clear_chat(&self, context_key: String) -> Result<u32, LibraryError> {
        let conn = self.writer.lock().map_err(poisoned)?;
        Ok(conn.execute(
            "DELETE FROM chat_messages WHERE context_key = ?1",
            [context_key],
        )? as u32)
    }

    /// The chat's own model, as the JSON model reference the desktop stores in
    /// `chat_context_settings.model_ref`, or nothing when it follows the defaults.
    pub fn chat_model_ref(&self, context_key: String) -> Result<Option<String>, LibraryError> {
        let conn = self.writer.lock().map_err(poisoned)?;
        Ok(conn
            .query_row(
                "SELECT model_ref FROM chat_context_settings WHERE context_key = ?1",
                [context_key],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Sets the chat's model. Nothing deletes the row, so the chat follows the
    /// defaults again, as the desktop's "Use default" does.
    pub fn set_chat_model_ref(
        &self,
        context_key: String,
        model_ref: Option<String>,
    ) -> Result<(), LibraryError> {
        let conn = self.writer.lock().map_err(poisoned)?;
        match model_ref {
            Some(json) => conn.execute(
                "INSERT INTO chat_context_settings (context_key, model_ref, updated_at) \
                 VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) \
                 ON CONFLICT(context_key) DO UPDATE SET \
                 model_ref = excluded.model_ref, updated_at = excluded.updated_at",
                params![context_key, json],
            )?,
            None => conn.execute(
                "DELETE FROM chat_context_settings WHERE context_key = ?1",
                [context_key],
            )?,
        };
        Ok(())
    }
}

struct Segment {
    id: String,
    source: String,
    speaker_id: Option<i64>,
    text: String,
    offset: f64,
}

impl Segment {
    /// The desktop's chat line. Minutes don't roll over into hours there, so
    /// neither do they here.
    fn line(&self) -> String {
        let minutes = (self.offset / 60.0).floor() as i64;
        let seconds = (self.offset % 60.0).floor() as i64;
        format!(
            "[seg:{} {minutes}:{seconds:02}] ({}) {}",
            self.id,
            model_speaker(&self.source, self.speaker_id),
            self.text
        )
    }
}

/// The desktop's `resolveSpeakerLabel(seg, undefined, "model")`: the user is
/// "You" and an unknown other voice is "Other" when the model reads it.
fn model_speaker(source: &str, speaker_id: Option<i64>) -> String {
    match speaker_label(source, speaker_id).as_str() {
        "Me" => "You".to_owned(),
        "Them" => "Other".to_owned(),
        label => label.to_owned(),
    }
}

#[derive(Debug, PartialEq)]
struct Fitted {
    notes: String,
    notes_truncated: bool,
    lines_kept: usize,
}

/// Fits the notes and the transcript into `budget` characters. The notes go
/// first, whole unless they alone pass the budget. The transcript fills what is
/// left with whole lines from the start, joined by newlines, and stops at the
/// first line that doesn't fit, so what the model reads is an unbroken opening
/// stretch of the recording.
fn fit(lines: &[String], notes: &str, budget: usize) -> Fitted {
    let notes_chars = notes.chars().count();
    let (notes, notes_truncated) = if notes_chars > budget {
        (notes.chars().take(budget).collect(), true)
    } else {
        (notes.to_owned(), false)
    };
    let mut left = budget - notes_chars.min(budget);
    let mut kept = 0;
    for line in lines {
        let cost = line.chars().count() + usize::from(kept > 0);
        if cost > left {
            break;
        }
        left -= cost;
        kept += 1;
    }
    Fitted {
        notes,
        notes_truncated,
        lines_kept: kept,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::open_temp;
    use crate::write::{RecordedSession, TranscriptSegment};

    fn lines(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn everything_fits_under_the_budget() {
        let fitted = fit(&lines(&["abc", "def"]), "notes", 100);
        assert_eq!(
            fitted,
            Fitted {
                notes: "notes".into(),
                notes_truncated: false,
                lines_kept: 2
            }
        );
    }

    #[test]
    fn the_budget_counts_the_newlines_between_lines() {
        // "abc" + "\n" + "def" is 7 characters.
        assert_eq!(fit(&lines(&["abc", "def"]), "", 7).lines_kept, 2);
        assert_eq!(fit(&lines(&["abc", "def"]), "", 6).lines_kept, 1);
    }

    #[test]
    fn the_notes_go_first_and_the_transcript_takes_what_is_left() {
        let fitted = fit(&lines(&["12345", "67890"]), "0123456789", 16);
        assert!(!fitted.notes_truncated);
        assert_eq!(fitted.lines_kept, 1);
    }

    #[test]
    fn the_transcript_stops_at_the_first_line_that_does_not_fit() {
        // The short third line would fit, but nothing after a gap is kept.
        let fitted = fit(&lines(&["aaaa", "bbbbbbbbbb", "c"]), "", 8);
        assert_eq!(fitted.lines_kept, 1);
    }

    #[test]
    fn notes_alone_over_the_budget_are_cut_and_leave_no_transcript() {
        let fitted = fit(&lines(&["abc"]), "ééééé", 3);
        assert_eq!(fitted.notes, "ééé");
        assert!(fitted.notes_truncated);
        assert_eq!(fitted.lines_kept, 0);
    }

    #[test]
    fn characters_are_counted_not_bytes() {
        assert_eq!(fit(&lines(&["日本語"]), "", 3).lines_kept, 1);
    }

    #[test]
    fn lines_match_the_desktop_transcript_context() {
        let seg = |source: &str, speaker_id, offset| Segment {
            id: "s1".into(),
            source: source.into(),
            speaker_id,
            text: "Hello.".into(),
            offset,
        };
        assert_eq!(seg("Mic", None, 0.0).line(), "[seg:s1 0:00] (You) Hello.");
        assert_eq!(
            seg("System", None, 65.9).line(),
            "[seg:s1 1:05] (Other) Hello."
        );
        assert_eq!(
            seg("System", Some(1), 4_503.0).line(),
            "[seg:s1 75:03] (Speaker 2) Hello."
        );
    }

    fn session(id: &str, segments: &[(&str, &str, f64)]) -> RecordedSession {
        RecordedSession {
            id: id.into(),
            title: "Planning".into(),
            started_at: 1_796_392_800,
            duration_seconds: 60.0,
            pinned: false,
            segments: segments
                .iter()
                .map(|(id, text, offset)| TranscriptSegment {
                    id: (*id).into(),
                    text: (*text).into(),
                    offset_seconds: *offset,
                    duration_seconds: 1.0,
                })
                .collect(),
        }
    }

    #[test]
    fn the_context_reads_visible_segments_and_the_notes() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(session(
            "a",
            &[
                ("s2", "Second.", 12.0),
                ("s1", "First.", 3.0),
                ("s3", "Hidden.", 20.0),
            ],
        ))
        .unwrap();
        db.writer
            .lock()
            .unwrap()
            .execute("UPDATE segments SET hidden = 1 WHERE id = 's3'", [])
            .unwrap();
        db.save_note_markdown("a".into(), "## Plan\n\n- ship it".into(), false)
            .unwrap();

        let ctx = db.chat_context("a".into(), 10_000).unwrap();
        assert_eq!(ctx.title, "Planning");
        assert_eq!(
            ctx.transcript,
            "[seg:s1 0:03] (You) First.\n[seg:s2 0:12] (You) Second."
        );
        assert_eq!(ctx.notes, "## Plan\n\n- ship it");
        assert_eq!(ctx.segments_left_out, 0);
        assert_eq!(ctx.transcript_cut_at_seconds, None);
        assert_eq!(
            ctx.cited.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["s1", "s2"]
        );
    }

    #[test]
    fn a_cut_context_says_where_the_transcript_stops() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(session(
            "a",
            &[("s1", "First.", 3.0), ("s2", "Second.", 12.0)],
        ))
        .unwrap();
        let first = "[seg:s1 0:03] (You) First.".chars().count() as u32;

        let ctx = db.chat_context("a".into(), first).unwrap();
        assert_eq!(ctx.transcript, "[seg:s1 0:03] (You) First.");
        assert_eq!(ctx.segments_left_out, 1);
        assert_eq!(ctx.transcript_cut_at_seconds, Some(12.0));
        assert_eq!(ctx.cited.len(), 1);
    }

    #[test]
    fn an_unknown_session_is_an_error() {
        let (_dir, db) = open_temp();
        assert!(db.chat_context("missing".into(), 100).is_err());
    }

    fn message(
        id: &str,
        role: &str,
        content: &str,
        send_id: &str,
        sequence: i64,
    ) -> ChatMessageWrite {
        ChatMessageWrite {
            id: id.into(),
            context_key: "a".into(),
            session_id: Some("a".into()),
            role: role.into(),
            content: content.into(),
            action: (role == "user").then(|| "general".into()),
            send_id: send_id.into(),
            sequence,
        }
    }

    #[test]
    fn messages_round_trip_in_the_desktop_row_shape() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(session("a", &[("s1", "First.", 0.0)]))
            .unwrap();
        db.insert_chat_message(message("u1", "user", "What did we decide?", "send-1", 0))
            .unwrap();
        db.insert_chat_message(message("a1", "assistant", "To ship.", "send-1", 1))
            .unwrap();

        let rows = db.chat_messages("a".into()).unwrap();
        assert_eq!(
            rows,
            vec![
                ChatMessageRow {
                    id: "u1".into(),
                    role: "user".into(),
                    content: "What did we decide?".into(),
                    action: Some("general".into()),
                    send_id: Some("send-1".into()),
                    sequence: Some(0),
                },
                ChatMessageRow {
                    id: "a1".into(),
                    role: "assistant".into(),
                    content: "To ship.".into(),
                    action: None,
                    send_id: Some("send-1".into()),
                    sequence: Some(1),
                },
            ]
        );
        let (session_id, created_at): (String, String) = db
            .writer
            .lock()
            .unwrap()
            .query_row(
                "SELECT session_id, created_at FROM chat_messages WHERE id = 'u1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(session_id, "a");
        assert_eq!(created_at.len(), "2026-12-04 10:00:00".len());

        assert!(db.chat_messages("other".into()).unwrap().is_empty());
        assert_eq!(db.clear_chat("a".into()).unwrap(), 2);
        assert!(db.chat_messages("a".into()).unwrap().is_empty());
    }

    #[test]
    fn deleting_the_session_deletes_its_chat() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(session("a", &[("s1", "First.", 0.0)]))
            .unwrap();
        db.insert_chat_message(message("u1", "user", "Hi", "send-1", 0))
            .unwrap();
        db.delete_session("a".into()).unwrap();
        assert!(db.chat_messages("a".into()).unwrap().is_empty());
    }

    #[test]
    fn the_chat_model_is_set_and_cleared() {
        let (_dir, db) = open_temp();
        assert_eq!(db.chat_model_ref("a".into()).unwrap(), None);
        let json = r#"{"kind":"openai","label":"OpenAI","model":"gpt-5.4-mini"}"#;
        db.set_chat_model_ref("a".into(), Some(json.into()))
            .unwrap();
        db.set_chat_model_ref("a".into(), Some(json.into()))
            .unwrap();
        assert_eq!(
            db.chat_model_ref("a".into()).unwrap().as_deref(),
            Some(json)
        );
        db.set_chat_model_ref("a".into(), None).unwrap();
        assert_eq!(db.chat_model_ref("a".into()).unwrap(), None);
    }
}
