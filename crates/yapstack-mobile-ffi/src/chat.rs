//! AI chat over one session: the context the model reads, and the messages in
//! the desktop's `chat_messages` rows, so a conversation started here reads the
//! same on the desktop once the library syncs.

use rusqlite::{params, OptionalExtension};
use yapstack_library::speakers::speaker_label;
use yapstack_schema::VISIBLE_SEGMENT;

use crate::library::{LibraryDatabase, LibraryError};
use crate::write::{require_session, session_missing};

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
    /// Segments left wholly off the end of the transcript to fit. A segment cut
    /// short partway counts as in the transcript, so this can be 0 while
    /// `transcript_cut_at_seconds` says the transcript was cut.
    pub segments_left_out: u32,
    /// Seconds into the recording where the transcript stops, set whenever any
    /// of it was left out, even all of it: the start of the first segment left
    /// out, or within the segment cut short, from the share of its text kept.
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
            let conn = self.writer.lock()?;
            let (title, pinned): (String, bool) = conn
                .query_row(
                    "SELECT title, is_pinned FROM sessions WHERE id = ?1",
                    [&session_id],
                    |r| Ok((r.get(0)?, r.get::<_, i64>(1)? == 1)),
                )
                .optional()?
                .ok_or_else(session_missing)?;
            // The desktop's AI gate: hidden and deleted segments never reach a model.
            let mut stmt = conn.prepare(&format!(
                "SELECT id, source, speaker_id, text, audio_offset_seconds, chunk_duration_seconds \
                 FROM segments WHERE session_id = ?1 AND {VISIBLE_SEGMENT} \
                 ORDER BY audio_offset_seconds ASC",
            ))?;
            let rows = stmt.query_map([&session_id], |r| {
                Ok(Segment {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    speaker_id: r.get(2)?,
                    text: r.get(3)?,
                    offset: r.get(4)?,
                    duration: r.get(5)?,
                })
            })?;
            let segments = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            (title, pinned, segments)
        };
        let notes = self.note_markdown(session_id)?.unwrap_or_default();
        let lines: Vec<String> = segments.iter().map(Segment::line).collect();
        let fitted = fit(&lines, &notes, budget_chars as usize);
        let mut kept: Vec<String> = lines[..fitted.lines_kept].to_vec();
        let mut in_transcript = fitted.lines_kept;
        // Where the transcript stops: at the start of the first segment left out, or partway
        // through the one cut short, at the share of its text kept.
        let mut cut_at = segments.get(fitted.lines_kept).map(|s| s.offset);
        if let Some(prefix_chars) = fitted.partial_chars {
            let segment = &segments[fitted.lines_kept];
            let line = &lines[fitted.lines_kept];
            let text_chars = segment.text.chars().count();
            let text_kept = prefix_chars.saturating_sub(line.chars().count() - text_chars);
            if text_kept > 0 {
                kept.push(line.chars().take(prefix_chars).collect());
                in_transcript += 1;
                let share = text_kept as f64 / text_chars as f64;
                cut_at = Some(segment.offset + segment.duration.max(0.0) * share);
            }
        }
        Ok(ChatContext {
            title,
            pinned,
            transcript: kept.join("\n"),
            notes: fitted.notes,
            notes_truncated: fitted.notes_truncated,
            segments_left_out: (segments.len() - in_transcript) as u32,
            transcript_cut_at_seconds: cut_at,
            cited: segments[..in_transcript]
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
        let conn = self.writer.lock()?;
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
        self.writer.write(|tx| {
            if let Some(session_id) = &message.session_id {
                require_session(tx, session_id)?;
            }
            tx.execute(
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
        })
    }

    /// Deletes the conversation, as the desktop's Clear does. Returns how many rows went.
    pub fn clear_chat(&self, context_key: String) -> Result<u32, LibraryError> {
        self.writer.write(|tx| {
            Ok(tx.execute(
                "DELETE FROM chat_messages WHERE context_key = ?1",
                [context_key],
            )? as u32)
        })
    }

    /// The chat's own model, as the JSON model reference the desktop stores in
    /// `chat_context_settings.model_ref`, or nothing when it follows the defaults.
    pub fn chat_model_ref(&self, context_key: String) -> Result<Option<String>, LibraryError> {
        let conn = self.writer.lock()?;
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
        self.writer.write(|tx| {
            match model_ref {
                Some(json) => tx.execute(
                    "INSERT INTO chat_context_settings (context_key, model_ref, updated_at) \
                 VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) \
                 ON CONFLICT(context_key) DO UPDATE SET \
                 model_ref = excluded.model_ref, updated_at = excluded.updated_at",
                    params![context_key, json],
                )?,
                None => tx.execute(
                    "DELETE FROM chat_context_settings WHERE context_key = ?1",
                    [context_key],
                )?,
            };
            Ok(())
        })
    }
}

struct Segment {
    id: String,
    source: String,
    speaker_id: Option<i64>,
    text: String,
    offset: f64,
    duration: f64,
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
    /// Characters kept from the start of the line after the last whole one,
    /// when that line didn't fit but some of it did.
    partial_chars: Option<usize>,
}

/// Fits the notes and the transcript into `budget` characters. The notes go
/// first, whole unless they alone pass the budget. The transcript fills what is
/// left with whole lines from the start, joined by newlines. The first line
/// that doesn't fit is cut at a sentence or word boundary to fill the rest and
/// nothing after it is kept, so what the model reads is an unbroken opening
/// stretch of the recording, and a recording saved as one long segment still
/// sends its start.
fn fit(lines: &[String], notes: &str, budget: usize) -> Fitted {
    let notes_chars = notes.chars().count();
    let (notes, notes_truncated) = if notes_chars > budget {
        (notes.chars().take(budget).collect(), true)
    } else {
        (notes.to_owned(), false)
    };
    let mut left = budget - notes_chars.min(budget);
    let mut kept = 0;
    let mut partial_chars = None;
    for line in lines {
        let separator = usize::from(kept > 0);
        let cost = line.chars().count() + separator;
        if cost > left {
            let room = left.saturating_sub(separator);
            partial_chars = Some(prefix_at_boundary(line, room)).filter(|&n| n > 0);
            break;
        }
        left -= cost;
        kept += 1;
    }
    Fitted {
        notes,
        notes_truncated,
        lines_kept: kept,
        partial_chars,
    }
}

/// How many characters from the start of `text`, at most `max_chars`, end at
/// a boundary: after the last sentence end in the second half of that stretch,
/// else after the last whole word in it, else (text written without spaces,
/// such as Japanese) at `max_chars`, moved back so a combining mark stays with
/// its letter. Trailing spaces aren't counted.
fn prefix_at_boundary(text: &str, max_chars: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    if max_chars >= chars.len() {
        return chars.len();
    }
    let ends_sentence = |i: usize| match chars[i] {
        '.' | '!' | '?' => chars.get(i + 1).is_none_or(|c| c.is_whitespace()),
        '\u{3002}' | '\u{FF01}' | '\u{FF1F}' => true,
        _ => false,
    };
    let second_half = max_chars / 2..max_chars;
    let cut = if let Some(end) = second_half.clone().rev().find(|&i| ends_sentence(i)) {
        end + 1
    } else if chars[max_chars].is_whitespace() {
        max_chars
    } else if let Some(space) = second_half.rev().find(|&i| chars[i].is_whitespace()) {
        space
    } else {
        let mut cut = max_chars;
        while cut > 0 && joins_previous(chars[cut]) {
            cut -= 1;
        }
        cut
    };
    chars[..cut]
        .iter()
        .rposition(|c| !c.is_whitespace())
        .map_or(0, |i| i + 1)
}

/// Combining marks, the zero-width joiner and variation selectors, which
/// belong to the character before them.
fn joins_previous(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}')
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
                lines_kept: 2,
                partial_chars: None,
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
        // The second line is cut to fill the budget; the short third line would
        // fit too, but nothing after a cut is kept.
        let fitted = fit(&lines(&["aaaa", "bbbbbbbbbb", "c"]), "", 8);
        assert_eq!(fitted.lines_kept, 1);
        assert_eq!(fitted.partial_chars, Some(3));
    }

    #[test]
    fn one_line_over_the_budget_keeps_its_start() {
        // A long recording saved as one segment, as this iPhone saves them.
        let sentence = "We went over the launch plan and the budget for next quarter. ";
        let text = sentence.repeat(6_500 / sentence.len() + 1);
        let line = format!("[seg:s1 0:00] (You) {}", &text[..6_500]);
        let fitted = fit(std::slice::from_ref(&line), "", 6_000);
        assert_eq!(fitted.lines_kept, 0);
        let kept = fitted.partial_chars.expect("a prefix is kept");
        assert!(kept > 5_900 && kept <= 6_000, "kept {kept}");
        // It ends after a whole sentence.
        assert!(line[..kept].ends_with("next quarter."));
    }

    #[test]
    fn a_cut_line_ends_at_a_sentence_or_a_word() {
        // A sentence end in the second half of the room wins.
        assert_eq!(prefix_at_boundary("One two. Three four five", 12), 8);
        // Otherwise the last whole word.
        assert_eq!(prefix_at_boundary("One. Two three four five", 16), 14);
        // A word that ends right at the limit is kept.
        assert_eq!(prefix_at_boundary("one two three", 7), 7);
        // Text without spaces is cut at the limit, or after a full stop of its own.
        assert_eq!(prefix_at_boundary("日本語のテキスト", 3), 3);
        assert_eq!(prefix_at_boundary("今日は晴れ。明日は雨です", 9), 6);
        // A space before the second half isn't used, so a label doesn't take the room.
        assert_eq!(prefix_at_boundary("(You) ééééééééééééééé", 16), 16);
        // A combining mark stays with its letter.
        assert_eq!(prefix_at_boundary("a\u{301}a\u{301}a\u{301}", 3), 2);
        assert_eq!(prefix_at_boundary("short", 10), 5);
        assert_eq!(prefix_at_boundary("anything", 0), 0);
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
            duration: 1.0,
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
                ("s4", "Hidden by the app.", 21.0),
            ],
        ))
        .unwrap();
        db.writer
            .lock()
            .unwrap()
            .execute_batch(
                "UPDATE segments SET hidden = 1 WHERE id = 's3';
                 UPDATE segments SET auto_hidden_by = 'duplicate:x' WHERE id = 's4';",
            )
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
    fn one_long_segment_sends_its_start_and_says_where_it_stops() {
        let (_dir, db) = open_temp();
        let sentence = "We went over the launch plan and the budget for next quarter. ";
        let text = sentence.repeat(6_500 / sentence.len() + 1)[..6_500].to_owned();
        let mut recorded = session("a", &[]);
        recorded.duration_seconds = 400.0;
        recorded.segments = vec![TranscriptSegment {
            id: "s1".into(),
            text: text.clone(),
            offset_seconds: 0.0,
            duration_seconds: 400.0,
        }];
        db.insert_recorded_session(recorded).unwrap();

        let ctx = db.chat_context("a".into(), 6_000).unwrap();
        assert!(ctx
            .transcript
            .starts_with("[seg:s1 0:00] (You) We went over"));
        assert!(ctx.transcript.chars().count() <= 6_000);
        assert!(ctx.transcript.ends_with("next quarter."));
        assert_eq!(ctx.segments_left_out, 0);
        let cut = ctx.transcript_cut_at_seconds.expect("the cut is reported");
        // About 5,980 of 6,500 characters, so about 368 of 400 seconds.
        assert!(cut > 350.0 && cut < 400.0, "cut at {cut}");
        assert_eq!(ctx.cited.len(), 1);
    }

    #[test]
    fn text_without_spaces_still_sends_its_start() {
        for text in [
            "今日は会議で来年の予算を話し合いました".repeat(400),
            "é".repeat(7_000),
            "a\u{301}".repeat(3_500),
        ] {
            let (_dir, db) = open_temp();
            let mut recorded = session("a", &[]);
            recorded.segments = vec![TranscriptSegment {
                id: "s1".into(),
                text,
                offset_seconds: 0.0,
                duration_seconds: 400.0,
            }];
            db.insert_recorded_session(recorded).unwrap();

            let ctx = db.chat_context("a".into(), 6_000).unwrap();
            let kept = ctx.transcript.chars().count();
            assert!(kept > 5_000 && kept <= 6_000, "kept {kept}");
            assert!(!ctx.transcript.ends_with('a'), "a mark left its letter");
            assert!(ctx.transcript_cut_at_seconds.unwrap() > 300.0);
        }
    }

    #[test]
    fn a_transcript_with_no_room_says_it_stops_at_the_start() {
        let (_dir, db) = open_temp();
        db.insert_recorded_session(session("a", &[("s1", "First words here.", 3.0)]))
            .unwrap();
        // Room for the segment's label but none of its words.
        let ctx = db.chat_context("a".into(), 22).unwrap();
        assert_eq!(ctx.transcript, "");
        assert_eq!(ctx.segments_left_out, 1);
        assert_eq!(ctx.transcript_cut_at_seconds, Some(3.0));
        assert!(ctx.cited.is_empty());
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
