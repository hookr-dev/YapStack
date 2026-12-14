//! Keyword search for ⌘K and AI chat, through the search the agent server uses
//! (`yapstack_library::search`). Unlike an AI app's view, the person's own
//! covers everything, including dictations sent elsewhere and the words as heard.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;
use yapstack_library::{Error, HitKind, Matched, SearchHit, SearchQuery, View};

use crate::db_service::{DbService, DbServiceState};

const MAX_RESULTS: u32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum SearchKind {
    Title,
    Note,
    Transcript,
    Dictation,
}

impl From<SearchKind> for HitKind {
    fn from(k: SearchKind) -> Self {
        match k {
            SearchKind::Title => HitKind::Title,
            SearchKind::Note => HitKind::Note,
            SearchKind::Transcript => HitKind::Transcript,
            SearchKind::Dictation => HitKind::Dictation,
        }
    }
}

impl From<HitKind> for SearchKind {
    fn from(k: HitKind) -> Self {
        match k {
            HitKind::Title => SearchKind::Title,
            HitKind::Note => SearchKind::Note,
            HitKind::Transcript => SearchKind::Transcript,
            HitKind::Dictation => SearchKind::Dictation,
        }
    }
}

/// What to search. Limiting the sessions in any way leaves dictations out.
#[derive(Clone, Debug, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySearch {
    pub query: String,
    /// Empty means every kind.
    pub kinds: Vec<SearchKind>,
    /// Only sessions in this folder or one below it.
    pub folder_id: Option<String>,
    pub pinned: Option<bool>,
    /// Only these sessions.
    pub session_ids: Option<Vec<String>>,
    /// At most 100.
    pub limit: u32,
    pub snippet_chars: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SnippetPart {
    pub text: String,
    /// Whether this part is a word that matched.
    pub matched: bool,
}

/// One result. A session has at most one per kind: its best passage
/// stands for its transcript.
#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LibraryHit {
    pub kind: SearchKind,
    /// Null for a dictation that isn't linked to a session.
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub dictation_id: Option<String>,
    pub slot_name: Option<String>,
    /// The speaker of a transcript hit: where it was heard, and who it was.
    pub source: Option<String>,
    pub speaker_id: Option<i64>,
    pub snippet: Vec<SnippetPart>,
    /// Whether the session, or the dictation, has every word of the query.
    pub all_words: bool,
}

#[derive(Clone, Debug, Default, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LibraryResults {
    /// Best first.
    pub hits: Vec<LibraryHit>,
    /// Whether every hit with all the words comes before any with only some. Not so
    /// for a longer query, whose hits are one list.
    pub all_words_first: bool,
}

impl From<SearchHit> for LibraryHit {
    fn from(h: SearchHit) -> Self {
        let mut snippet = Vec::new();
        let mut at = 0;
        let mut push = |from: usize, to: usize, matched| {
            if from < to {
                snippet.push(SnippetPart {
                    text: h.snippet[from..to].to_owned(),
                    matched,
                });
            }
        };
        for mark in &h.marks {
            push(at, mark.start, false);
            push(mark.start, mark.end, true);
            at = mark.end;
        }
        push(at, h.snippet.len(), false);
        LibraryHit {
            kind: h.kind.into(),
            session_id: h.session_id,
            title: h.title,
            dictation_id: h.dictation_id,
            slot_name: h.slot,
            source: h.source,
            speaker_id: h.speaker_id,
            snippet,
            all_words: h.matched == Matched::AllWords,
        }
    }
}

fn search(conn: &Connection, q: LibrarySearch) -> Result<LibraryResults, Error> {
    let view = View {
        dictations_sent_elsewhere: true,
        raw_dictation_text: true,
        ..View::default()
    };
    let query = SearchQuery {
        query: q.query,
        kinds: q.kinds.into_iter().map(Into::into).collect(),
        folder: q.folder_id,
        pinned: q.pinned,
        sessions: q.session_ids,
        limit: Some(q.limit.clamp(1, MAX_RESULTS)),
        snippet_chars: Some(q.snippet_chars as usize),
        ..SearchQuery::default()
    };
    match yapstack_library::search(conn, &view, &query) {
        Ok(page) => Ok(LibraryResults {
            hits: page.items.into_iter().map(Into::into).collect(),
            all_words_first: query.every_word_first(),
        }),
        // Nothing to look for (only punctuation), or a folder that is gone.
        Err(Error::Invalid(_) | Error::NotFound(_)) => Ok(LibraryResults::default()),
        Err(e) => Err(e),
    }
}

/// The error is a string, as `db_select`'s is: the frontend retries both by it.
fn run(db: &DbService, q: LibrarySearch) -> Result<LibraryResults, String> {
    db.read(|conn| search(conn, q))
        .map_err(|e| e.to_string())?
        .map_err(|e| match e {
            Error::Sqlite(e) => e.to_string(),
            e => e.to_string(),
        })
}

