//! Session notes as Markdown, bounded per note and per call.

use serde::Serialize;

use crate::markdown::note_to_markdown;
use crate::sql::Sql;
use crate::time::local_time;
use crate::view::{Scope, View};
use crate::{Error, Library, Result};

pub const MAX_SESSIONS: usize = 10;
pub const NOTE_CHARS: usize = 20_000;
const CALL_CHARS: usize = 60_000;

#[derive(Clone, Debug, Default)]
pub struct NotesQuery {
    pub session_ids: Vec<String>,
    /// Chars per note, up to 20,000.
    pub max_chars: Option<usize>,
    /// Where to start in each note, in chars; a previous `next_offset`.
    pub offset: usize,
}

#[derive(Debug, Serialize)]
pub struct Note {
    pub session_id: String,
    pub title: String,
    pub updated: String,
    pub markdown: String,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct NotesPage {
    pub notes: Vec<Note>,
    /// Requested sessions with no note in this view.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_found: Vec<String>,
}

impl Library {
    pub fn notes(&self, view: &View, q: &NotesQuery) -> Result<NotesPage> {
        if !view.notes {
            return Err(Error::Invalid("This connection can't see notes.".into()));
        }
        if q.session_ids.is_empty() || q.session_ids.len() > MAX_SESSIONS {
            return Err(Error::Invalid(format!(
                "pass 1 to {MAX_SESSIONS} session ids"
            )));
        }
        let per_note = match q.max_chars {
            None => NOTE_CHARS,
            Some(n) if (1..=NOTE_CHARS).contains(&n) => n,
            Some(n) => {
                return Err(Error::Invalid(format!(
                    "max_chars {n} is out of range; use 1 to {NOTE_CHARS}"
                )))
            }
        };
        let conn = self.open()?;
        let scope = Scope::load(&conn, view)?;
        let mut budget = CALL_CHARS;
        let mut page = NotesPage {
            notes: Vec::new(),
            not_found: Vec::new(),
        };
        for id in &q.session_ids {
            let mut sql = Sql::new(
                "SELECT s.title, n.content, n.updated_at FROM notes n \
                 JOIN sessions s ON s.id = n.session_id",
            );
            sql.bind(" WHERE n.session_id = ?", id.clone());
            scope.session_visible(&mut sql, "s");
            let row = sql
                .rows(&conn, |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .into_iter()
                .next();
            let Some((title, html, updated)) = row else {
                page.not_found.push(id.clone());
                continue;
            };
            let md = note_to_markdown(&html);
            if md.is_empty() {
                page.not_found.push(id.clone());
                continue;
            }
            let total = md.chars().count();
            let take = per_note.min(budget);
            let markdown: String = md.chars().skip(q.offset).take(take).collect();
            let end = q.offset + markdown.chars().count();
            budget -= markdown.chars().count();
            page.notes.push(Note {
                session_id: id.clone(),
                title,
                updated: local_time(&updated),
                markdown,
                truncated: end < total,
                next_offset: (end < total).then_some(end),
            });
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;

    #[test]
    fn notes_come_back_as_markdown_with_misses_listed() {
        let fx = Fixture::new();
        fx.recorded("a", "Design review", "2026-12-02 09:00:00", 60.0);
        fx.note("a", "<h1>Plan</h1><p>Ship <em>JSON</em></p>");
        fx.recorded("b", "No notes", "2026-12-02 10:00:00", 60.0);
        fx.recorded("c", "Hidden", "2026-12-02 11:00:00", 60.0);
        fx.note("c", "<p>private</p>");
        fx.folder("p", "Personal", None);
        fx.file("c", "p");
        let view = View {
            hidden_folders: vec!["p".into()],
            ..View::default()
        };
        let q = NotesQuery {
            session_ids: vec!["a".into(), "b".into(), "c".into()],
            ..Default::default()
        };
        let page = fx.library().notes(&view, &q).unwrap();
        assert_eq!(page.notes.len(), 1);
        assert_eq!(page.notes[0].markdown, "# Plan\n\nShip *JSON*");
        assert!(!page.notes[0].truncated);
        assert_eq!(page.not_found, ["b", "c"]);
    }

    #[test]
    fn long_notes_page_by_offset() {
        let fx = Fixture::new();
        fx.recorded("a", "Long", "2026-12-02 09:00:00", 60.0);
        fx.note("a", &format!("<p>{}</p>", "é".repeat(25_000)));
        let lib = fx.library();
        let first = lib
            .notes(
                &View::default(),
                &NotesQuery {
                    session_ids: vec!["a".into()],
                    ..Default::default()
                },
            )
            .unwrap();
        let note = &first.notes[0];
        assert_eq!(note.markdown.chars().count(), NOTE_CHARS);
        assert_eq!(note.next_offset, Some(NOTE_CHARS));
        let rest = lib
            .notes(
                &View::default(),
                &NotesQuery {
                    session_ids: vec!["a".into()],
                    offset: NOTE_CHARS,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(rest.notes[0].markdown.chars().count(), 5_000);
        assert!(!rest.notes[0].truncated);
    }

    #[test]
    fn the_call_budget_caps_many_notes() {
        let fx = Fixture::new();
        for i in 0..4 {
            let id = format!("s{i}");
            fx.recorded(&id, "Long", "2026-12-02 09:00:00", 60.0);
            fx.note(&id, &format!("<p>{}</p>", "x".repeat(19_000)));
        }
        let ids = (0..4).map(|i| format!("s{i}")).collect();
        let page = fx
            .library()
            .notes(
                &View::default(),
                &NotesQuery {
                    session_ids: ids,
                    ..Default::default()
                },
            )
            .unwrap();
        let total: usize = page.notes.iter().map(|n| n.markdown.len()).sum();
        assert_eq!(total, CALL_CHARS);
        assert!(page.notes[3].truncated);
    }

    #[test]
    fn arguments_are_checked() {
        let fx = Fixture::new();
        let lib = fx.library();
        let many = NotesQuery {
            session_ids: (0..11).map(|i| i.to_string()).collect(),
            ..Default::default()
        };
        assert!(matches!(
            lib.notes(&View::default(), &many),
            Err(Error::Invalid(_))
        ));
        let view = View {
            notes: false,
            ..View::default()
        };
        let one = NotesQuery {
            session_ids: vec!["a".into()],
            ..Default::default()
        };
        assert!(matches!(lib.notes(&view, &one), Err(Error::Invalid(_))));
    }
}
