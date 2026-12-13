//! Full-text search across transcripts, notes, session titles and
//! dictations, through the FTS5 tables the migrations maintain.

use std::collections::HashSet;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::excerpt;
use crate::fts;
use crate::markdown::note_to_markdown;
use crate::sessions::session_filters;
use crate::speakers::speaker_label;
use crate::sql::Sql;
use crate::time::{format_offset, local_time, Window};
use crate::view::{Scope, View};
use crate::{bad_cursor, page_size, Error, Library, Page, Result};

const DEFAULT_PAGE: u32 = 20;
const MAX_PAGE: u32 = 100;
const SNIPPET_CHARS: usize = 240;
/// An all-words search with fewer hits than this widens to any word.
const WIDEN_BELOW: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HitKind {
    #[serde(alias = "transcripts")]
    Transcript,
    #[serde(alias = "notes")]
    Note,
    #[serde(alias = "titles")]
    Title,
    #[serde(alias = "dictations")]
    Dictation,
}

impl HitKind {
    const ALL: [HitKind; 4] = [
        HitKind::Transcript,
        HitKind::Note,
        HitKind::Title,
        HitKind::Dictation,
    ];

    fn visible(self, view: &View) -> bool {
        match self {
            HitKind::Transcript => view.transcripts,
            HitKind::Note => view.notes,
            HitKind::Title => view.sessions_visible(),
            HitKind::Dictation => view.dictations,
        }
    }

    fn plural(self) -> &'static str {
        match self {
            HitKind::Transcript => "transcripts",
            HitKind::Note => "notes",
            HitKind::Title => "titles",
            HitKind::Dictation => "dictations",
        }
    }
}

/// How a hit matched: every query word, or (after widening) at least one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Matched {
    #[serde(rename = "all words")]
    AllWords,
    #[serde(rename = "any word")]
    AnyWord,
}

#[derive(Clone, Debug, Default)]
pub struct SearchQuery {
    pub query: String,
    /// Empty means every kind this view can see.
    pub kinds: Vec<HitKind>,
    pub window: Option<Window>,
    /// Limits the search to sessions in this folder; dictations aren't filed.
    pub folder: Option<String>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SearchHit {
    pub kind: HitKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dictation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment_id: Option<String>,
    /// Offset into the recording, for transcript hits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    /// When the session started or the dictation was made, local time.
    pub when: String,
    pub snippet: String,
    pub matched: Matched,
    /// Further transcript hits in the same session, not listed separately.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more_in_session: Option<u32>,
    #[serde(skip)]
    score: f64,
}

impl SearchHit {
    fn key(&self) -> (HitKind, Option<String>, Option<String>) {
        (
            self.kind,
            self.session_id.clone(),
            self.dictation_id.clone(),
        )
    }
}

impl Library {
    pub fn search(&self, view: &View, q: &SearchQuery) -> Result<Page<SearchHit>> {
        let limit = page_size(q.limit, DEFAULT_PAGE, MAX_PAGE)?;
        let offset: usize = match &q.cursor {
            Some(c) => c.parse().map_err(|_| bad_cursor())?,
            None => 0,
        };
        let words = fts::words(&q.query);
        let all = fts::all_words(&q.query)
            .ok_or_else(|| Error::Invalid("the query has no searchable words".into()))?;
        let requested: Vec<HitKind> = if q.kinds.is_empty() {
            HitKind::ALL
                .into_iter()
                .filter(|k| k.visible(view))
                .collect()
        } else {
            if let Some(hidden) = q.kinds.iter().find(|k| !k.visible(view)) {
                return Err(Error::Invalid(format!(
                    "This connection can't see {}.",
                    hidden.plural()
                )));
            }
            q.kinds.clone()
        };
        let kinds: Vec<HitKind> = requested
            .into_iter()
            .filter(|k| q.folder.is_none() || *k != HitKind::Dictation)
            .collect();

        let conn = self.open()?;
        let scope = Scope::load(&conn, view)?;
        let ctx = Ctx {
            conn: &conn,
            scope: &scope,
            q,
            words: &words,
            want: (offset + limit as usize + 1).max(WIDEN_BELOW),
        };
        let mut hits = ctx.fetch(&kinds, &all, Matched::AllWords)?;
        if words.len() > 1 && hits.len() < WIDEN_BELOW {
            let any = fts::any_word(&q.query).expect("has words");
            let seen: HashSet<_> = hits.iter().map(SearchHit::key).collect();
            let wider = ctx.fetch(&kinds, &any, Matched::AnyWord)?;
            hits.extend(wider.into_iter().filter(|h| !seen.contains(&h.key())));
        }
        let rest: Vec<SearchHit> = hits.into_iter().skip(offset).collect();
        let next = offset + limit as usize;
        Ok(Page::from_overfetch(rest, limit, |_| next.to_string()))
    }
}

struct Ctx<'a> {
    conn: &'a Connection,
    scope: &'a Scope<'a>,
    q: &'a SearchQuery,
    words: &'a [String],
    want: usize,
}

