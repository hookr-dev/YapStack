//! Free text to the FTS5 `MATCH` expressions a search runs.
//!
//! Every word is one unit that a passage, or a whole session, has or lacks.
//! Quoted words are one unit, the exact phrase. Very common English words
//! ("the", "what") don't count as units in a query longer than [`SHORT`]: in a
//! short one, "May" or "IT" is as likely a name. There they rank results but
//! don't find any by themselves, unless the query has no other words.

/// FTS5 strings take any character but a double quote, so a word is safe once
/// it is split at these and quoted. Other characters stay, for the tokenizer to
/// treat as it did when it indexed the text.
fn separates(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || (c.is_ascii() && !c.is_ascii_alphanumeric())
        // General and CJK punctuation, and the fullwidth ASCII punctuation.
        || matches!(c, '\u{2000}'..='\u{206F}' | '\u{3000}'..='\u{3004}' | '\u{3008}'..='\u{3020}'
            | '\u{30FB}' | '\u{FF01}'..='\u{FF0F}' | '\u{FF1A}'..='\u{FF20}')
}

/// Scripts written without spaces. The tokenizer makes one token of a whole run,
/// so a word matches inside one only as its start.
fn unspaced(word: &str) -> bool {
    word.chars().any(|c| {
        matches!(c, '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}'
            | '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}')
    })
}

const COMMON: &[&str] = &[
    "a", "about", "all", "an", "and", "any", "are", "as", "at", "be", "been", "being", "by", "can",
    "could", "did", "do", "does", "for", "from", "had", "has", "have", "he", "her", "here", "his",
    "how", "i", "if", "in", "into", "is", "it", "its", "may", "me", "might", "more", "most",
    "must", "my", "no", "not", "of", "on", "or", "other", "our", "over", "s", "she", "should",
    "so", "some", "t", "than", "that", "the", "their", "them", "then", "there", "these", "they",
    "this", "those", "to", "under", "us", "was", "we", "were", "what", "when", "where", "which",
    "who", "whom", "whose", "why", "will", "with", "would", "you", "your",
];

/// How many words make a short query.
const SHORT: usize = 3;

/// A pasted paragraph is searched by this many distinct words.
const MAX_UNITS: usize = 32;

/// The word still being typed matches as a prefix from this length, so that a
/// first letter after a finished word doesn't match half the library.
const MIN_PREFIX: usize = 3;

/// In a short query every word does from this length: people shorten words, and
/// German and Finnish put endings and whole words after them. In a long one the
/// extra matches cost more time than they are worth.
const MIN_PREFIX_WITHIN: usize = 4;

/// One thing to look up, and what finding it counts towards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Term {
    pub expr: String,
    /// The unit this term stands for. `None` for a lone word of a quoted
    /// phrase, which ranks a partial match but isn't the phrase.
    pub unit: Option<usize>,
    /// The bare word, lowercase; empty for a phrase.
    pub word: String,
}

