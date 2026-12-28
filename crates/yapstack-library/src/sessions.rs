//! Sessions by time, folder, tag, pin or type, newest or oldest first.

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use yapstack_schema::VISIBLE_SEGMENT;

use crate::excerpt;
use crate::markdown::note_to_markdown;
use crate::sql::Sql;
use crate::time::{local_time, Order, Window};
use crate::view::{in_folders, Scope, View};
use crate::{bad_cursor, page_size, Error, Library, Page, Result};

const DEFAULT_PAGE: u32 = 25;
const MAX_PAGE: u32 = 100;
const PREVIEW_CHARS: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionType {
    Recorded,
    NoteOnly,
}

impl SessionType {
    fn db(self) -> &'static str {
        match self {
            SessionType::Recorded => "transcription",
            SessionType::NoteOnly => "manual",
        }
    }

    fn from_db(s: &str) -> Self {
        if s == "manual" {
            SessionType::NoteOnly
        } else {
            SessionType::Recorded
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Complete,
    /// Still being recorded, on this device or another.
    Recording,
}

#[derive(Clone, Debug, Default)]
pub struct SessionQuery {
    pub window: Option<Window>,
    pub folder: Option<String>,
    pub tag: Option<String>,
    pub pinned: Option<bool>,
    pub session_type: Option<SessionType>,
    pub order: Order,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SessionCard {
    pub id: String,
    pub title: String,
    pub start: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
    pub status: SessionStatus,
    #[serde(rename = "type")]
    pub session_type: SessionType,
    pub folders: Vec<String>,
    pub tags: Vec<String>,
    pub pinned: bool,
    /// Absent when this view can't see notes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_notes: Option<bool>,
    /// Absent when this view can't see transcripts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(skip)]
    created_at: String,
}

/// How far before a window a session may have started and still overlap it.
/// Recordings don't run past a day.
const OVERLAP_LOOKBACK: &str = "-1 day";

/// Appends the filters a session `alias` must pass: the view, the window
/// (a session counts when it overlaps it) and the folder.
pub(crate) fn session_filters(
    sql: &mut Sql,
    scope: &Scope,
    alias: &str,
    window: Option<&Window>,
    folder: Option<&str>,
) -> Result<()> {
    scope.session_visible(sql, alias);
    if let Some(w) = window {
        let start = w.db_start();
        sql.bind(&format!(" AND {alias}.created_at < ?"), w.db_end())
            .bind(
                &format!(" AND {alias}.created_at >= datetime(?, '{OVERLAP_LOOKBACK}')"),
                start.clone(),
            )
            .bind(&format!(" AND ({alias}.created_at >= ?"), start.clone())
            .bind(
                &format!(
                    " OR CASE WHEN {alias}.status = 'recording' THEN datetime('now') \
                     ELSE datetime({alias}.created_at, '+' || CAST(COALESCE({alias}.duration_seconds, 0) AS INTEGER) || ' seconds') \
                     END > ?)"
                ),
                start,
            );
    }
    if let Some(folder) = folder {
        in_folders(sql, alias, scope.folder_filter(folder)?);
    }
    Ok(())
}

impl Library {
    pub fn list_sessions(&self, view: &View, q: &SessionQuery) -> Result<Page<SessionCard>> {
        let limit = page_size(q.limit, DEFAULT_PAGE, MAX_PAGE)?;
        let conn = self.open()?;
        let scope = Scope::load(&conn, view)?;
        let mut cards = list_sql(&conn, &scope, q, limit)?.rows(&conn, |r| {
            let created_at: String = r.get(2)?;
            Ok(SessionCard {
                id: r.get(0)?,
                title: r.get(1)?,
                start: local_time(&created_at),
                duration_seconds: r.get(3)?,
                status: if r.get::<_, String>(4)? == "recording" {
                    SessionStatus::Recording
                } else {
                    SessionStatus::Complete
                },
                session_type: SessionType::from_db(&r.get::<_, String>(5)?),
                folders: Vec::new(),
                tags: Vec::new(),
                pinned: r.get::<_, i64>(6)? != 0,
                has_notes: None,
                words: None,
                preview: None,
                created_at,
            })
        })?;
        for card in &mut cards {
            fill_details(&conn, view, card)?;
        }
        Ok(Page::from_overfetch(cards, limit, |c| {
            format!("{}|{}", c.created_at, c.id)
        }))
    }
}

fn list_sql(conn: &Connection, scope: &Scope, q: &SessionQuery, limit: u32) -> Result<Sql> {
    let mut sql = Sql::new(
        "SELECT s.id, s.title, s.created_at, s.duration_seconds, s.status, s.session_type, s.is_pinned \
         FROM sessions s WHERE 1",
    );
    session_filters(&mut sql, scope, "s", q.window.as_ref(), q.folder.as_deref())?;
    if let Some(tag) = &q.tag {
        let tag_id: String = conn
            .query_row(
                "SELECT id FROM tags WHERE id = ?1 OR name = ?1 COLLATE NOCASE",
                [tag],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("No tag named \"{tag}\".")))?;
        sql.bind(
            " AND EXISTS (SELECT 1 FROM session_tags st WHERE st.session_id = s.id AND st.tag_id = ?)",
            tag_id,
        );
    }
    if let Some(pinned) = q.pinned {
        sql.bind(" AND s.is_pinned = ?", i64::from(pinned));
    }
    if let Some(kind) = q.session_type {
        sql.bind(" AND s.session_type = ?", kind.db().to_owned());
    }
    let (cmp, dir) = match q.order {
        Order::Newest => ("<", "DESC"),
        Order::Oldest => (">", "ASC"),
    };
    if let Some(cursor) = &q.cursor {
        let (at, id) = cursor.split_once('|').ok_or_else(bad_cursor)?;
        sql.bind(&format!(" AND (s.created_at {cmp} ?"), at.to_owned())
            .bind(" OR (s.created_at = ?", at.to_owned())
            .bind(&format!(" AND s.id {cmp} ?))"), id.to_owned());
    }
    sql.push(&format!(" ORDER BY s.created_at {dir}, s.id {dir}"))
        .bind(" LIMIT ?", i64::from(limit) + 1);
    Ok(sql)
}

/// Adds the card's folders, tags, word count, notes flag and preview.
fn fill_details(conn: &Connection, view: &View, card: &mut SessionCard) -> Result<()> {
    let names = |sql: &str| -> Result<Vec<String>> {
        let mut stmt = conn.prepare_cached(sql)?;
        let rows = stmt.query_map([&card.id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    };
    card.folders = names(
        "SELECT f.name FROM session_folders sf JOIN folders f ON f.id = sf.folder_id \
         WHERE sf.session_id = ?1 ORDER BY f.name",
    )?;
    card.tags = names(
        "SELECT t.name FROM session_tags st JOIN tags t ON t.id = st.tag_id \
         WHERE st.session_id = ?1 ORDER BY t.name",
    )?;

    if view.transcripts {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT text FROM segments WHERE session_id = ?1 AND {VISIBLE_SEGMENT} \
             ORDER BY audio_offset_seconds",
        ))?;
        let mut rows = stmt.query([&card.id])?;
        let (mut words, mut head) = (0u64, String::new());
        while let Some(row) = rows.next()? {
            let text: String = row.get(0)?;
            words += text.split_whitespace().count() as u64;
            if head.len() < PREVIEW_CHARS * 4 {
                head.push_str(&text);
                head.push(' ');
            }
        }
        card.words = Some(words);
        if !head.trim().is_empty() {
            card.preview = Some(excerpt::head(&head, PREVIEW_CHARS));
        }
    }
    if view.notes {
        let html: Option<String> = conn
            .query_row(
                "SELECT content FROM notes WHERE session_id = ?1",
                [&card.id],
                |r| r.get(0),
            )
            .optional()?;
        let md = html.map(|h| note_to_markdown(&h)).unwrap_or_default();
        card.has_notes = Some(!md.is_empty());
        if card.preview.is_none() && !md.is_empty() {
            card.preview = Some(excerpt::head(&md, PREVIEW_CHARS));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;
    use crate::sql::assert_no_full_scan;
    use chrono::{DateTime, FixedOffset};

    fn now() -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339("2026-12-03T15:00:00+00:00").unwrap()
    }

    fn library() -> Fixture {
        let fx = Fixture::new();
        fx.recorded("design", "Design review", "2026-12-02 09:00:00", 3600.0);
        fx.segment(
            "design",
            "d1",
            "Mic",
            None,
            0.0,
            "Let's settle the export format.",
        );
        fx.segment("design", "d2", "System", None, 5.0, "JSON, with CSV later.");
        fx.note("design", "<p>Decided: <strong>JSON</strong></p>");
        fx.recorded("late", "Late call", "2026-12-01 23:30:00", 7200.0);
        fx.note_only("ideas", "Ideas", "2026-12-02 18:00:00");
        fx.note("ideas", "<p>Ship it</p>");
        fx.recorded("old", "Old sync", "2026-11-20 10:00:00", 600.0);
        fx.folder("personal", "Personal", None);
        fx.folder("health", "Health", Some("personal"));
        fx.recorded("doctor", "Doctor", "2026-12-02 11:00:00", 900.0);
        fx.file("doctor", "health");
        fx.folder("work", "Work", None);
        fx.file("design", "work");
        fx.tag("design", "Roadmap");
        fx.exec("UPDATE sessions SET is_pinned = 1 WHERE id = 'old'");
        fx
    }

    fn ids(page: &Page<SessionCard>) -> Vec<&str> {
        page.items.iter().map(|c| c.id.as_str()).collect()
    }

    fn query(window: &str) -> SessionQuery {
        SessionQuery {
            window: Some(Window::when(window, &now()).unwrap()),
            ..SessionQuery::default()
        }
    }

    #[test]
    fn window_takes_overlapping_sessions_newest_first() {
        let fx = library();
        let page = fx
            .library()
            .list_sessions(&View::default(), &query("2026-12-02"))
            .unwrap();
        // "late" started the evening before and ran into the day.
        assert_eq!(ids(&page), ["ideas", "doctor", "design", "late"]);
        assert!(!page.more);
    }

    #[test]
    fn hidden_folders_hide_their_sessions_everywhere() {
        let fx = library();
        let view = View {
            hidden_folders: vec!["personal".into()],
            ..View::default()
        };
        let page = fx
            .library()
            .list_sessions(&view, &query("2026-12-02"))
            .unwrap();
        assert_eq!(ids(&page), ["ideas", "design", "late"]);
        let q = SessionQuery {
            folder: Some("Health".into()),
            ..SessionQuery::default()
        };
        assert!(matches!(
            fx.library().list_sessions(&view, &q),
            Err(Error::NotFound(_))
        ));
    }

    #[test]
    fn filters_by_folder_tag_pin_and_type() {
        let fx = library();
        let lib = fx.library();
        let v = View::default();
        let by = |q: SessionQuery| lib.list_sessions(&v, &q).unwrap();
        let folder = by(SessionQuery {
            folder: Some("personal".into()),
            ..Default::default()
        });
        assert_eq!(ids(&folder), ["doctor"]);
        let tag = by(SessionQuery {
            tag: Some("roadmap".into()),
            ..Default::default()
        });
        assert_eq!(ids(&tag), ["design"]);
        let pinned = by(SessionQuery {
            pinned: Some(true),
            ..Default::default()
        });
        assert_eq!(ids(&pinned), ["old"]);
        let notes = by(SessionQuery {
            session_type: Some(SessionType::NoteOnly),
            ..Default::default()
        });
        assert_eq!(ids(&notes), ["ideas"]);
    }

    #[test]
    fn cards_respect_the_kinds_in_view() {
        let fx = library();
        let lib = fx.library();
        let q = SessionQuery {
            folder: Some("work".into()),
            ..Default::default()
        };
        let full = lib.list_sessions(&View::default(), &q).unwrap();
        let card = &full.items[0];
        assert_eq!(card.words, Some(9));
        assert_eq!(card.has_notes, Some(true));
        assert_eq!(card.folders, ["Work"]);
        assert_eq!(card.tags, ["Roadmap"]);
        assert!(card.preview.as_deref().unwrap().starts_with("Let's settle"));

        let notes_only = View {
            transcripts: false,
            ..View::default()
        };
        let card = &lib.list_sessions(&notes_only, &q).unwrap().items[0];
        assert_eq!(card.words, None);
        assert_eq!(card.preview.as_deref(), Some("Decided: **JSON**"));

        let neither = View {
            transcripts: false,
            notes: false,
            ..View::default()
        };
        assert!(lib
            .list_sessions(&neither, &SessionQuery::default())
            .unwrap()
            .items
            .is_empty());
    }

    #[test]
    fn cursor_pages_without_gaps_or_duplicates() {
        let fx = Fixture::new();
        for i in 0..7 {
            // Two sessions share each start time, so the id breaks the tie.
            fx.recorded(
                &format!("a{i}"),
                "A",
                &format!("2026-12-0{} 10:00:00", i / 2 + 1),
                60.0,
            );
        }
        let lib = fx.library();
        for order in [Order::Newest, Order::Oldest] {
            let mut seen = Vec::new();
            let mut cursor = None;
            loop {
                let q = SessionQuery {
                    limit: Some(3),
                    cursor,
                    order,
                    ..Default::default()
                };
                let page = lib.list_sessions(&View::default(), &q).unwrap();
                seen.extend(page.items.iter().map(|c| c.id.clone()));
                if !page.more {
                    break;
                }
                cursor = page.next_cursor;
            }
            let mut sorted = seen.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), 7, "{order:?}: {seen:?}");
        }
    }

    #[test]
    fn bad_arguments_say_what_is_valid() {
        let fx = library();
        let lib = fx.library();
        let q = SessionQuery {
            limit: Some(500),
            ..Default::default()
        };
        assert!(
            matches!(lib.list_sessions(&View::default(), &q), Err(Error::Invalid(m)) if m.contains("1 to 100"))
        );
        let q = SessionQuery {
            cursor: Some("garbage".into()),
            ..Default::default()
        };
        assert!(matches!(
            lib.list_sessions(&View::default(), &q),
            Err(Error::Invalid(_))
        ));
        let q = SessionQuery {
            tag: Some("nope".into()),
            ..Default::default()
        };
        assert!(matches!(
            lib.list_sessions(&View::default(), &q),
            Err(Error::NotFound(_))
        ));
    }

    #[test]
    fn list_uses_indexes() {
        let fx = library();
        let conn = fx.library().open().unwrap();
        let view = View {
            hidden_folders: vec!["personal".into()],
            ..View::default()
        };
        let scope = Scope::load(&conn, &view).unwrap();
        for q in [
            SessionQuery::default(),
            query("last week"),
            SessionQuery {
                folder: Some("work".into()),
                cursor: Some("2026-12-02 09:00:00|x".into()),
                ..query("this week")
            },
        ] {
            assert_no_full_scan(&list_sql(&conn, &scope, &q, 25).unwrap().plan(&conn));
        }
    }
}
