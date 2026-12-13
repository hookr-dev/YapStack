//! Bounded text: snippets around a match, and prefixes cut on a char boundary.

const ELLIPSIS: char = '…';

/// About `max` chars of `text` around the first word that starts with one of
/// `words` (case-insensitive), or its start when none does. Whitespace runs
/// collapse to one space.
pub(crate) fn around(text: &str, words: &[String], max: usize) -> String {
    let chars: Vec<char> = collapse(text).chars().collect();
    let hit = first_match(&chars, words).unwrap_or(0);
    if chars.len() <= max {
        return chars.into_iter().collect();
    }
    let start = hit.saturating_sub(max / 3).min(chars.len() - max);
    let end = start + max;
    let mut out = String::new();
    if start > 0 {
        out.push(ELLIPSIS);
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push(ELLIPSIS);
    }
    out
}

/// Whether a word in `text` starts with one of `words` (case-insensitive).
pub(crate) fn mentions(text: &str, words: &[String]) -> bool {
    first_match(&text.chars().collect::<Vec<_>>(), words).is_some()
}

/// The first `max` chars of `text` (whitespace collapsed), with an ellipsis
/// when cut.
pub(crate) fn head(text: &str, max: usize) -> String {
    around(text, &[], max)
}

/// The index of the first word in `chars` that starts with one of `words`.
fn first_match(chars: &[char], words: &[String]) -> Option<usize> {
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let needles: Vec<Vec<char>> = words
        .iter()
        .map(|w| w.to_lowercase().chars().collect())
        .collect();
    (0..lower.len())
        .filter(|&i| i == 0 || !lower[i - 1].is_alphanumeric())
        .find(|&i| needles.iter().any(|n| lower[i..].starts_with(n)))
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centers_on_the_first_matching_word() {
        let text = format!(
            "{} export format decided {}",
            "lead ".repeat(50),
            "tail ".repeat(50)
        );
        let s = around(&text, &["EXPORT".into()], 40);
        assert!(s.starts_with('…') && s.ends_with('…'), "{s}");
        assert!(s.contains("export format"), "{s}");
        assert_eq!(s.chars().count(), 42);
    }

    #[test]
    fn matches_word_starts_only() {
        let s = around("reexport then export here", &["export".into()], 10);
        assert_eq!(s, "…en export …");
    }

    #[test]
    fn short_text_comes_back_whole() {
        assert_eq!(around("  a   b ", &[], 10), "a b");
        assert_eq!(head("héllo wörld", 5), "héllo…");
    }

    #[test]
    fn mentions_checks_word_starts() {
        assert!(mentions("Ship the Export", &["export".into()]));
        assert!(!mentions("reexported", &["export".into()]));
    }
}