/// Sessions and dictations that match any word of the query, best first.
#[tauri::command]
#[specta::specta]
pub async fn search_library(
    service: State<'_, DbServiceState>,
    search: LibrarySearch,
) -> Result<LibraryResults, String> {
    let db = service.inner().clone();
    tokio::task::spawn_blocking(move || run(&db, search))
        .await
        .map_err(|e| e.to_string())?
        .inspect_err(|e| tracing::warn!("search failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> (tempfile::TempDir, DbService) {
        let dir = tempfile::tempdir().unwrap();
        let db = DbService::open(&dir.path().join("yapstack.db")).unwrap();
        for sql in [
            "INSERT INTO sessions (id, title, is_pinned) VALUES \
             ('plan', 'Café plan', 0), ('both', 'Monday', 1), ('some', 'Tuesday', 0)",
            "INSERT INTO segments (id, session_id, source, speaker_id, text, \
             audio_offset_seconds, chunk_duration_seconds, hidden) VALUES \
             ('1', 'both', 'System', 2, 'the café budget is agreed', 0, 5, 0), \
             ('2', 'both', 'Mic', NULL, 'and the launch is in May', 5, 5, 0), \
             ('3', 'some', 'Mic', NULL, 'one more budget', 0, 5, 0), \
             ('4', 'some', 'Mic', NULL, 'a secret launch', 5, 5, 1)",
            "INSERT INTO folders (id, name, parent_id) VALUES ('f', 'Work', NULL), ('g', 'Sub', 'f')",
            "INSERT INTO session_folders (session_id, folder_id) VALUES ('some', 'g')",
            "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, \
             output_action) VALUES ('d', 's', 'Mail', 'um the budget', 'The budget.', 'paste')",
        ] {
            db.execute(sql, &[]).unwrap();
        }
        (dir, db)
    }

    fn ask(query: &str) -> LibrarySearch {
        LibrarySearch {
            query: query.into(),
            kinds: Vec::new(),
            folder_id: None,
            pinned: None,
            session_ids: None,
            limit: 10,
            snippet_chars: 100,
        }
    }

    fn found(db: &DbService, q: LibrarySearch) -> Vec<(String, bool)> {
        run(db, q)
            .unwrap()
            .hits
            .into_iter()
            .map(|h| (h.dictation_id.or(h.session_id).unwrap(), h.all_words))
            .collect()
    }

    #[test]
    fn a_session_with_every_word_comes_before_one_with_some() {
        let (_dir, db) = library();
        let hits = found(&db, ask("budget launch"));
        assert_eq!(hits[0], ("both".into(), true));
        assert!(hits.contains(&("some".into(), false)), "hidden: {hits:?}");
        assert!(hits.contains(&("d".into(), false)), "pasted: {hits:?}");
    }

    #[test]
    fn only_a_short_query_puts_all_words_first() {
        let (_dir, db) = library();
        let first = |query: &str| run(&db, ask(query)).unwrap().all_words_first;
        assert!(first("may budget"));
        assert!(first("when was the budget agreed"), "two that count");
        assert!(!first("budget agreed launch may travel"));
    }

    #[test]
    fn filters_narrow_the_sessions() {
        let (_dir, db) = library();
        let only = |q: LibrarySearch| -> Vec<String> {
            found(&db, q).into_iter().map(|(id, _)| id).collect()
        };
        let q = ask("budget");
        let pinned = |p| LibrarySearch {
            pinned: Some(p),
            ..q.clone()
        };
        assert_eq!(only(pinned(true)), ["both"]);
        assert_eq!(only(pinned(false)), ["some"]);
        let folder = |id: &str| LibrarySearch {
            folder_id: Some(id.into()),
            ..q.clone()
        };
        assert_eq!(only(folder("f")), ["some"]);
        assert!(only(folder("gone")).is_empty());
        let sessions = |ids: &[&str]| LibrarySearch {
            session_ids: Some(ids.iter().map(|s| s.to_string()).collect()),
            ..q.clone()
        };
        assert_eq!(only(sessions(&["some", "plan"])), ["some"]);
        assert!(only(sessions(&[])).is_empty());
        let kinds = LibrarySearch {
            kinds: vec![SearchKind::Dictation],
            ..q.clone()
        };
        assert_eq!(only(kinds), ["d"]);
    }

    #[test]
    fn snippets_mark_what_matched() {
        let (_dir, db) = library();
        let hits = run(
            &db,
            LibrarySearch {
                kinds: vec![SearchKind::Transcript],
                ..ask("cafe")
            },
        )
        .unwrap()
        .hits;
        let parts: Vec<(&str, bool)> = hits[0]
            .snippet
            .iter()
            .map(|p| (p.text.as_str(), p.matched))
            .collect();
        assert_eq!(
            parts,
            [
                ("the ", false),
                ("café", true),
                (" budget is agreed", false)
            ]
        );
        assert_eq!(
            (hits[0].source.as_deref(), hits[0].speaker_id),
            (Some("System"), Some(2))
        );
    }

    #[test]
    fn nothing_to_look_for_finds_nothing() {
        let (_dir, db) = library();
        assert!(run(&db, ask(" ?! \"")).unwrap().hits.is_empty());
    }
}
