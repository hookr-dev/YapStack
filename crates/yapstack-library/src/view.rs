//! What one client may see, and the SQL predicates that enforce it. Every
//! query applies these inside its `WHERE`, so nothing outside the view is
//! returned, counted or linked.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::sql::Sql;
use crate::{Error, Result};

/// One client's view of the library. Sessions are visible when their
/// transcripts or their notes are; a session filed in a hidden folder, or in
/// any folder below one, is invisible even when it is also filed elsewhere.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct View {
    pub transcripts: bool,
    pub notes: bool,
    pub dictations: bool,
    /// Dictations pasted or copied into another app. Off by default: they
    /// were messages to other people.
    pub dictations_sent_elsewhere: bool,
    /// The words as heard, before clean-up, where they differ from the output.
    pub raw_dictation_text: bool,
    pub hidden_folders: Vec<String>,
}

impl Default for View {
    fn default() -> Self {
        View {
            transcripts: true,
            notes: true,
            dictations: true,
            dictations_sent_elsewhere: false,
            raw_dictation_text: false,
            hidden_folders: Vec::new(),
        }
    }
}

impl View {
    pub fn sessions_visible(&self) -> bool {
        self.transcripts || self.notes
    }
}

#[derive(Debug)]
struct Folder {
    name: String,
    parent: Option<String>,
}

/// A view resolved against the library's folder tree for one call.
pub(crate) struct Scope<'v> {
    pub view: &'v View,
    folders: HashMap<String, Folder>,
    /// JSON array of the hidden folders and every folder below them.
    hidden_json: Option<String>,
}

impl<'v> Scope<'v> {
    pub fn load(conn: &Connection, view: &'v View) -> Result<Self> {
        let folders: HashMap<String, Folder> = Sql::new("SELECT id, name, parent_id FROM folders")
            .rows(conn, |r| {
                Ok((
                    r.get(0)?,
                    Folder {
                        name: r.get(1)?,
                        parent: r.get(2)?,
                    },
                ))
            })?
            .into_iter()
            .collect();
        let mut scope = Scope {
            view,
            folders,
            hidden_json: None,
        };
        let hidden = scope.subtree(view.hidden_folders.iter().cloned());
        scope.hidden_json = (!hidden.is_empty()).then(|| json_array(&hidden));
        Ok(scope)
    }

