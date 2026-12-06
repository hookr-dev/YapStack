//! Free text to a safe FTS5 `MATCH` expression. Each whitespace-separated
//! word loses the characters FTS5 treats as syntax and becomes a quoted
//! prefix term. The rule matches the app's in-app search (`toFts5Match` in
//! `apps/desktop/src/lib/db.ts`); `vectors/fts_match.json` is the contract
//! both sides test against.

const SYNTAX: &[char] = &['"', '(', ')', '*', '^', '+', '-', ':', ','];

/// The query's words, stripped of FTS5 syntax characters.
pub fn words(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|w| {
            w.chars()
                .filter(|c| !SYNTAX.contains(c))
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Every word must match. `None` when no searchable word survives.
pub fn all_words(query: &str) -> Option<String> {
    join(query, " ")
}

/// Any word may match.
pub fn any_word(query: &str) -> Option<String> {
    join(query, " OR ")
}

fn join(query: &str, sep: &str) -> Option<String> {
    let terms: Vec<String> = words(query).iter().map(|w| format!("\"{w}\"*")).collect();
    (!terms.is_empty()).then(|| terms.join(sep))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Case {
        query: String,
        #[serde(rename = "match")]
        expected: Option<String>,
    }

    #[test]
    fn matches_the_shared_vectors() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../vectors/fts_match.json")).unwrap();
        assert!(cases.len() >= 10);
        for case in cases {
            assert_eq!(
                all_words(&case.query),
                case.expected,
                "query {:?}",
                case.query
            );
        }
    }

    #[test]
    fn any_word_joins_with_or() {
        assert_eq!(
            any_word("export format").as_deref(),
            Some("\"export\"* OR \"format\"*")
        );
        assert_eq!(any_word(" -- "), None);
    }
}
