//! Dictations by time or slot, newest or oldest first.

use serde::Serialize;

use crate::sql::Sql;
use crate::time::{local_time, Order, Window};
use crate::view::{Scope, View};
use crate::{bad_cursor, page_size, Error, Library, Page, Result};

const DEFAULT_PAGE: u32 = 50;
const MAX_PAGE: u32 = 200;

#[derive(Clone, Debug, Default)]
pub struct DictationQuery {
    pub window: Option<Window>,
    /// A slot's name (ignoring case) or id.
    pub slot: Option<String>,
    pub order: Order,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

/// Where the dictated text went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum DictationAction {
    #[serde(rename = "pasted")]
    Pasted,
    #[serde(rename = "copied")]
    Copied,
    #[serde(rename = "saved as note")]
    SavedAsNote,
}

impl DictationAction {
    fn from_db(s: &str) -> Self {
        match s {
            "clipboard" => DictationAction::Copied,
            "new-note" => DictationAction::SavedAsNote,
            _ => DictationAction::Pasted,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Dictation {
    pub id: String,
    pub when: String,
    pub slot: String,
    pub action: DictationAction,
    pub text: String,
    /// The words as heard, when clean-up changed them and the view allows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heard: Option<String>,
    /// The note session a dictation saved as a note created.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip)]
    created_at: String,
}

impl Library {
    pub fn dictations(&self, view: &View, q: &DictationQuery) -> Result<Page<Dictation>> {
        if !view.dictations {
            return Err(Error::Invalid(
                "This connection can't see dictations.".into(),
            ));
        }
        let limit = page_size(q.limit, DEFAULT_PAGE, MAX_PAGE)?;
        let conn = self.open()?;
        let scope = Scope::load(&conn, view)?;
        let sql = list_sql(&scope, q, limit)?;
        let items = sql.rows(&conn, |r| {
            let text: String = r.get(5)?;
            let heard: String = r.get(4)?;
            Ok(Dictation {
                id: r.get(0)?,
                when: local_time(&r.get::<_, String>(1)?),
                slot: r.get(2)?,
                action: DictationAction::from_db(&r.get::<_, String>(3)?),
                heard: (view.raw_dictation_text && heard.trim() != text.trim()).then_some(heard),
                text,
                session_id: r.get(6)?,
                created_at: r.get(1)?,
            })
        })?;
        Ok(Page::from_overfetch(items, limit, |d| {
            format!("{}|{}", d.created_at, d.id)
        }))
    }
}

fn list_sql(scope: &Scope, q: &DictationQuery, limit: u32) -> Result<Sql> {
    let mut sql = Sql::new(
        "SELECT d.id, d.created_at, d.slot_name, d.output_action, d.input_text, d.output_text, d.session_id \
         FROM dictation_history d WHERE 1",
    );
    scope.dictation_visible(&mut sql, "d");
    if let Some(w) = &q.window {
        sql.bind(" AND d.created_at >= ?", w.db_start())
            .bind(" AND d.created_at < ?", w.db_end());
    }
    if let Some(slot) = &q.slot {
        sql.bind(" AND (d.slot_id = ?", slot.clone())
            .bind(" OR d.slot_name = ? COLLATE NOCASE)", slot.clone());
    }
    let (cmp, dir) = match q.order {
        Order::Newest => ("<", "DESC"),
        Order::Oldest => (">", "ASC"),
    };
    if let Some(cursor) = &q.cursor {
        let (at, id) = cursor.split_once('|').ok_or_else(bad_cursor)?;
        sql.bind(&format!(" AND (d.created_at {cmp} ?"), at.to_owned())
            .bind(" OR (d.created_at = ?", at.to_owned())
            .bind(&format!(" AND d.id {cmp} ?))"), id.to_owned());
    }
    sql.push(&format!(" ORDER BY d.created_at {dir}, d.id {dir}"))
        .bind(" LIMIT ?", i64::from(limit) + 1);
    Ok(sql)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;
    use crate::sql::assert_no_full_scan;
    use crate::SearchQuery;

    fn library() -> Fixture {
        let fx = Fixture::new();
        fx.dictation(
            "p",
            "paste",
            "2026-12-02 10:00:00",
            "Ship it Friday",
            "um ship it friday",
        );
        fx.dictation(
            "c",
            "clipboard",
            "2026-12-02 11:00:00",
            "Copied text",
            "Copied text",
        );
        fx.note_only("ns", "Idea", "2026-12-02 12:00:00");
        fx.dictation(
            "n",
            "new-note",
            "2026-12-02 12:00:00",
            "Idea: offline mode",
            "idea offline mode",
        );
        fx.exec("UPDATE dictation_history SET session_id = 'ns' WHERE id = 'n'");
        fx
    }

    fn ids(fx: &Fixture, view: &View) -> Vec<String> {
        fx.library()
            .dictations(view, &DictationQuery::default())
            .unwrap()
            .items
            .into_iter()
            .map(|d| d.id)
            .collect()
    }

    #[test]
    fn default_view_shows_only_dictations_saved_as_notes() {
        let fx = library();
        assert_eq!(ids(&fx, &View::default()), ["n"]);
        let sent = View {
            dictations_sent_elsewhere: true,
            ..View::default()
        };
        assert_eq!(ids(&fx, &sent), ["n", "c", "p"]);
    }

    #[test]
    fn raw_text_appears_only_when_allowed_and_different() {
        let fx = library();
        let all = View {
            dictations_sent_elsewhere: true,
            ..View::default()
        };
        let page = fx
            .library()
            .dictations(&all, &DictationQuery::default())
            .unwrap();
        assert!(page.items.iter().all(|d| d.heard.is_none()));
        let raw = View {
            raw_dictation_text: true,
            ..all
        };
        let page = fx
            .library()
            .dictations(&raw, &DictationQuery::default())
            .unwrap();
        let heard: Vec<_> = page
            .items
            .iter()
            .map(|d| (d.id.as_str(), d.heard.as_deref()))
            .collect();
        assert_eq!(
            heard,
            [
                ("n", Some("idea offline mode")),
                ("c", None),
                ("p", Some("um ship it friday"))
            ]
        );
        assert_eq!(page.items[2].action, DictationAction::Pasted);
    }

    #[test]
    fn a_note_dictation_hides_with_its_folder() {
        let fx = library();
        fx.folder("p", "Personal", None);
        fx.file("ns", "p");
        let view = View {
            hidden_folders: vec!["p".into()],
            ..View::default()
        };
        assert!(ids(&fx, &view).is_empty());
    }

    #[test]
    fn a_note_dictation_whose_session_is_gone_hides_while_any_folder_is_hidden() {
        let fx = library();
        fx.folder("p", "Personal", None);
        fx.file("ns", "p");
        let all = View {
            dictations_sent_elsewhere: true,
            ..View::default()
        };
        let hiding = View {
            hidden_folders: vec!["p".into()],
            ..all.clone()
        };
        fx.exec("DELETE FROM sessions WHERE id = 'ns'");

        assert_eq!(ids(&fx, &hiding), ["c", "p"]);
        let lib = fx.library();
        let status = lib.status(&hiding).unwrap();
        assert_eq!(status.dictations, Some(2));
        let found = |view: &View| {
            let q = SearchQuery {
                query: "offline".into(),
                ..SearchQuery::default()
            };
            lib.search(view, &q).unwrap().items.len()
        };
        assert_eq!(found(&hiding), 0);

        assert_eq!(ids(&fx, &all), ["n", "c", "p"]);
        assert_eq!(found(&all), 1);
    }

    #[test]
    fn pages_and_filters() {
        let fx = library();
        let all = View {
            dictations_sent_elsewhere: true,
            ..View::default()
        };
        let lib = fx.library();
        let first = lib
            .dictations(
                &all,
                &DictationQuery {
                    limit: Some(2),
                    order: Order::Oldest,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            first
                .items
                .iter()
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>(),
            ["p", "c"]
        );
        let rest = lib
            .dictations(
                &all,
                &DictationQuery {
                    limit: Some(2),
                    order: Order::Oldest,
                    cursor: first.next_cursor,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            rest.items.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
            ["n"]
        );
        assert!(!rest.more);
        let slot = lib
            .dictations(
                &all,
                &DictationQuery {
                    slot: Some("quick".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(slot.items.len(), 3);
    }

    #[test]
    fn list_uses_indexes() {
        let fx = library();
        let conn = fx.library().open().unwrap();
        let view = View {
            hidden_folders: vec!["p".into()],
            ..View::default()
        };
        let scope = Scope::load(&conn, &view).unwrap();
        let q = DictationQuery {
            cursor: Some("2026-12-02 10:00:00|x".into()),
            ..Default::default()
        };
        assert_no_full_scan(&list_sql(&scope, &q, 50).unwrap().plan(&conn));
    }
}