    /// `roots` and every folder below them.
    fn subtree(&self, roots: impl IntoIterator<Item = String>) -> HashSet<String> {
        let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
        for (id, f) in &self.folders {
            if let Some(parent) = &f.parent {
                children.entry(parent).or_default().push(id);
            }
        }
        let mut out = HashSet::new();
        let mut stack: Vec<String> = roots.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let Some(kids) = children.get(id.as_str()) {
                if !out.contains(&id) {
                    stack.extend(kids.iter().map(|k| k.to_string()));
                }
            }
            out.insert(id);
        }
        out
    }

    /// Whether the folder is hidden or below a hidden one. Synced moves can
    /// leave a parent cycle, so the walk stops after visiting every folder.
    fn is_hidden(&self, folder_id: &str) -> bool {
        let mut cur = Some(folder_id);
        for _ in 0..=self.folders.len() {
            let Some(id) = cur else { break };
            if self.view.hidden_folders.iter().any(|h| h == id) {
                return true;
            }
            cur = self.folders.get(id).and_then(|f| f.parent.as_deref());
        }
        false
    }

    /// The folder a `folder` argument names (its id, or its name ignoring
    /// case) and every folder below it, as a JSON array for `json_each`.
    pub fn folder_filter(&self, arg: &str) -> Result<String> {
        let wanted = arg.to_lowercase();
        let ids: Vec<&String> = self
            .folders
            .iter()
            .filter(|(id, f)| *id == arg || f.name.to_lowercase() == wanted)
            .map(|(id, _)| id)
            .filter(|id| !self.is_hidden(id))
            .collect();
        match ids.as_slice() {
            [] => Err(Error::NotFound(format!(
                "No folder named \"{arg}\" in this connection's view."
            ))),
            [id] => Ok(json_array(&self.subtree([id.to_string()]))),
            many => Err(Error::Invalid(format!(
                "Several folders are named \"{arg}\"; pass one of these folder ids instead: {}",
                many.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    /// Appends ` AND <session {alias} is visible>`.
    pub fn session_visible(&self, sql: &mut Sql, alias: &str) {
        if !self.view.sessions_visible() {
            sql.push(" AND 0");
            return;
        }
        if let Some(hidden) = &self.hidden_json {
            sql.bind(
                &format!(
                    " AND NOT EXISTS (SELECT 1 FROM session_folders hf \
                     WHERE hf.session_id = {alias}.id \
                     AND hf.folder_id IN (SELECT value FROM json_each(?)))"
                ),
                hidden.clone(),
            );
        }
    }

    /// Appends ` AND <dictation {alias} is visible>`. A dictation saved as a
    /// note is hidden with its session's folder. Once that session is gone,
    /// its folder is unknown, so any hidden folder hides the dictation.
    pub fn dictation_visible(&self, sql: &mut Sql, alias: &str) {
        if !self.view.dictations {
            sql.push(" AND 0");
            return;
        }
        if !self.view.dictations_sent_elsewhere {
            sql.push(&format!(" AND {alias}.output_action = 'new-note'"));
        }
        if let Some(hidden) = &self.hidden_json {
            sql.bind(
                &format!(
                    " AND ({alias}.output_action <> 'new-note' \
                     OR EXISTS (SELECT 1 FROM sessions ns WHERE ns.id = {alias}.session_id)) \
                     AND NOT EXISTS (SELECT 1 FROM session_folders hf \
                     WHERE hf.session_id = {alias}.session_id \
                     AND hf.folder_id IN (SELECT value FROM json_each(?)))"
                ),
                hidden.clone(),
            );
        }
    }
}

/// Appends ` AND <session {alias} is filed in one of the folders>`.
pub(crate) fn in_folders(sql: &mut Sql, alias: &str, folders_json: String) {
    sql.bind(
        &format!(
            " AND EXISTS (SELECT 1 FROM session_folders ff WHERE ff.session_id = {alias}.id \
             AND ff.folder_id IN (SELECT value FROM json_each(?)))"
        ),
        folders_json,
    );
}

fn json_array(ids: &HashSet<String>) -> String {
    let mut sorted: Vec<&String> = ids.iter().collect();
    sorted.sort();
    let quoted: Vec<String> = sorted
        .into_iter()
        .map(|id| format!("\"{}\"", id.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect();
    format!("[{}]", quoted.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;

    fn tree() -> Fixture {
        let fx = Fixture::new();
        fx.folder("work", "Work", None);
        fx.folder("q4", "Q4", Some("work"));
        fx.folder("personal", "Personal", None);
        fx.folder("health", "Health", Some("personal"));
        fx.folder("dup-a", "Archive", Some("work"));
        fx.folder("dup-b", "Archive", Some("personal"));
        fx
    }

    #[test]
    fn hidden_folders_cover_their_descendants() {
        let fx = tree();
        let conn = fx.library().open().unwrap();
        let view = View {
            hidden_folders: vec!["personal".into()],
            ..View::default()
        };
        let scope = Scope::load(&conn, &view).unwrap();
        assert_eq!(
            scope.hidden_json.as_deref(),
            Some(r#"["dup-b","health","personal"]"#)
        );
    }

    #[test]
    fn folder_filter_resolves_names_and_refuses_hidden_or_ambiguous_ones() {
        let fx = tree();
        let conn = fx.library().open().unwrap();
        let view = View {
            hidden_folders: vec!["personal".into()],
            ..View::default()
        };
        let scope = Scope::load(&conn, &view).unwrap();
        assert_eq!(
            scope.folder_filter("work").unwrap(),
            r#"["dup-a","q4","work"]"#
        );
        assert_eq!(scope.folder_filter("q4").unwrap(), r#"["q4"]"#);
        assert!(matches!(
            scope.folder_filter("Health"),
            Err(Error::NotFound(_))
        ));
        assert!(matches!(
            scope.folder_filter("health"),
            Err(Error::NotFound(_))
        ));
        // "Archive" also names a folder under the hidden one; only the visible one counts.
        assert_eq!(scope.folder_filter("archive").unwrap(), r#"["dup-a"]"#);

        let open = View::default();
        let scope = Scope::load(&conn, &open).unwrap();
        assert!(matches!(
            scope.folder_filter("Archive"),
            Err(Error::Invalid(_))
        ));
    }
}
