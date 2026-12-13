//! Keyword search across transcripts, notes, session titles and dictations.
//!
//! A match is any word. Transcripts are ranked twice, by each session's best
//! passage and by the session as a whole, and the two rankings are merged by
//! reciprocal rank, so a session that keeps coming back to a topic is found even
//! when no one passage holds every word. Above that sits a fixed order
//! ([`Found::tier`]): a passage holding everything typed always comes first, and
//! for a short query so does a session with every word somewhere in it.
//!
//! Word rarity is counted over visible matches only, so what a view hides can't
//! move what it shows.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use yapstack_schema::search_index::{needs_renumber, BLOCK_SIZE};

use crate::excerpt::{self, Snippet, CLOSE, OPEN};
use crate::fts::{Query, Term};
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

/// BM25's usual constants, and the usual one for reciprocal rank fusion.
const K1: f64 = 1.2;
const B: f64 = 0.75;
const RRF_K: f64 = 60.0;
/// About how long one transcript segment lasts. It only scales word rarity.
const SECONDS_PER_SEGMENT: f64 = 5.0;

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

    /// Which of two equally good hits comes first.
    fn precedence(self) -> u8 {
        match self {
            HitKind::Title => 0,
            HitKind::Note => 1,
            HitKind::Transcript => 2,
            HitKind::Dictation => 3,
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

/// How a hit matched: every query word, or only some. A session matches by every
/// word when its transcript, notes and title hold them all between them.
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
    /// Limits the search to pinned (or unpinned) sessions.
    pub pinned: Option<bool>,
    /// Limits the search to these sessions.
    pub sessions: Option<Vec<String>>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
    /// About how long a snippet to cut, in characters. Defaults to 240.
    pub snippet_chars: Option<usize>,
}

impl SearchQuery {
    /// Whether every session with all the words comes before any without. Only
    /// for a short query: a longer one's results are one list, best first.
    pub fn every_word_first(&self) -> bool {
        Query::parse(&self.query).is_some_and(|q| q.every_unit_first())
    }

    /// Whether only some sessions are searched, which leaves dictations out:
    /// they aren't filed.
    fn limits_sessions(&self) -> bool {
        self.folder.is_some() || self.pinned.is_some() || self.sessions.is_some()
    }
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
    /// Further passages in the same session with as many of the words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more_in_session: Option<u32>,
    /// Byte ranges of the matched words in `snippet`.
    #[serde(skip)]
    pub marks: Vec<Range<usize>>,
    /// What `speaker` is worked out from, for a caller with its own names.
    #[serde(skip)]
    pub source: Option<String>,
    #[serde(skip)]
    pub speaker_id: Option<i64>,
}

impl Library {
    pub fn search(&self, view: &View, q: &SearchQuery) -> Result<Page<SearchHit>> {
        search(&self.open()?, view, q)
    }
}

/// Searches through the caller's connection, which must not be in a
/// transaction. Nothing is written.
pub fn search(conn: &Connection, view: &View, q: &SearchQuery) -> Result<Page<SearchHit>> {
    let limit = page_size(q.limit, DEFAULT_PAGE, MAX_PAGE)?;
    let offset: usize = match &q.cursor {
        Some(c) => c.parse().map_err(|_| bad_cursor())?,
        None => 0,
    };
    let query = Query::parse(&q.query)
        .ok_or_else(|| Error::Invalid("the query has no searchable words".into()))?;
    if let Some(hidden) = q.kinds.iter().find(|k| !k.visible(view)) {
        return Err(Error::Invalid(format!(
            "This connection can't see {}.",
            hidden.plural()
        )));
    }
    let kinds: Vec<HitKind> = HitKind::ALL
        .into_iter()
        .filter(|k| k.visible(view) && (q.kinds.is_empty() || q.kinds.contains(k)))
        .filter(|k| !q.limits_sessions() || *k != HitKind::Dictation)
        .collect();

    // One snapshot for every statement below.
    let tx = conn.unchecked_transaction()?;
    let scope = Scope::load(&tx, view)?;
    let ctx = Ctx {
        conn: &tx,
        scope: &scope,
        window: q.window.as_ref(),
        sessions: Sessions::load(&tx, &scope, q)?,
        query,
        snippet_chars: q.snippet_chars.unwrap_or(SNIPPET_CHARS),
    };
    let mut items = Vec::new();
    for found in ctx
        .ranked(&kinds)?
        .iter()
        .skip(offset)
        .take(limit as usize + 1)
    {
        items.extend(ctx.hit(found)?);
    }
    let next = offset + limit as usize;
    Ok(Page::from_overfetch(items, limit, |_| next.to_string()))
}

/// The sessions a search may look in. Everything filed under a session is
/// checked against this list, so it is the one place they are filtered.
struct Sessions {
    seconds: Vec<f64>,
    by_id: HashMap<String, usize>,
    by_block: HashMap<i64, usize>,
}

impl Sessions {
    fn load(conn: &Connection, scope: &Scope, q: &SearchQuery) -> Result<Self> {
        let mut sql = Sql::new(
            "SELECT s.id, b.block, COALESCE(s.duration_seconds, 0) FROM sessions s \
             LEFT JOIN segments_fts_blocks b ON b.session_id = s.id WHERE 1",
        );
        session_filters(&mut sql, scope, "s", q.window.as_ref(), q.folder.as_deref())?;
        if let Some(pinned) = q.pinned {
            sql.bind(" AND (s.is_pinned = 1) = ?", pinned);
        }
        if let Some(ids) = &q.sessions {
            sql.bind(
                " AND s.id IN (SELECT value FROM json_each(?))",
                serde_json::Value::from(ids.clone()).to_string(),
            );
        }
        let rows: Vec<(String, Option<i64>, f64)> =
            sql.rows(conn, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let mut out = Sessions {
            seconds: Vec::with_capacity(rows.len()),
            by_id: HashMap::with_capacity(rows.len()),
            by_block: HashMap::with_capacity(rows.len()),
        };
        for (i, (id, block, seconds)) in rows.into_iter().enumerate() {
            out.seconds.push(seconds);
            out.by_id.insert(id, i);
            out.by_block.extend(block.map(|b| (b, i)));
        }
        Ok(out)
    }

    /// Each session's length as a multiple of the average one. A session with no
    /// duration yet counts as average.
    fn relative_lengths(&self) -> Vec<f64> {
        let timed = self.seconds.iter().filter(|s| **s > 0.0).count().max(1);
        let average = self.seconds.iter().sum::<f64>() / timed as f64;
        self.seconds
            .iter()
            .map(|s| if *s > 0.0 { s / average } else { 1.0 })
            .collect()
    }
}

/// One thing to show: a session's best passage, a note, a title or a dictation.
#[derive(Debug)]
struct Found {
    kind: HitKind,
    /// Its row in the kind's FTS table.
    row: i64,
    session: Option<usize>,
    /// The units it has, as bits.
    units: u32,
    /// Whether it holds everything typed, common words included.
    everything: bool,
    /// Whether it has an uncommon word or a phrase of the query.
    uncommon: bool,
    more: u32,
}

/// What a session has of the query, in any of the kinds searched.
#[derive(Clone, Copy, Default)]
struct Has {
    units: u32,
    uncommon: bool,
}

impl Has {
    fn add(&mut self, units: u32, uncommon: bool) {
        self.units |= units;
        self.uncommon |= uncommon;
    }
}

impl Found {
    /// The order nothing else overrides, best first. `of_session` is every unit
    /// found anywhere in the hit's session.
    fn tier(&self, q: &Query, of_session: u32) -> u8 {
        let all = q.all_units();
        if self.units == all {
            u8::from(!self.everything)
        } else if of_session == all && q.every_unit_first() {
            2
        } else if of_session & q.phrases == q.phrases {
            3
        } else {
            4
        }
    }
}

/// One term in one row of an FTS table.
struct Match {
    /// Index into [`Sessions`], or `usize::MAX` for a dictation.
    session: usize,
    row: i64,
    term: usize,
    /// How strongly the row matches this term, up to 1.
    weight: f64,
}

struct Ctx<'a> {
    conn: &'a Connection,
    scope: &'a Scope<'a>,
    window: Option<&'a Window>,
    sessions: Sessions,
    query: Query,
    snippet_chars: usize,
}

/// BM25's inverse document frequency, kept above zero.
fn rarity(total: f64, with: usize) -> f64 {
    let with = with as f64;
    (1.0 + (total.max(with) - with + 0.5) / (with + 0.5)).ln()
}

impl Ctx<'_> {
    /// Every hit, best first.
    fn ranked(&self, kinds: &[HitKind]) -> Result<Vec<(Found, Matched)>> {
        let mut by_kind = Vec::new();
        let mut of_session = vec![Has::default(); self.sessions.seconds.len()];
        for kind in kinds {
            by_kind.push(match kind {
                HitKind::Transcript => self.transcripts(&mut of_session)?,
                _ => self.documents(*kind, &mut of_session)?,
            });
        }
        // Nearly every session has "the", so beside an uncommon word it is no match
        // by itself.
        let needs_uncommon = self.query.terms.iter().any(Term::uncommon);
        let mut ranked = Vec::new();
        for found in by_kind {
            // Scores of different kinds aren't comparable, so within a tier the
            // kinds take turns by rank.
            let mut position = [0usize; 5];
            for f in found {
                let Has { units, uncommon } = f.session.map_or(
                    Has {
                        units: f.units,
                        uncommon: f.uncommon,
                    },
                    |s| of_session[s],
                );
                if needs_uncommon && !uncommon {
                    continue;
                }
                let tier = f.tier(&self.query, units);
                let turn = &mut position[usize::from(tier)];
                *turn += 1;
                let matched = if units == self.query.all_units() {
                    Matched::AllWords
                } else {
                    Matched::AnyWord
                };
                ranked.push((tier, *turn, f, matched));
            }
        }
        ranked.sort_by_key(|(tier, turn, f, _)| (*tier, *turn, f.kind.precedence()));
        Ok(ranked.into_iter().map(|(_, _, f, m)| (f, m)).collect())
    }

    /// Each session's best passage, in the merged order.
    fn transcripts(&self, of_session: &mut [Has]) -> Result<Vec<Found>> {
        let terms = &self.query.terms;
        let unmoved = self.unmoved()?;
        let mut matches: Vec<(usize, i64, usize)> = Vec::new();
        let mut segments_with = vec![0usize; terms.len()];
        for (t, term) in terms.iter().enumerate() {
            let before = matches.len();
            self.passages(&term.expr, &unmoved, |session, row| {
                matches.push((session, row, t))
            })?;
            segments_with[t] = matches.len() - before;
        }
        if matches.is_empty() {
            return Ok(Vec::new());
        }
        let mut everything = HashSet::new();
        self.passages(&self.query.everything, &unmoved, |_, row| {
            everything.insert(row);
        })?;
        matches.sort_unstable();

        let mut sessions_with = vec![0usize; terms.len()];
        let mut last = vec![usize::MAX; terms.len()];
        for (session, _, t) in &matches {
            if last[*t] != *session {
                last[*t] = *session;
                sessions_with[*t] += 1;
            }
        }
        let segments = self.sessions.seconds.iter().sum::<f64>() / SECONDS_PER_SEGMENT;
        let sessions = self.sessions.seconds.len() as f64;
        let in_passage: Vec<f64> = segments_with.iter().map(|n| rarity(segments, *n)).collect();
        let in_session: Vec<f64> = sessions_with.iter().map(|n| rarity(sessions, *n)).collect();
        let lengths = self.sessions.relative_lengths();

        // (best passage's score, whole session's score, hit)
        let mut scored: Vec<(f64, f64, Found)> = Vec::new();
        for of_one in matches.chunk_by(|a, b| a.0 == b.0) {
            let session = of_one[0].0;
            let mut counts = vec![0usize; terms.len()];
            // Passages by how many units they have.
            let mut with_units = [0u32; 33];
            let mut best: Option<((bool, bool, f64), i64, u32)> = None;
            for passage in of_one.chunk_by(|a, b| a.1 == b.1) {
                let row = passage[0].1;
                let (mut units, mut score, mut uncommon) = (0u32, 0.0, false);
                for (_, _, t) in passage {
                    counts[*t] += 1;
                    score += in_passage[*t];
                    units |= terms[*t].unit.map_or(0, |u| 1 << u);
                    uncommon |= terms[*t].uncommon();
                }
                let everything = everything.contains(&row);
                if everything {
                    uncommon = true;
                    units = self.query.all_units();
                }
                let rank = (everything, units == self.query.all_units(), score);
                of_session[session].add(units, uncommon);
                with_units[units.count_ones() as usize] += 1;
                if best.as_ref().is_none_or(|(b, _, _)| rank > *b) {
                    best = Some((rank, row, units));
                }
            }
            let ((everything, _, score), row, units) = best.expect("chunks aren't empty");
            let norm = K1 * (1.0 - B + B * lengths[session]);
            let whole = counts
                .iter()
                .zip(&in_session)
                .map(|(n, idf)| *n as f64 * idf * (K1 + 1.0) / (*n as f64 + norm))
                .sum();
            let found = Found {
                kind: HitKind::Transcript,
                row,
                session: Some(session),
                units,
                everything,
                uncommon: of_session[session].uncommon,
                more: with_units[units.count_ones() as usize] - 1,
            };
            scored.push((score, whole, found));
        }

        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut merged: Vec<(f64, f64, f64, Found)> = scored
            .into_iter()
            .enumerate()
            .map(|(rank, (p, w, f))| (p, w, 1.0 / (RRF_K + 1.0 + rank as f64), f))
            .collect();
        merged.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.total_cmp(&a.1)));
        for (rank, m) in merged.iter_mut().enumerate() {
            m.2 += 1.0 / (RRF_K + 1.0 + rank as f64);
        }
        merged.sort_by(|a, b| b.2.total_cmp(&a.2));
        Ok(merged.into_iter().map(|m| m.3).collect())
    }

    /// Calls `each` with the session and FTS row of every visible segment that
    /// matches `expr`.
    fn passages(
        &self,
        expr: &str,
        unmoved: &HashMap<i64, usize>,
        mut each: impl FnMut(usize, i64),
    ) -> Result<()> {
        let from = if unmoved.is_empty() { BLOCK_SIZE } else { 0 };
        let mut stmt = self.conn.prepare_cached(
            "SELECT rowid FROM segments_fts WHERE segments_fts MATCH ?1 AND rowid >= ?2",
        )?;
        let mut rows = stmt.query((expr, from))?;
        let mut last = (0, None);
        while let Some(r) = rows.next()? {
            let row: i64 = r.get(0)?;
            let block = row / BLOCK_SIZE;
            let session = if block == 0 {
                unmoved.get(&row).copied()
            } else {
                if block != last.0 {
                    last = (block, self.sessions.by_block.get(&block).copied());
                }
                last.1
            };
            if let Some(session) = session {
                each(session, row);
            }
        }
        Ok(())
    }

    /// The session of every visible match among the rows from before v33, which
    /// don't name their session and include hidden segments. Empty once
    /// `renumber_step` has moved them all.
    fn unmoved(&self) -> Result<HashMap<i64, usize>> {
        if !needs_renumber(self.conn)? {
            return Ok(HashMap::new());
        }
        let rows: Vec<(i64, String)> = Sql::new(
            "SELECT segments_fts.rowid, seg.session_id FROM segments_fts \
             JOIN segments seg ON seg.id = segments_fts.segment_id \
             WHERE segments_fts MATCH ?",
        )
        .with(self.query.any())
        .bind(" AND segments_fts.rowid < ?", BLOCK_SIZE)
        .push(" AND seg.deleted_at IS NULL AND seg.hidden = 0")
        .rows(self.conn, |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows
            .into_iter()
            .filter_map(|(row, id)| Some((row, *self.sessions.by_id.get(&id)?)))
            .collect())
    }

    /// Notes, titles or dictations, each matched as a whole.
    fn documents(&self, kind: HitKind, of_session: &mut [Has]) -> Result<Vec<Found>> {
        let terms = &self.query.terms;
        let mut matches: Vec<Match> = Vec::new();
        let mut documents_with = vec![0usize; terms.len()];
        for (t, term) in terms.iter().enumerate() {
            let before = matches.len();
            self.document_matches(kind, term, t, &mut matches)?;
            let of_term = &mut matches[before..];
            documents_with[t] = of_term.len();
            let best = of_term.iter().map(|m| m.weight).fold(0.0, f64::max);
            of_term
                .iter_mut()
                .for_each(|m| m.weight /= best.max(f64::MIN_POSITIVE));
        }
        if matches.is_empty() {
            return Ok(Vec::new());
        }
        // Also matches markup, so a note with a word that could be some isn't
        // taken at its word.
        let trusted = kind != HitKind::Note || !terms.iter().any(|t| may_be_markup(&t.word));
        let everything: HashSet<i64> = self
            .documents_sql(kind, &self.query.everything, false)
            .rows(self.conn, |r| r.get(0))?
            .into_iter()
            .collect();
        matches.sort_by_key(|m| (m.row, m.term));
        let total = self.sessions.seconds.len().max(matches.len()) as f64;
        let mut found: Vec<(f64, Found)> = matches
            .chunk_by(|a, b| a.row == b.row)
            .map(|of_one| {
                let (mut units, mut score, mut uncommon) = (0u32, 0.0, false);
                for m in of_one {
                    uncommon |= terms[m.term].uncommon();
                    units |= terms[m.term].unit.map_or(0, |u| 1 << u);
                    score += m.weight * rarity(total, documents_with[m.term]);
                }
                let row = of_one[0].row;
                let everything = everything.contains(&row);
                if everything && trusted {
                    uncommon = true;
                    units = self.query.all_units();
                }
                let session = Some(of_one[0].session).filter(|s| *s != usize::MAX);
                if let Some(s) = session {
                    of_session[s].add(units, uncommon);
                }
                let f = Found {
                    kind,
                    row,
                    session,
                    units,
                    everything,
                    uncommon,
                    more: 0,
                };
                (score, f)
            })
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        Ok(found.into_iter().map(|(_, f)| f).collect())
    }

    fn document_matches(
        &self,
        kind: HitKind,
        term: &Term,
        t: usize,
        out: &mut Vec<Match>,
    ) -> Result<()> {
        // Note HTML is indexed as it is stored, markup included.
        let check_markup = kind == HitKind::Note && may_be_markup(&term.word);
        let rows = self
            .documents_sql(kind, &term.expr, check_markup)
            .rows(self.conn, |r| {
                let session = match kind {
                    HitKind::Dictation => Some(usize::MAX),
                    _ => self.sessions.by_id.get(r.get_ref(1)?.as_str()?).copied(),
                };
                let in_text = match r.get_ref(3)?.as_str_or_null()? {
                    Some(html) => excerpt::unmark_tags(html).contains(OPEN),
                    None => true,
                };
                let (row, rank): (i64, f64) = (r.get(0)?, r.get(2)?);
                Ok(session.filter(|_| in_text).map(|session| Match {
                    session,
                    row,
                    term: t,
                    // FTS5's rank is negative, better matches further below zero.
                    weight: -rank,
                }))
            })?;
        out.extend(rows.into_iter().flatten());
        Ok(())
    }

    /// `(rowid, session id, rank, marked note HTML or NULL)` per matching row.
    fn documents_sql(&self, kind: HitKind, expr: &str, with_html: bool) -> Sql {
        match kind {
            HitKind::Note if with_html => Sql::new(&format!(
                "SELECT rowid, session_id, rank, highlight(notes_fts, 2, '{OPEN}', '{CLOSE}') \
                 FROM notes_fts WHERE notes_fts MATCH ?"
            ))
            .with(expr.to_owned()),
            HitKind::Note => Sql::new(
                "SELECT rowid, session_id, rank, NULL FROM notes_fts WHERE notes_fts MATCH ?",
            )
            .with(expr.to_owned()),
            HitKind::Title => Sql::new(
                "SELECT rowid, session_id, rank, NULL FROM sessions_fts WHERE sessions_fts MATCH ?",
            )
            .with(expr.to_owned()),
            HitKind::Dictation => {
                let mut sql = Sql::new(
                    "SELECT dictations_fts.rowid, NULL, dictations_fts.rank, NULL FROM dictations_fts \
                     JOIN dictation_history d ON d.id = dictations_fts.dictation_id",
                );
                sql.bind(" WHERE dictations_fts MATCH ?", self.dictation_expr(expr));
                self.scope.dictation_visible(&mut sql, "d");
                if let Some(w) = self.window {
                    sql.bind(" AND d.created_at >= ?", w.db_start())
                        .bind(" AND d.created_at < ?", w.db_end());
                }
                sql
            }
            HitKind::Transcript => unreachable!("transcripts are matched by passage"),
        }
    }

    /// Raw text is indexed too; a view without it matches the output only.
    fn dictation_expr(&self, expr: &str) -> String {
        if self.scope.view.raw_dictation_text {
            expr.to_owned()
        } else {
            format!("output_text : ({expr})")
        }
    }

    /// The hit to show for `found`, with its snippet.
    fn hit(&self, (found, matched): &(Found, Matched)) -> Result<Option<SearchHit>> {
        let marked =
            |table: &str, col: u8| format!("highlight({table}, {col}, '{OPEN}', '{CLOSE}')");
        let any = self.query.any();
        let sql = match found.kind {
            HitKind::Transcript => format!(
                "SELECT s.id, s.title, s.created_at, {}, seg.id, seg.audio_offset_seconds, \
                 seg.source, seg.speaker_id FROM segments_fts \
                 JOIN segments seg ON seg.id = segments_fts.segment_id \
                 JOIN sessions s ON s.id = seg.session_id \
                 WHERE segments_fts MATCH ?1 AND segments_fts.rowid = ?2",
                marked("segments_fts", 2)
            ),
            HitKind::Note => format!(
                "SELECT s.id, s.title, s.created_at, {} FROM notes_fts \
                 JOIN sessions s ON s.id = notes_fts.session_id \
                 WHERE notes_fts MATCH ?1 AND notes_fts.rowid = ?2",
                marked("notes_fts", 2)
            ),
            HitKind::Title => format!(
                "SELECT s.id, s.title, s.created_at, {} FROM sessions_fts \
                 JOIN sessions s ON s.id = sessions_fts.session_id \
                 WHERE sessions_fts MATCH ?1 AND sessions_fts.rowid = ?2",
                marked("sessions_fts", 1)
            ),
            HitKind::Dictation => format!(
                "SELECT d.session_id, NULL, d.created_at, {}, {}, d.id, d.slot_name \
                 FROM dictations_fts JOIN dictation_history d ON d.id = dictations_fts.dictation_id \
                 WHERE dictations_fts MATCH ?1 AND dictations_fts.rowid = ?2",
                marked("dictations_fts", 1),
                marked("dictations_fts", 2)
            ),
        };
        let expr = match found.kind {
            HitKind::Dictation => self.dictation_expr(&any),
            _ => any,
        };
        let hit = self
            .conn
            .prepare_cached(&sql)?
            .query_row((expr, found.row), |r| {
                let text: String = r.get(3)?;
                let mut hit = SearchHit {
                    kind: found.kind,
                    session_id: r.get(0)?,
                    title: r.get(1)?,
                    dictation_id: None,
                    slot: None,
                    segment_id: None,
                    at: None,
                    speaker: None,
                    source: None,
                    speaker_id: None,
                    when: local_time(&r.get::<_, String>(2)?),
                    snippet: String::new(),
                    matched: *matched,
                    more_in_session: (found.more > 0).then_some(found.more),
                    marks: Vec::new(),
                };
                let text = match found.kind {
                    HitKind::Transcript => {
                        hit.segment_id = Some(r.get(4)?);
                        hit.at = Some(format_offset(r.get(5)?));
                        let source: String = r.get(6)?;
                        hit.speaker_id = r.get(7)?;
                        hit.speaker = Some(speaker_label(&source, hit.speaker_id));
                        hit.source = Some(source);
                        text
                    }
                    HitKind::Note => note_to_markdown(&excerpt::unmark_tags(&text)),
                    HitKind::Title => text,
                    HitKind::Dictation => {
                        hit.dictation_id = Some(r.get(5)?);
                        hit.slot = Some(r.get(6)?);
                        let heard: String = r.get(4)?;
                        if !text.contains(OPEN) && heard.contains(OPEN) {
                            heard
                        } else {
                            text
                        }
                    }
                };
                let Snippet { text, marks } = excerpt::around(&text, self.snippet_chars);
                (hit.snippet, hit.marks) = (text, marks);
                Ok(hit)
            })
            .optional()?;
        Ok(hit)
    }
}

