//! What a view holds, as counts. Numbers only, never library text.

use serde::Serialize;

use crate::sql::Sql;
use crate::time::local_time;
use crate::view::{Scope, View};
use crate::{Library, Result};

/// Counts inside one view. A kind the view can't see is absent, not zero.
#[derive(Debug, Default, Serialize)]
pub struct Status {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded_sessions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note_only_sessions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dictations: Option<u64>,
    /// The newest change to anything in view, local time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_changed: Option<String>,
}

impl Library {
    pub fn status(&self, view: &View) -> Result<Status> {
        let conn = self.open()?;
        let scope = Scope::load(&conn, view)?;
        let count = |sql: Sql| -> Result<(u64, Option<String>)> {
            Ok(sql
                .rows(&conn, |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)))?
                .remove(0))
        };
        let mut status = Status::default();
        let mut newest: Vec<String> = Vec::new();
        if view.sessions_visible() {
            for (kind, slot) in [
                ("transcription", &mut status.recorded_sessions),
                ("manual", &mut status.note_only_sessions),
            ] {
                let mut sql = Sql::new("SELECT COUNT(*), MAX(s.updated_at) FROM sessions s");
                sql.bind(" WHERE s.session_type = ?", kind.to_owned());
                scope.session_visible(&mut sql, "s");
                let (n, last) = count(sql)?;
                *slot = Some(n);
                newest.extend(last);
            }
        }
        if view.notes {
            let mut sql = Sql::new(
                "SELECT COUNT(*), MAX(n.updated_at) FROM notes n JOIN sessions s ON s.id = n.session_id \
                 WHERE n.content NOT IN ('', '<p></p>')",
            );
            scope.session_visible(&mut sql, "s");
            let (n, last) = count(sql)?;
            status.notes = Some(n);
            newest.extend(last);
        }
        if view.dictations {
            let mut sql =
                Sql::new("SELECT COUNT(*), MAX(d.created_at) FROM dictation_history d WHERE 1");
            scope.dictation_visible(&mut sql, "d");
            let (n, last) = count(sql)?;
            status.dictations = Some(n);
            newest.extend(last);
        }
        status.last_changed = newest.into_iter().max().map(|t| local_time(&t));
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;

    #[test]
    fn counts_follow_the_view() {
        let fx = Fixture::new();
        fx.recorded("a", "A", "2026-12-01 09:00:00", 60.0);
        fx.recorded("b", "B", "2026-12-02 09:00:00", 60.0);
        fx.note("b", "<p>hi</p>");
        fx.note_only("c", "C", "2026-12-03 09:00:00");
        fx.note("c", "<p></p>");
        fx.dictation("d1", "paste", "2099-06-01 12:00:00", "x", "x");
        fx.dictation("d2", "new-note", "2026-12-01 10:00:00", "y", "y");
        fx.folder("p", "Personal", None);
        fx.file("b", "p");

        let s = fx.library().status(&View::default()).unwrap();
        assert_eq!(
            (
                s.recorded_sessions,
                s.note_only_sessions,
                s.notes,
                s.dictations
            ),
            (Some(2), Some(1), Some(1), Some(1))
        );
        // The pasted dictation is the newest row but is out of view. (Notes
        // stamp `updated_at` with the current time, so only the far-future
        // row is checked.)
        assert!(!s.last_changed.unwrap().starts_with("2099"));

        let narrow = View {
            dictations: false,
            hidden_folders: vec!["p".into()],
            ..View::default()
        };
        let s = fx.library().status(&narrow).unwrap();
        assert_eq!(
            (s.recorded_sessions, s.notes, s.dictations),
            (Some(1), Some(0), None)
        );
    }
}