impl Ctx<'_> {
    /// The best `want` hits across `kinds`, best first.
    fn fetch(&self, kinds: &[HitKind], expr: &str, matched: Matched) -> Result<Vec<SearchHit>> {
        let mut hits = Vec::new();
        for kind in kinds {
            let sql = self.sql(*kind, expr)?;
            hits.extend(sql.rows(self.conn, |r| self.hit(*kind, matched, r))?);
        }
        hits.sort_by(|a, b| a.score.total_cmp(&b.score));
        hits.truncate(self.want);
        Ok(hits)
    }

    fn sql(&self, kind: HitKind, expr: &str) -> Result<Sql> {
        let (window, folder) = (self.q.window.as_ref(), self.q.folder.as_deref());
        let mut sql = match kind {
            HitKind::Transcript => {
                let mut sql = Sql::new(
                    "SELECT id, session_id, text, audio_offset_seconds, source, speaker_id, title, created_at, score, n FROM (\
                     SELECT *, ROW_NUMBER() OVER (PARTITION BY session_id ORDER BY score) AS rn, \
                     COUNT(*) OVER (PARTITION BY session_id) AS n FROM (\
                     SELECT seg.id, seg.session_id, seg.text, seg.audio_offset_seconds, seg.source, seg.speaker_id, \
                     s.title, s.created_at, bm25(segments_fts) AS score \
                     FROM segments_fts JOIN segments seg ON seg.id = segments_fts.segment_id \
                     JOIN sessions s ON s.id = seg.session_id",
                );
                sql.bind(" WHERE segments_fts MATCH ?", expr.to_owned())
                    .push(" AND seg.deleted_at IS NULL AND seg.hidden = 0");
                session_filters(&mut sql, self.scope, "s", window, folder)?;
                sql.push(")) WHERE rn = 1 ORDER BY score");
                sql
            }
            HitKind::Note => {
                let mut sql = Sql::new(
                    "SELECT n.session_id, n.content, s.title, s.created_at, bm25(notes_fts) AS score \
                     FROM notes_fts JOIN notes n ON n.id = notes_fts.note_id \
                     JOIN sessions s ON s.id = n.session_id",
                );
                sql.bind(" WHERE notes_fts MATCH ?", expr.to_owned());
                session_filters(&mut sql, self.scope, "s", window, folder)?;
                sql.push(" ORDER BY score");
                sql
            }
            HitKind::Title => {
                let mut sql = Sql::new(
                    "SELECT s.id, s.title, s.created_at, bm25(sessions_fts) AS score \
                     FROM sessions_fts JOIN sessions s ON s.id = sessions_fts.session_id",
                );
                sql.bind(" WHERE sessions_fts MATCH ?", expr.to_owned());
                session_filters(&mut sql, self.scope, "s", window, folder)?;
                sql.push(" ORDER BY score");
                sql
            }
            HitKind::Dictation => {
                // Raw text is indexed too; a view without it matches the output only.
                let expr = if self.scope.view.raw_dictation_text {
                    expr.to_owned()
                } else {
                    format!("output_text : ({expr})")
                };
                let mut sql = Sql::new(
                    "SELECT d.id, d.slot_name, d.output_text, d.input_text, d.created_at, d.session_id, \
                     bm25(dictations_fts) AS score \
                     FROM dictations_fts JOIN dictation_history d ON d.id = dictations_fts.dictation_id",
                );
                sql.bind(" WHERE dictations_fts MATCH ?", expr);
                self.scope.dictation_visible(&mut sql, "d");
                if let Some(w) = window {
                    sql.bind(" AND d.created_at >= ?", w.db_start())
                        .bind(" AND d.created_at < ?", w.db_end());
                }
                sql.push(" ORDER BY score");
                sql
            }
        };
        sql.bind(" LIMIT ?", self.want as i64);
        Ok(sql)
    }

    fn hit(
        &self,
        kind: HitKind,
        matched: Matched,
        r: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<SearchHit> {
        let mut hit = SearchHit {
            kind,
            session_id: None,
            title: None,
            dictation_id: None,
            slot: None,
            segment_id: None,
            at: None,
            speaker: None,
            when: String::new(),
            snippet: String::new(),
            matched,
            more_in_session: None,
            score: 0.0,
        };
        match kind {
            HitKind::Transcript => {
                let text: String = r.get(2)?;
                let n: u32 = r.get(9)?;
                hit.segment_id = Some(r.get(0)?);
                hit.session_id = Some(r.get(1)?);
                hit.snippet = excerpt::around(&text, self.words, SNIPPET_CHARS);
                hit.at = Some(format_offset(r.get(3)?));
                hit.speaker = Some(speaker_label(&r.get::<_, String>(4)?, r.get(5)?));
                hit.title = Some(r.get(6)?);
                hit.when = local_time(&r.get::<_, String>(7)?);
                hit.score = r.get(8)?;
                hit.more_in_session = (n > 1).then_some(n - 1);
            }
            HitKind::Note => {
                let html: String = r.get(1)?;
                hit.session_id = Some(r.get(0)?);
                hit.snippet = excerpt::around(&note_to_markdown(&html), self.words, SNIPPET_CHARS);
                hit.title = Some(r.get(2)?);
                hit.when = local_time(&r.get::<_, String>(3)?);
                hit.score = r.get(4)?;
            }
            HitKind::Title => {
                let title: String = r.get(1)?;
                hit.session_id = Some(r.get(0)?);
                hit.snippet = title.clone();
                hit.title = Some(title);
                hit.when = local_time(&r.get::<_, String>(2)?);
                hit.score = r.get(3)?;
            }
            HitKind::Dictation => {
                let output: String = r.get(2)?;
                let heard: String = r.get(3)?;
                let in_output = excerpt::mentions(&output, self.words);
                let text = if in_output || !self.scope.view.raw_dictation_text {
                    &output
                } else {
                    &heard
                };
                hit.dictation_id = Some(r.get(0)?);
                hit.slot = Some(r.get(1)?);
                hit.snippet = excerpt::around(text, self.words, SNIPPET_CHARS);
                hit.when = local_time(&r.get::<_, String>(4)?);
                hit.session_id = r.get(5)?;
                hit.score = r.get(6)?;
            }
        }
        Ok(hit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;
    use crate::sql::assert_no_full_scan;

    fn library() -> Fixture {
        let fx = Fixture::new();
        fx.recorded("design", "Design review", "2026-12-02 09:00:00", 3600.0);
        fx.segment(
            "design",
            "s1",
            "Mic",
            None,
            65.0,
            "We settle the export format today.",
        );
        fx.segment(
            "design",
            "s2",
            "System",
            Some(1),
            90.0,
            "The export format is JSON.",
        );
        fx.segment("design", "s3", "System", None, 120.0, "Export is fine.");
        fx.segment("design", "gone", "Mic", None, 130.0, "export format secret");
        fx.exec("UPDATE segments SET hidden = 1 WHERE id = 'gone'");
        fx.note("design", r#"<p>Decided the <strong>export</strong> format <span data-segment-ref="" data-segment-id="s2">1:30</span></p>"#);
        fx.recorded(
            "standup",
            "Standup about format",
            "2026-12-01 09:00:00",
            600.0,
        );
        fx.folder("personal", "Personal", None);
        fx.recorded("private", "Export taxes", "2026-12-01 12:00:00", 600.0);
        fx.segment(
            "private",
            "p1",
            "Mic",
            None,
            0.0,
            "export format for the tax forms",
        );
        fx.file("private", "personal");
        fx.dictation(
            "pasted",
            "paste",
            "2026-12-02 10:00:00",
            "Export format is JSON, ship it",
            "um export format json ship it",
        );
        fx.dictation(
            "noted",
            "new-note",
            "2026-12-02 11:00:00",
            "Remember the format review",
            "remember the export format review",
        );
        fx.note_only("reminder", "Reminder", "2026-12-02 11:00:00");
        fx.exec("UPDATE dictation_history SET session_id = 'reminder' WHERE id = 'noted'");
        fx
    }

    fn search(fx: &Fixture, view: &View, query: &str) -> Vec<(HitKind, String, Matched)> {
        let q = SearchQuery {
            query: query.into(),
            ..Default::default()
        };
        fx.library()
            .search(view, &q)
            .unwrap()
            .items
            .into_iter()
            .map(|h| {
                let id = h.segment_id.or(h.dictation_id).or(h.session_id).unwrap();
                (h.kind, id, h.matched)
            })
            .collect()
    }

    #[test]
    fn default_view_finds_each_kind_once_per_session_and_hides_what_it_must() {
        let fx = library();
        let view = View {
            hidden_folders: vec!["personal".into()],
            ..View::default()
        };
        let q = SearchQuery {
            query: "export format".into(),
            ..Default::default()
        };
        let page = fx.library().search(&view, &q).unwrap();
        let transcript: Vec<_> = page
            .items
            .iter()
            .filter(|h| h.kind == HitKind::Transcript)
            .collect();
        assert_eq!(transcript.len(), 1, "one transcript hit per session");
        let t = transcript[0];
        assert_eq!(t.session_id.as_deref(), Some("design"));
        assert!(matches!(t.segment_id.as_deref(), Some("s1" | "s2")));
        assert_eq!(
            t.more_in_session,
            Some(1),
            "s3 lacks 'format'; the hidden segment never counts"
        );
        assert!(page
            .items
            .iter()
            .any(|h| h.kind == HitKind::Note && h.snippet.contains("[seg:s2]")));
        let ids: Vec<_> = page
            .items
            .iter()
            .filter_map(|h| h.session_id.as_deref())
            .collect();
        assert!(!ids.contains(&"private"), "hidden folder leaked: {ids:?}");
        // The pasted dictation is out of view. The noted one has "export" only
        // in its raw text, so it comes back only from the any-word widening.
        let dictations: Vec<_> = page
            .items
            .iter()
            .filter(|h| h.kind == HitKind::Dictation)
            .map(|h| (h.dictation_id.as_deref(), h.matched))
            .collect();
        assert_eq!(dictations, [(Some("noted"), Matched::AnyWord)]);
    }

    #[test]
    fn widening_to_any_word_is_labelled() {
        let fx = library();
        let hits = search(&fx, &View::default(), "format standup");
        assert_eq!(
            hits[0],
            (HitKind::Title, "standup".into(), Matched::AllWords)
        );
        assert!(hits[1..].iter().all(|h| h.2 == Matched::AnyWord));
        assert!(hits.iter().any(|h| h.1 == "noted"), "{hits:?}");
    }

    #[test]
    fn raw_dictation_text_is_searched_only_when_the_view_allows_it() {
        let fx = library();
        let q = |view: &View| search(&fx, view, "remember export");
        assert!(q(&View::default())
            .iter()
            .all(|h| h.1 != "noted" || h.2 == Matched::AnyWord));
        let raw = View {
            raw_dictation_text: true,
            ..View::default()
        };
        assert!(q(&raw).contains(&(HitKind::Dictation, "noted".into(), Matched::AllWords)));
        let sent = View {
            dictations_sent_elsewhere: true,
            ..View::default()
        };
        assert!(search(&fx, &sent, "ship").contains(&(
            HitKind::Dictation,
            "pasted".into(),
            Matched::AllWords
        )));
    }

    #[test]
    fn hidden_kinds_are_refused_by_name() {
        let fx = library();
        let view = View {
            dictations: false,
            ..View::default()
        };
        let q = SearchQuery {
            query: "export".into(),
            kinds: vec![HitKind::Dictation],
            ..Default::default()
        };
        assert!(
            matches!(fx.library().search(&view, &q), Err(Error::Invalid(m)) if m.contains("dictations"))
        );
        let q = SearchQuery {
            query: " -- ".into(),
            ..Default::default()
        };
        assert!(matches!(
            fx.library().search(&view, &q),
            Err(Error::Invalid(_))
        ));
    }

    #[test]
    fn transcript_hits_carry_offset_and_speaker() {
        let fx = library();
        let q = SearchQuery {
            query: "JSON".into(),
            kinds: vec![HitKind::Transcript],
            ..Default::default()
        };
        let hit = &fx.library().search(&View::default(), &q).unwrap().items[0];
        assert_eq!(hit.segment_id.as_deref(), Some("s2"));
        assert_eq!(hit.at.as_deref(), Some("1:30"));
        assert_eq!(hit.speaker.as_deref(), Some("Speaker 2"));
    }

    #[test]
    fn offset_cursor_pages_through_hits() {
        let fx = Fixture::new();
        for i in 0..9 {
            fx.recorded(
                &format!("s{i}"),
                &format!("Budget {i}"),
                "2026-12-01 09:00:00",
                60.0,
            );
        }
        let lib = fx.library();
        let mut seen = Vec::new();
        let mut cursor = None;
        loop {
            let q = SearchQuery {
                query: "budget".into(),
                limit: Some(4),
                cursor,
                ..Default::default()
            };
            let page = lib.search(&View::default(), &q).unwrap();
            seen.extend(page.items.into_iter().map(|h| h.session_id.unwrap()));
            if !page.more {
                break;
            }
            cursor = page.next_cursor;
        }
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), 9);
    }

    #[test]
    fn search_reads_through_fts() {
        let fx = library();
        let conn = fx.library().open().unwrap();
        let view = View {
            hidden_folders: vec!["personal".into()],
            ..View::default()
        };
        let scope = Scope::load(&conn, &view).unwrap();
        let window = Window::when("last week", &chrono::Utc::now()).unwrap();
        let q = SearchQuery {
            query: "x".into(),
            window: Some(window),
            ..Default::default()
        };
        let words = fts::words("export");
        let ctx = Ctx {
            conn: &conn,
            scope: &scope,
            q: &q,
            words: &words,
            want: 20,
        };
        for kind in HitKind::ALL {
            let plan = ctx.sql(kind, "\"export\"*").unwrap().plan(&conn);
            assert_no_full_scan(&plan);
            assert!(
                plan.iter().any(|l| l.contains("VIRTUAL TABLE INDEX")),
                "{kind:?}: {plan:#?}"
            );
        }
    }
}