/// Names in the editor's note markup that are also words.
const MARKUP: &[&str] = &[
    "blockquote",
    "br",
    "checkbox",
    "checked",
    "class",
    "code",
    "data",
    "div",
    "em",
    "false",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "highlight",
    "hr",
    "href",
    "http",
    "https",
    "id",
    "img",
    "input",
    "item",
    "label",
    "language",
    "li",
    "link",
    "list",
    "mark",
    "nofollow",
    "noopener",
    "noreferrer",
    "offset",
    "ol",
    "p",
    "pre",
    "ref",
    "rel",
    "segment",
    "span",
    "src",
    "strong",
    "style",
    "target",
    "task",
    "taskitem",
    "tasklist",
    "text",
    "timestamp",
    "true",
    "type",
    "ul",
];

/// Whether `word` could match a note's markup: a tag or attribute name, or part
/// of an id or number in one.
fn may_be_markup(word: &str) -> bool {
    word.chars().all(|c| c.is_ascii_hexdigit())
        || MARKUP
            .iter()
            .any(|m| m.starts_with(word) || (m.len() > 2 && word.starts_with(m)))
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

    fn ids(fx: &Fixture, view: &View, query: &str) -> Vec<String> {
        search(fx, view, query).into_iter().map(|h| h.1).collect()
    }

    fn hiding(folder: &str) -> View {
        View {
            hidden_folders: vec![folder.into()],
            ..View::default()
        }
    }

    /// A finished recording whose segments are `lines`, with ids `id-0`, `id-1`…
    fn meeting(fx: &Fixture, id: &str, lines: &[&str]) {
        fx.recorded(
            id,
            "Meeting",
            "2026-12-01 09:00:00",
            lines.len() as f64 * 5.0,
        );
        for (i, text) in lines.iter().enumerate() {
            fx.segment(id, &format!("{id}-{i}"), "Mic", None, i as f64 * 5.0, text);
        }
    }

    #[test]
    fn default_view_finds_each_kind_once_per_session_and_hides_what_it_must() {
        let fx = library();
        let view = hiding("personal");
        for moved in [true, false] {
            if !moved {
                fx.as_before_v33();
            }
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
            let sessions: Vec<_> = page
                .items
                .iter()
                .filter_map(|h| h.session_id.as_deref())
                .collect();
            assert!(!sessions.contains(&"private"), "leaked: {sessions:?}");
            // The pasted dictation is out of view. The noted one has "export"
            // only in its raw text, so it is a partial match.
            let dictations: Vec<_> = page
                .items
                .iter()
                .filter(|h| h.kind == HitKind::Dictation)
                .map(|h| (h.dictation_id.as_deref(), h.matched))
                .collect();
            assert_eq!(dictations, [(Some("noted"), Matched::AnyWord)]);
        }
    }

    #[test]
    fn words_spread_over_a_session_find_it_above_partial_matches() {
        let fx = Fixture::new();
        meeting(
            &fx,
            "spread",
            &["the pricing page", "nothing here", "ship it Friday"],
        );
        meeting(&fx, "partial", &["pricing pricing pricing"; 8]);
        meeting(&fx, "other", &["unrelated"]);
        let hits = search(&fx, &View::default(), "pricing friday");
        assert_eq!(hits.len(), 2);
        assert!(hits[0].1.starts_with("spread-"), "{hits:?}");
        assert_eq!(hits[0].2, Matched::AllWords);
        assert!(hits[1].1.starts_with("partial-"), "{hits:?}");
        assert_eq!(hits[1].2, Matched::AnyWord);
    }

    /// In a long meeting the words of a long question turn up by chance.
    #[test]
    fn for_a_longer_query_only_one_passage_with_every_word_comes_first() {
        let fx = Fixture::new();
        let mut chance = vec!["pricing"];
        chance.extend(["lunch was fine"; 60]);
        chance.extend(["friday", "more lunch", "launch", "ok", "supplier"]);
        meeting(&fx, "chance", &chance);
        meeting(
            &fx,
            "about",
            &["pricing for the friday launch", "launch pricing"],
        );
        meeting(
            &fx,
            "whole",
            &["hm", "supplier pricing at the friday launch"],
        );
        meeting(&fx, "other", &["nothing of the kind"]);
        let hits = search(&fx, &View::default(), "pricing friday launch supplier");
        let order: Vec<_> = hits
            .iter()
            .map(|h| (h.1.split('-').next().unwrap(), h.2))
            .collect();
        assert_eq!(
            order,
            [
                ("whole", Matched::AllWords),
                ("about", Matched::AnyWord),
                ("chance", Matched::AllWords)
            ]
        );
    }

    #[test]
    fn a_short_query_counts_words_that_are_usually_common() {
        let fx = Fixture::new();
        fx.recorded("launch", "May launch", "2026-12-01 09:00:00", 600.0);
        fx.segment("launch", "l1", "Mic", None, 0.0, "what the budget covers");
        meeting(
            &fx,
            "money",
            &["budget", "the budget again", "budget budget"],
        );
        let hits = search(&fx, &View::default(), "May budget");
        assert_eq!(
            hits.iter().map(|h| (h.1.as_str(), h.2)).collect::<Vec<_>>(),
            [
                ("launch", Matched::AllWords),
                ("l1", Matched::AllWords),
                (hits[2].1.as_str(), Matched::AnyWord)
            ]
        );
        assert!(hits[2].1.starts_with("money-"));
    }

    #[test]
    fn a_common_word_finds_nothing_beside_an_uncommon_one() {
        let fx = Fixture::new();
        for i in 0..8 {
            let id = format!("m{i}");
            meeting(&fx, &id, &["the plan", "over to the team"]);
            fx.note(&id, "<p>the <strong>plan</strong></p>");
        }
        fx.recorded("title", "The launch", "2026-12-01 09:00:00", 600.0);
        fx.dictation(
            "d1",
            "new-note",
            "2026-12-02 11:00:00",
            "the end",
            "the end",
        );
        meeting(&fx, "apart", &["a zebra", "the end"]);
        meeting(&fx, "word", &["zebra crossing"]);
        for moved in [true, false] {
            if !moved {
                fx.as_before_v33();
            }
            for query in ["the qwertyish", "\"qwer tyish\" the", "the strong"] {
                let hits = search(&fx, &View::default(), query);
                assert!(hits.is_empty(), "{query}: {hits:?}");
            }
            for query in ["the zebra", "the zebr", "the ze"] {
                let mut found = ids(&fx, &View::default(), query);
                found.sort();
                let all = ["apart-0", "word-0"];
                // "ze" isn't long enough to be looked up as a start by itself.
                let expected = if query == "the ze" {
                    &all[..0]
                } else {
                    &all[..]
                };
                assert_eq!(found, expected, "{query}");
            }
            // The words of a phrase still find partial matches.
            let found = ids(&fx, &View::default(), "\"zebra plan\" the");
            assert_eq!(found.len(), 18, "{found:?}");
            // Nothing but common words: as likely what was meant as anything.
            assert_eq!(ids(&fx, &View::default(), "the").len(), 19);
        }
        // Pages hold matches only, and end with them.
        let q = SearchQuery {
            query: "the zebra".into(),
            limit: Some(2),
            ..Default::default()
        };
        let page = fx.library().search(&View::default(), &q).unwrap();
        assert_eq!((page.items.len(), page.more), (2, false));
    }

    #[test]
    fn a_passage_with_every_word_beats_the_words_apart() {
        let fx = Fixture::new();
        meeting(
            &fx,
            "apart",
            &["john went home", "smith called", "john", "smith", "john"],
        );
        meeting(
            &fx,
            "together",
            &["hello", "ask John Smith about it", "bye", "ok", "ok"],
        );
        assert_eq!(ids(&fx, &View::default(), "john smith")[0], "together-1");
    }

    #[test]
    fn common_words_still_rank_the_passage_that_has_them() {
        let fx = Fixture::new();
        meeting(&fx, "smith", &["smith smith", "smith"]);
        meeting(&fx, "will", &["hello", "ask Will Smith"]);
        assert_eq!(ids(&fx, &View::default(), "will smith")[0], "will-1");
    }

    #[test]
    fn a_quoted_phrase_comes_first_and_its_words_after() {
        let fx = Fixture::new();
        meeting(
            &fx,
            "words",
            &["the format of the export", "export, then format"],
        );
        meeting(
            &fx,
            "phrase",
            &["filler", "filler", "our export format is JSON"],
        );
        let hits = search(&fx, &View::default(), "\"export format\"");
        assert_eq!(
            hits[0],
            (HitKind::Transcript, "phrase-2".into(), Matched::AllWords)
        );
        assert!(hits[1].1.starts_with("words-") && hits[1].2 == Matched::AnyWord);
        // The phrase without the other word still beats the loose words with it.
        meeting(&fx, "loose", &["export", "format", "quarterly"]);
        let first = &ids(&fx, &View::default(), "\"export format\" quarterly")[0];
        assert_eq!(first, "phrase-2");
    }

    #[test]
    fn title_note_and_transcript_count_together() {
        let fx = Fixture::new();
        fx.recorded("a", "Hiring", "2026-12-01 09:00:00", 60.0);
        fx.segment("a", "a1", "Mic", None, 0.0, "the budget is fixed");
        fx.recorded("b", "Standup", "2026-12-01 09:00:00", 60.0);
        fx.segment("b", "b1", "Mic", None, 0.0, "budget budget budget");
        let hits = search(&fx, &View::default(), "hiring budget");
        let order: Vec<_> = hits.iter().map(|h| (h.1.as_str(), h.2)).collect();
        assert_eq!(
            order,
            [
                ("a", Matched::AllWords),
                ("a1", Matched::AllWords),
                ("b1", Matched::AnyWord)
            ]
        );
    }

    #[test]
    fn the_last_word_and_the_longer_words_of_a_short_query_match_as_prefixes() {
        let fx = Fixture::new();
        meeting(&fx, "m", &["the expense form is due"]);
        meeting(&fx, "n", &["expert formulas"]);
        let all = |query: &str| {
            let hits = search(&fx, &View::default(), query);
            hits.into_iter()
                .filter(|h| h.2 == Matched::AllWords)
                .map(|h| h.1)
                .collect::<Vec<_>>()
        };
        assert_eq!(all("expens form"), ["m-0"]);
        assert_eq!(all("exp"), ["m-0", "n-0"]);
        assert!(all("exp form").is_empty(), "too short to guess from");
        // However short, what is being typed decides between whole matches.
        meeting(&fx, "o", &["john", "ask john franks", "john"]);
        meeting(&fx, "p", &["john", "ask john", "john"]);
        assert_eq!(ids(&fx, &View::default(), "john f")[0], "o-1");
        assert_eq!(ids(&fx, &View::default(), "expert zzz"), ["n-0"]);
    }

    #[test]
    fn german_compounds_and_endings_still_match() {
        let fx = Fixture::new();
        meeting(&fx, "both", &["hallo", "die Budgetplanung für den Kunden"]);
        meeting(&fx, "one", &["das Budget", "Budget", "mehr Budget"]);
        let hits = search(&fx, &View::default(), "budget kunde");
        assert_eq!(hits[0].1, "both-1");
        assert_eq!(hits[0].2, Matched::AllWords);
        assert_eq!(hits[1].2, Matched::AnyWord);
    }

    #[test]
    fn a_finished_word_outranks_longer_words_it_starts() {
        let fx = Fixture::new();
        meeting(&fx, "long", &["artwork for the party", "artisan", "artist"]);
        meeting(&fx, "word", &["hello", "modern art is fine", "bye"]);
        assert_eq!(ids(&fx, &View::default(), "art")[0], "word-1");
    }

    #[test]
    fn accents_unspaced_scripts_and_single_letters_match() {
        let fx = Fixture::new();
        meeting(&fx, "fr", &["Le café naïf de Zoë"]);
        meeting(&fx, "zh", &["会议记录 已经完成", "预算讨论"]);
        meeting(&fx, "ja", &["プロジェクトの予算、来週まで"]);
        for (query, hit) in [
            ("cafe", "fr-0"),
            ("CAFÉ zoe", "fr-0"),
            ("cafe\u{301}", "fr-0"),
            ("会议", "zh-0"),
            ("会议 已经", "zh-0"),
            ("プロジェクト", "ja-0"),
            ("来週", "ja-0"),
            ("z", "fr-0"),
        ] {
            assert_eq!(ids(&fx, &View::default(), query)[0], hit, "{query}");
        }
    }

    #[test]
    fn snippets_mark_the_words_that_matched() {
        let fx = Fixture::new();
        meeting(&fx, "m", &["We were exporting to the Café again"]);
        let q = SearchQuery {
            query: "cafe export".into(),
            ..Default::default()
        };
        let hit = &fx.library().search(&View::default(), &q).unwrap().items[0];
        assert_eq!(hit.snippet, "We were exporting to the Café again");
        let marked: Vec<_> = hit.marks.iter().map(|m| &hit.snippet[m.clone()]).collect();
        assert_eq!(marked, ["exporting", "Café"]);
    }

    #[test]
    fn note_markup_is_not_a_match() {
        let fx = library();
        // The note has a <strong> and a data-segment-id, but neither word.
        for query in ["strong", "data", "segment", "strong secret"] {
            let hits = search(&fx, &View::default(), query);
            assert!(
                hits.iter().all(|h| h.0 != HitKind::Note),
                "{query}: {hits:?}"
            );
        }
        fx.note_only("n", "Case", "2026-12-01 09:00:00");
        fx.note("n", "<p>A strong case</p>");
        let hits = search(&fx, &View::default(), "strong");
        assert_eq!(hits, [(HitKind::Note, "n".into(), Matched::AllWords)]);
    }

    /// What a person hid must not show in a result, a count, or the order.
    #[test]
    fn hidden_text_never_shows_counts_or_ranks() {
        let fx = Fixture::new();
        meeting(&fx, "a", &["budget talk", "the roadmap", "lunch", "lunch"]);
        meeting(&fx, "b", &["budget", "budget again", "lunch", "lunch"]);
        meeting(&fx, "c", &["lunch", "roadmap roadmap", "roadmap", "lunch"]);
        fx.folder("hr", "HR", None);
        fx.folder("pay", "Pay", Some("hr"));
        let view = hiding("hr");
        let queries = [
            "budget roadmap",
            "budget",
            "roadmap lunch",
            "salary",
            "\"pay rise\"",
        ];
        let all = |fx: &Fixture| -> Vec<String> {
            queries
                .iter()
                .map(|query| {
                    let q = SearchQuery {
                        query: query.to_string(),
                        ..Default::default()
                    };
                    serde_json::to_string(&fx.library().search(&view, &q).unwrap()).unwrap()
                })
                .collect()
        };
        let before = all(&fx);

        // The same words in hidden and deleted segments, and in a hidden subfolder.
        for (i, state) in ["hidden = 1", "deleted_at = datetime('now')"]
            .iter()
            .enumerate()
        {
            for s in ["a", "c"] {
                let id = format!("{s}-x{i}");
                fx.segment(s, &id, "Mic", None, 50.0, "budget roadmap salary pay rise");
                fx.exec(&format!("UPDATE segments SET {state} WHERE id = '{id}'"));
            }
        }
        for n in 0..30 {
            let id = format!("h{n}");
            meeting(&fx, &id, &["budget salary pay rise", "budget"]);
            fx.note(&id, "<p>salary budget</p>");
            fx.file(&id, "pay");
        }
        assert_eq!(all(&fx), before);
        fx.as_before_v33();
        assert_eq!(all(&fx), before, "before the rows are renumbered");
    }

    #[test]
    fn results_are_complete_while_old_rows_are_being_renumbered() {
        let fx = Fixture::new();
        crate::fixture::seed_large(&fx, 40, 100);
        let find = |query: &str| {
            let session = |id: &String| id.split('-').next().unwrap().to_owned();
            let mut found: Vec<String> = ids(&fx, &View::default(), query)
                .iter()
                .map(session)
                .collect();
            found.sort();
            found
        };
        let queries = ["export format", "budget quarter", "segment 7"];
        let before: Vec<_> = queries.iter().map(|q| find(q)).collect();
        fx.as_before_v33();
        loop {
            let now: Vec<_> = queries.iter().map(|q| find(q)).collect();
            assert_eq!(now, before);
            if !yapstack_schema::search_index::renumber_step(fx.conn(), 60).unwrap() {
                break;
            }
        }
        let now: Vec<_> = queries.iter().map(|q| find(q)).collect();
        assert_eq!(now, before);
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
        assert!(ids(&fx, &View::default(), "ship").is_empty());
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
        let view = hiding("personal");
        let scope = Scope::load(&conn, &view).unwrap();
        let window = Window::when("last week", &chrono::Utc::now()).unwrap();
        let ctx = Ctx {
            conn: &conn,
            scope: &scope,
            window: Some(&window),
            sessions: Sessions::load(
                &conn,
                &scope,
                &SearchQuery {
                    window: Some(window.clone()),
                    ..Default::default()
                },
            )
            .unwrap(),
            snippet_chars: SNIPPET_CHARS,
            query: Query::parse("export").unwrap(),
        };
        for kind in [HitKind::Note, HitKind::Title, HitKind::Dictation] {
            let plan = ctx.documents_sql(kind, "\"export\"*", false).plan(&conn);
            assert_no_full_scan(&plan);
        }
    }
}
