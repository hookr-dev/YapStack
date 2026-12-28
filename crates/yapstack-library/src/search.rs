//! Keyword search across transcripts, notes, session titles and dictations.
//!
//! A match is any word. Every result is scored on one scale, whatever its kind:
//! how rare the query's words in that passage are, plus how much its whole session
//! (transcript, notes and title together) is about them for its length. So a
//! session that keeps coming back to a topic is found even when no one passage
//! holds every word, and no kind has a place kept for it. Above that sits a fixed
//! order ([`Found::tier`]): a passage holding everything typed always comes first,
//! and for a short query so does a session with every word somewhere in it.
//!
//! Word rarity is counted over visible matches only, so what a view hides can't
//! move what it shows.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use yapstack_schema::search_index::{needs_renumber, BLOCK_SIZE};
use yapstack_schema::VISIBLE_SEGMENT;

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

/// BM25's usual constants.
const K1: f64 = 1.2;
const B: f64 = 0.75;
/// About how long one transcript segment lasts. It only scales word rarity.
const SECONDS_PER_SEGMENT: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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
    /// When each began, as a Julian day.
    created: Vec<f64>,
    by_id: HashMap<String, usize>,
    by_block: HashMap<i64, usize>,
}

impl Sessions {
    fn load(conn: &Connection, scope: &Scope, q: &SearchQuery) -> Result<Self> {
        let mut sql = Sql::new(
            "SELECT s.id, b.block, COALESCE(s.duration_seconds, 0), \
             COALESCE(julianday(s.created_at), 0) FROM sessions s \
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
        let rows: Vec<(String, Option<i64>, f64, f64)> =
            sql.rows(conn, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        let mut out = Sessions {
            seconds: Vec::with_capacity(rows.len()),
            created: Vec::with_capacity(rows.len()),
            by_id: HashMap::with_capacity(rows.len()),
            by_block: HashMap::with_capacity(rows.len()),
        };
        for (i, (id, block, seconds, created)) in rows.into_iter().enumerate() {
            out.seconds.push(seconds);
            out.created.push(created);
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
    /// The units it has, as bits.
    units: u32,
    /// Whether it holds everything typed, common words included.
    everything: bool,
    more: u32,
    /// When its session began or the dictation was made, as a Julian day.
    created: f64,
    /// How rare the words it has are, added up, plus the same for its whole session
    /// by BM25: there more mentions count for more, and a long session needs more.
    score: f64,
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

/// What a matching row belongs to.
enum Owner {
    /// Index into [`Sessions`].
    Session(usize),
    Dictation {
        created: f64,
    },
}

/// One term in one row of an FTS table.
struct Match {
    /// Index into [`Sessions`], or past its end for a dictation, which is ranked as
    /// a session of its own.
    session: usize,
    kind: HitKind,
    row: i64,
    term: usize,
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
        let terms = &self.query.terms;
        let unmoved = if kinds.contains(&HitKind::Transcript) {
            self.unmoved()?
        } else {
            HashMap::new()
        };
        let mut matches: Vec<Match> = Vec::new();
        let mut passages_with = vec![0usize; terms.len()];
        let mut everything: HashSet<(HitKind, i64)> = HashSet::new();
        // Dictations are numbered on from the sessions.
        let mut dictations: HashMap<i64, usize> = HashMap::new();
        let mut created = self.sessions.created.clone();
        for kind in kinds.iter().copied() {
            let found_before = matches.len();
            for (term, t) in terms.iter().enumerate() {
                let before = matches.len();
                // Note HTML is indexed as it is stored, markup included.
                let check_markup = kind == HitKind::Note && may_be_markup(&t.word);
                self.rows_with(kind, &t.expr, check_markup, &unmoved, |owner, row| {
                    let session = match owner {
                        Owner::Session(s) => s,
                        Owner::Dictation { created: at } => {
                            *dictations.entry(row).or_insert_with(|| {
                                created.push(at);
                                created.len() - 1
                            })
                        }
                    };
                    matches.push(Match {
                        session,
                        kind,
                        row,
                        term,
                    });
                })?;
                passages_with[term] += matches.len() - before;
            }
            if matches.len() > found_before {
                // Markup isn't checked here: below, a note that could match by its
                // tags isn't taken at its word.
                let all = &self.query.everything;
                self.rows_with(kind, all, false, &unmoved, |_, row| {
                    everything.insert((kind, row));
                })?;
            }
        }
        matches.sort_unstable_by_key(|m| (m.session, m.kind, m.row, m.term));

        let mut sessions_with = vec![0usize; terms.len()];
        let mut last = vec![usize::MAX; terms.len()];
        for m in &matches {
            if last[m.term] != m.session {
                last[m.term] = m.session;
                sessions_with[m.term] += 1;
            }
        }
        let sessions = created.len() as f64;
        let passages = self.sessions.seconds.iter().sum::<f64>() / SECONDS_PER_SEGMENT + sessions;
        let weights = |total: f64, with: &[usize]| -> Vec<f64> {
            let rarity = |t: usize| rarity(total, with[t]);
            (0..terms.len())
                .map(|t| match terms[t].unit {
                    // A finished word matches its prefix too. It counts once.
                    Some(_) if t > 0 && terms[t].unit == terms[t - 1].unit => {
                        rarity(t) - rarity(t - 1)
                    }
                    _ => rarity(t),
                })
                .collect()
        };
        let in_passage = weights(passages, &passages_with);
        let in_session = weights(sessions, &sessions_with);
        let lengths = self.sessions.relative_lengths();
        let all = self.query.all_units();
        // Notes are indexed with their markup, so one that has everything typed may
        // only have tags that look like it.
        let markup = terms.iter().any(|t| may_be_markup(&t.word));
        let needs_uncommon = terms.iter().any(Term::uncommon);

        let mut ranked: Vec<(u8, Found, Matched)> = Vec::new();
        for of_one in matches.chunk_by(|a, b| a.session == b.session) {
            let mut counts = vec![0usize; terms.len()];
            let mut session_units = 0u32;
            let mut uncommon = false;
            let mut bests: Vec<Found> = Vec::new();
            for of_kind in of_one.chunk_by(|a, b| a.kind == b.kind) {
                let kind = of_kind[0].kind;
                // Passages by how many units they have.
                let mut with_units = [0u32; 33];
                let mut best: Option<((bool, bool, f64), i64, u32)> = None;
                for passage in of_kind.chunk_by(|a, b| a.row == b.row) {
                    let row = passage[0].row;
                    let (mut units, mut score) = (0u32, 0.0);
                    for m in passage {
                        counts[m.term] += 1;
                        score += in_passage[m.term];
                        units |= terms[m.term].unit.map_or(0, |u| 1 << u);
                        uncommon |= terms[m.term].uncommon();
                    }
                    let everything = everything.contains(&(kind, row));
                    if everything && (kind != HitKind::Note || !markup) {
                        units = all;
                        uncommon = true;
                    }
                    session_units |= units;
                    with_units[units.count_ones() as usize] += 1;
                    let rank = (everything, units == all, score);
                    if best.as_ref().is_none_or(|(b, _, _)| rank > *b) {
                        best = Some((rank, row, units));
                    }
                }
                let ((everything, _, score), row, units) = best.expect("chunks aren't empty");
                bests.push(Found {
                    kind,
                    row,
                    units,
                    everything,
                    more: with_units[units.count_ones() as usize] - 1,
                    created: created[of_one[0].session],
                    score,
                });
            }
            // Nearly every session has "the", so beside an uncommon word it is no
            // match by itself.
            if needs_uncommon && !uncommon {
                continue;
            }
            let norm = K1 * (1.0 - B + B * lengths.get(of_one[0].session).unwrap_or(&1.0));
            let whole: f64 = counts
                .iter()
                .zip(&in_session)
                .map(|(n, weight)| *n as f64 * weight * (K1 + 1.0) / (*n as f64 + norm))
                .sum();
            let matched = if session_units == all {
                Matched::AllWords
            } else {
                Matched::AnyWord
            };
            for mut f in bests {
                f.score += whole;
                ranked.push((f.tier(&self.query, session_units), f, matched));
            }
        }
        ranked.sort_by(|(tier_a, a, _), (tier_b, b, _)| {
            tier_a
                .cmp(tier_b)
                .then(b.score.total_cmp(&a.score))
                // Short texts often tie. Newest first, then any order that stays put
                // from page to page.
                .then(b.created.total_cmp(&a.created))
                .then(a.kind.precedence().cmp(&b.kind.precedence()))
                .then(a.row.cmp(&b.row))
        });
        Ok(ranked.into_iter().map(|(_, f, m)| (f, m)).collect())
    }

    /// Calls `each` with the owner and FTS row of every visible row of `kind` that
    /// matches `expr`. `check_markup` leaves out notes that match only by their tags,
    /// which means marking up each one in full.
    fn rows_with(
        &self,
        kind: HitKind,
        expr: &str,
        check_markup: bool,
        unmoved: &HashMap<i64, usize>,
        mut each: impl FnMut(Owner, i64),
    ) -> Result<()> {
        if kind == HitKind::Transcript {
            return self.passages(expr, unmoved, |session, row| {
                each(Owner::Session(session), row)
            });
        }
        let rows = self
            .documents_sql(kind, expr, check_markup)
            .rows(self.conn, |r| {
                let row: i64 = r.get(0)?;
                if kind == HitKind::Dictation {
                    let created = r.get(3)?;
                    return Ok(Some((Owner::Dictation { created }, row)));
                }
                let in_text = match r.get_ref(2)?.as_str_or_null()? {
                    Some(html) => excerpt::unmark_tags(html).contains(OPEN),
                    None => true,
                };
                let session = self.sessions.by_id.get(r.get_ref(1)?.as_str()?);
                Ok(session
                    .filter(|_| in_text)
                    .map(|s| (Owner::Session(*s), row)))
            })?;
        for (owner, row) in rows.into_iter().flatten() {
            each(owner, row);
        }
        Ok(())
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
        .push(" AND ")
        .push(VISIBLE_SEGMENT)
        .rows(self.conn, |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows
            .into_iter()
            .filter_map(|(row, id)| Some((row, *self.sessions.by_id.get(&id)?)))
            .collect())
    }

    /// `(rowid, session id, marked note HTML or NULL)` per matching row, and when it
    /// was made for a dictation.
    fn documents_sql(&self, kind: HitKind, expr: &str, with_html: bool) -> Sql {
        match kind {
            HitKind::Note if with_html => Sql::new(&format!(
                "SELECT rowid, session_id, highlight(notes_fts, 2, '{OPEN}', '{CLOSE}') \
                 FROM notes_fts WHERE notes_fts MATCH ?"
            ))
            .with(expr.to_owned()),
            HitKind::Note => {
                Sql::new("SELECT rowid, session_id, NULL FROM notes_fts WHERE notes_fts MATCH ?")
                    .with(expr.to_owned())
            }
            HitKind::Title => Sql::new(
                "SELECT rowid, session_id, NULL FROM sessions_fts WHERE sessions_fts MATCH ?",
            )
            .with(expr.to_owned()),
            HitKind::Dictation => {
                let mut sql = Sql::new(
                    "SELECT dictations_fts.rowid, NULL, NULL, COALESCE(julianday(d.created_at), 0) \
                     FROM dictations_fts \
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
            limit: Some(MAX_PAGE),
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
            hits.iter().map(|h| h.2).collect::<Vec<_>>(),
            [Matched::AllWords, Matched::AllWords, Matched::AnyWord]
        );
        // The session's title and its transcript, in either order.
        assert!(hits[..2].iter().all(|h| h.1 == "launch" || h.1 == "l1"));
        assert!(hits[2].1.starts_with("money-"));
    }

    /// A library where each of `words` is said now and then.
    fn with_chatter(fx: &Fixture, words: &[&str]) {
        for i in 0..30 {
            let mut lines = vec!["we had lunch by the lake"; 60];
            lines[i] = words[i % words.len()];
            meeting(fx, &format!("chat{i}"), &lines);
        }
    }

    #[test]
    fn a_better_match_comes_before_a_weaker_one_of_any_kind() {
        let fx = Fixture::new();
        with_chatter(&fx, &["dna", "structure", "watson", "crick"]);
        let mut lecture = vec!["and then they went on"; 60];
        lecture[10] = "watson and crick worked it out";
        lecture[30] = "the structure of dna is a helix";
        meeting(&fx, "lecture", &lecture);
        fx.note_only("note", "Reading", "2026-12-01 09:00:00");
        fx.note("note", "<p>The structure of my essay</p>");
        fx.recorded("title", "DNA", "2026-12-01 09:00:00", 600.0);
        fx.dictation("d", "new-note", "2026-12-02 11:00:00", "Watson", "watson");
        let query = "dna structure watson crick";
        let first = |kind| {
            let hits = search(&fx, &View::default(), query);
            assert_eq!(hits[0].0, kind, "{:?}", &hits[..4]);
        };
        first(HitKind::Transcript);
        // The same four words in one short dictation, then in one note, beat them apart.
        let all = "Watson, Crick and the structure of DNA";
        fx.dictation("all", "new-note", "2026-12-02 11:00:00", all, all);
        first(HitKind::Dictation);
        fx.exec("DELETE FROM dictation_history WHERE id = 'all'");
        fx.note("lecture", "<p>Lunch</p>");
        fx.note_only("good", "Reading", "2026-12-01 09:00:00");
        fx.note("good", &format!("<p>{all}</p>"));
        first(HitKind::Note);
    }

    #[test]
    fn neither_shortness_nor_length_wins_by_itself() {
        let fx = Fixture::new();
        with_chatter(&fx, &["pricing", "supplier"]);
        fx.recorded("title", "Pricing", "2026-12-01 09:00:00", 600.0);
        fx.dictation(
            "d",
            "new-note",
            "2026-12-02 11:00:00",
            "Supplier",
            "supplier",
        );
        // Four hours in which every word turns up, far apart.
        let mut long = vec!["we had lunch by the lake"; 2880];
        for (at, word) in [
            (9, "pricing"),
            (900, "supplier"),
            (1800, "quarterly"),
            (2700, "review"),
        ] {
            long[at] = word;
        }
        meeting(&fx, "long", &long);
        let mut about = vec!["so anyway"; 120];
        about[40] = "supplier pricing for the quarterly numbers";
        about[41] = "the supplier sent new pricing";
        meeting(&fx, "about", &about);
        let hits = search(&fx, &View::default(), "quarterly supplier pricing review");
        assert_eq!(hits[0].1, "about-40", "{:?}", &hits[..4]);
        let place = |id: &str| hits.iter().position(|h| h.1.starts_with(id)).unwrap();
        assert!(place("long-") < place("title") && place("long-") < place("d"));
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
        // A word that could be markup doesn't put the note below other kinds.
        let mut talk = vec!["and then we had lunch"; 1500];
        talk[7] = "a strong one";
        meeting(&fx, "long", &talk);
        assert_eq!(ids(&fx, &View::default(), "strong"), ["n", "long-7"]);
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
        for (i, state) in [
            "hidden = 1",
            "deleted_at = datetime('now')",
            "auto_hidden_by = 'duplicate:x'",
        ]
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
    fn equal_matches_come_newest_first_whatever_order_they_arrived_in() {
        let fx = Fixture::new();
        let days = [("b", 3), ("e", 9), ("a", 1), ("d", 7), ("c", 5)];
        for (id, day) in days {
            let at = format!("2026-12-0{day} 09:00:00");
            let said = format!("the budget for {id}");
            fx.dictation(&format!("d-{id}"), "new-note", &at, &said, &said);
            fx.recorded(&format!("t-{id}"), "Budget", &at, 60.0);
            fx.recorded(&format!("s-{id}"), "Meeting", &at, 60.0);
            fx.segment(
                &format!("s-{id}"),
                &format!("g-{id}"),
                "Mic",
                None,
                0.0,
                &said,
            );
            fx.note_only(&format!("n-{id}"), "Jotting", &at);
            fx.note(&format!("n-{id}"), &format!("<p>{said}</p>"));
        }
        for kinds in HitKind::ALL.iter().map(|k| vec![*k]).chain([vec![]]) {
            let mut seen: Vec<SearchHit> = Vec::new();
            let mut cursor = None;
            loop {
                let q = SearchQuery {
                    query: "budget".into(),
                    kinds: kinds.clone(),
                    limit: Some(2),
                    cursor,
                    ..Default::default()
                };
                let page = fx.library().search(&View::default(), &q).unwrap();
                seen.extend(page.items);
                if !page.more {
                    break;
                }
                cursor = page.next_cursor;
            }
            let of_kinds = if kinds.is_empty() { 4 } else { 1 };
            assert_eq!(seen.len(), 5 * of_kinds, "{kinds:?}");
            let when: Vec<_> = seen.iter().map(|h| h.when.as_str()).collect();
            assert!(when.is_sorted_by(|a, b| a >= b), "{kinds:?}: {when:?}");
        }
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