impl Term {
    /// Whether it is a phrase or a word outside [`COMMON`].
    pub fn uncommon(&self) -> bool {
        !common(&self.word)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Query {
    pub terms: Vec<Term>,
    pub units: usize,
    /// Bit per unit that is a quoted phrase.
    pub phrases: u32,
    /// Matches one passage holding everything typed, common words included. The
    /// last word is a prefix here however short it is.
    pub everything: String,
}

impl Query {
    /// `None` when the text has nothing to search for.
    pub fn parse(text: &str) -> Option<Query> {
        let text = text.replace(['“', '”', '„', '«', '»'], "\"");
        let parts: Vec<&str> = text.split('"').collect();
        // An odd number of quotes leaves the last one open: treat what follows
        // it as plain words, since the person may still be typing.
        let closed = (parts.len() - 1) / 2;

        let mut phrases: Vec<Vec<&str>> = Vec::new();
        // Each typed word with its pieces: "follow-up" is two.
        let mut typed: Vec<Vec<&str>> = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            let words = part
                .split_whitespace()
                .map(pieces)
                .filter(|p| !p.is_empty());
            if i % 2 == 1 && i / 2 < closed {
                let phrase: Vec<&str> = words.flatten().collect();
                if !phrase.is_empty() && !phrases.contains(&phrase) {
                    phrases.push(phrase);
                }
            } else {
                typed.extend(words);
            }
        }
        phrases.truncate(MAX_UNITS);
        typed.truncate(MAX_UNITS);
        if phrases.is_empty() && typed.is_empty() {
            return None;
        }

        let mut words: Vec<&str> = Vec::new();
        for w in typed.iter().flatten() {
            if !words.iter().any(|x| x.to_lowercase() == w.to_lowercase()) {
                words.push(w);
            }
        }
        let short = words.len() + phrases.iter().map(Vec::len).sum::<usize>() <= SHORT;

        let only_word = phrases.is_empty() && typed.len() == 1 && typed[0].len() == 1;
        let last = typed.last().and_then(|w| w.last()).copied();
        let is_prefix = |w: &str| {
            let is_last = last.is_some_and(|l| l.to_lowercase() == w.to_lowercase());
            unspaced(w)
                || (short && stem(w))
                || (is_last && (only_word || (w.chars().count() >= MIN_PREFIX && !common(w))))
        };

        let mut q = Query::default();
        let mut everything: Vec<String> = Vec::new();
        for phrase in &phrases {
            everything.push(quote(phrase));
            q.phrases |= 1 << q.units;
            q.push_unit(quote(phrase), phrase.len() == 1, phrase[0]);
        }
        for (i, word) in typed.iter().enumerate() {
            let star = i + 1 == typed.len()
                || unspaced(word[word.len() - 1])
                || (short && stem(word[word.len() - 1]));
            everything.push(format!("{}{}", quote(word), if star { "*" } else { "" }));
        }
        q.everything = everything.join(" ");

        if !short && (words.iter().any(|w| !common(w)) || !phrases.is_empty()) {
            words.retain(|w| !common(w));
        }
        words.truncate(MAX_UNITS - phrases.len());
        for w in words {
            let exact = quote(&[w]);
            if is_prefix(w) {
                // Both, so the finished word outranks longer ones it starts.
                q.push_unit(format!("{exact}*"), true, w);
                q.terms.push(Term {
                    expr: exact,
                    unit: Some(q.units - 1),
                    word: w.to_lowercase(),
                });
            } else {
                q.push_unit(exact, true, w);
            }
        }
        for w in phrases.iter().filter(|p| p.len() > 1).flatten() {
            let w = w.to_lowercase();
            if !common(&w) && !q.terms.iter().any(|t| t.word == w) {
                q.terms.push(Term {
                    expr: quote(&[&w]),
                    unit: None,
                    word: w,
                });
            }
        }
        Some(q)
    }

    fn push_unit(&mut self, expr: String, one_word: bool, word: &str) {
        self.terms.push(Term {
            expr,
            unit: Some(self.units),
            word: if one_word {
                word.to_lowercase()
            } else {
                String::new()
            },
        });
        self.units += 1;
    }

    /// Whether a session with every unit spread over it comes before better
    /// partial matches. A long meeting has all the words of a long question by
    /// chance, so there it says little.
    pub fn every_unit_first(&self) -> bool {
        self.units <= SHORT
    }

    /// The bits of a match that has every unit.
    pub fn all_units(&self) -> u32 {
        u32::MAX >> (32 - self.units.max(1))
    }

    /// Any term, to mark in a snippet.
    pub fn any(&self) -> String {
        let exprs: Vec<&str> = self.terms.iter().map(|t| t.expr.as_str()).collect();
        exprs.join(" OR ")
    }
}

fn pieces(word: &str) -> Vec<&str> {
    word.split(separates).filter(|p| !p.is_empty()).collect()
}

fn common(word: &str) -> bool {
    COMMON.binary_search(&word.to_lowercase().as_str()).is_ok()
}

/// Whether `word` of a short query also matches longer words it starts.
fn stem(word: &str) -> bool {
    word.chars().count() >= MIN_PREFIX_WITHIN && !common(word)
}

fn quote(words: &[&str]) -> String {
    format!("\"{}\"", words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exprs(text: &str) -> Vec<String> {
        let q = Query::parse(text).unwrap();
        q.terms.into_iter().map(|t| t.expr).collect()
    }

    fn everything(text: &str) -> String {
        Query::parse(text).unwrap().everything
    }

    #[test]
    fn common_words_are_sorted_for_the_lookup() {
        assert!(COMMON.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn a_prefix_is_searched_with_its_exact_form() {
        assert_eq!(
            exprs("csv format"),
            ["\"csv\"", "\"format\"*", "\"format\""]
        );
        assert_eq!(everything("csv format"), "\"csv\" \"format\"*");
        // From four letters, earlier words of a short query too.
        assert_eq!(
            exprs("expens for"),
            ["\"expens\"*", "\"expens\"", "\"for\""]
        );
        assert_eq!(everything("expens form"), "\"expens\"* \"form\"*");
        assert_eq!(
            everything("expens form for travel"),
            "\"expens\" \"form\" \"for\" \"travel\"*"
        );
        // A first letter after a finished word is not searched as a prefix,
        // nor is a common word: "the" starts a tenth of everything said.
        assert_eq!(exprs("csv f"), ["\"csv\"", "\"f\""]);
        assert_eq!(exprs("csv the"), ["\"csv\"", "\"the\""]);
        assert_eq!(exprs("f"), ["\"f\"*", "\"f\""]);
    }

    #[test]
    fn common_words_count_only_when_nothing_else_is_there() {
        assert_eq!(exprs("what was the budget"), ["\"budget\"*", "\"budget\""]);
        assert_eq!(
            everything("what was the budget"),
            "\"what\" \"was\" \"the\" \"budget\"*"
        );
        assert_eq!(exprs("to be"), ["\"to\"", "\"be\""]);
    }

    #[test]
    fn a_short_query_keeps_its_common_words() {
        for (text, units) in [
            ("May budget", 2),
            ("ask Will Smith", 3),
            ("the IT budget", 3),
            ("\"pay rise\" may", 2),
            ("may it be budget", 1),
            ("\"the pay rise\" may", 1),
        ] {
            assert_eq!(Query::parse(text).unwrap().units, units, "{text}");
        }
    }

    #[test]
    fn a_quoted_phrase_is_one_unit_and_its_words_only_rank() {
        let q = Query::parse("\"export format\" json").unwrap();
        assert_eq!((q.units, q.phrases), (2, 0b01));
        let units: Vec<_> = q.terms.iter().map(|t| (t.expr.as_str(), t.unit)).collect();
        assert_eq!(
            units,
            [
                ("\"export format\"", Some(0)),
                ("\"json\"*", Some(1)),
                ("\"json\"", Some(1)),
                ("\"export\"", None),
                ("\"format\"", None),
            ]
        );
        // Still open, so still plain words.
        assert_eq!(Query::parse("\"export form").unwrap().phrases, 0);
        assert_eq!(Query::parse("“export format”").unwrap().phrases, 1);
    }

    #[test]
    fn punctuation_splits_words_and_never_reaches_fts_as_syntax() {
        assert_eq!(everything("follow-up"), "\"follow up\"*");
        assert_eq!(
            exprs("title:roadmap OR x*"),
            ["\"title\"", "\"roadmap\"", "\"x\""]
        );
        for nothing in ["", "  ", "-- : * ()", "\"\"", "\"", "…", "、。"] {
            assert_eq!(Query::parse(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn unspaced_scripts_match_as_prefixes_in_every_position() {
        assert_eq!(everything("会议 預算"), "\"会议\"* \"預算\"*");
        assert_eq!(everything("会议、預算"), "\"会议 預算\"*");
        // A combining accent stays inside its word.
        assert_eq!(everything("cafe\u{301} bar"), "\"cafe\u{301}\"* \"bar\"*");
    }

    #[test]
    fn a_pasted_paragraph_is_bounded() {
        let long: Vec<String> = (0..200).map(|i| format!("word{i}")).collect();
        let q = Query::parse(&long.join(" ")).unwrap();
        assert_eq!(q.units, 32);
        assert_eq!(q.all_units(), u32::MAX);
    }
}
