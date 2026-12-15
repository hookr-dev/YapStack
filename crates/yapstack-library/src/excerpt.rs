//! Bounded text: snippets around the matched words, and prefixes cut on a char
//! boundary.

use std::ops::Range;

const ELLIPSIS: char = '…';

/// What FTS5's `highlight()` puts around each match.
pub(crate) const OPEN: char = '\u{2}';
pub(crate) const CLOSE: char = '\u{3}';

/// Plain text, with the byte ranges of the matches in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Snippet {
    pub text: String,
    pub marks: Vec<Range<usize>>,
}

/// About `max` chars of `marked` (text with [`OPEN`]/[`CLOSE`] around the
/// matches) where the matches are densest, or its start when there are none.
/// Whitespace runs collapse to one space.
pub(crate) fn around(marked: &str, max: usize) -> Snippet {
    let mut chars: Vec<char> = Vec::new();
    let mut marks: Vec<Range<usize>> = Vec::new();
    let mut open = None;
    for c in marked.trim().chars() {
        match c {
            OPEN => open = open.or(Some(chars.len())),
            CLOSE => marks.extend(open.take().map(|from| from..chars.len())),
            c if c.is_whitespace() => {
                if chars.last().is_some_and(|l| *l != ' ') {
                    chars.push(' ');
                }
            }
            c => chars.push(c),
        }
    }
    let lead = max / 3;
    let best = (0..marks.len()).max_by_key(|&i| {
        let end = marks[i].start + max - lead;
        let within = marks[i..].iter().take_while(|m| m.end <= end).count();
        (within, std::cmp::Reverse(i))
    });
    let (start, end) = if chars.len() <= max {
        (0, chars.len())
    } else {
        let hit = best.map_or(0, |i| marks[i].start);
        let start = hit.saturating_sub(lead).min(chars.len() - max);
        (start, start + max)
    };

    let mut out = Snippet::default();
    if start > 0 {
        out.text.push(ELLIPSIS);
    }
    // Byte offset of each kept char, and of the end.
    let mut at = Vec::with_capacity(end - start + 1);
    for c in &chars[start..end] {
        at.push(out.text.len());
        out.text.push(*c);
    }
    at.push(out.text.len());
    if end < chars.len() {
        out.text.push(ELLIPSIS);
    }
    out.marks = marks
        .into_iter()
        .filter(|m| m.start < end && m.end > start)
        .map(|m| at[m.start.max(start) - start]..at[m.end.min(end) - start])
        .collect();
    out
}

/// `html` without the markers `highlight()` put inside its tags, where a tag or
/// attribute name matched rather than the text.
pub(crate) fn unmark_tags(html: &str) -> String {
    let mut in_tag = false;
    html.chars()
        .filter(|c| {
            match c {
                '<' => in_tag = true,
                '>' => in_tag = false,
                _ => {}
            }
            !(in_tag && matches!(*c, OPEN | CLOSE))
        })
        .collect()
}

/// The first `max` chars of `text` (whitespace collapsed), with an ellipsis
/// when cut.
pub(crate) fn head(text: &str, max: usize) -> String {
    around(text, max).text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(s: &Snippet) -> Vec<&str> {
        s.marks.iter().map(|m| &s.text[m.clone()]).collect()
    }

    #[test]
    fn centers_on_the_densest_matches() {
        let text = format!(
            "{} \u{2}export\u{3} {} \u{2}export\u{3} \u{2}format\u{3} decided {}",
            "lead ".repeat(50),
            "gap ".repeat(50),
            "tail ".repeat(50)
        );
        let s = around(&text, 40);
        assert!(s.text.starts_with('…') && s.text.ends_with('…'), "{s:?}");
        assert_eq!(marked(&s), ["export", "format"]);
        assert_eq!(s.text.chars().count(), 42);
    }

    #[test]
    fn short_text_comes_back_whole() {
        assert_eq!(head("  a   b ", 10), "a b");
        assert_eq!(head("héllo wörld", 5), "héllo…");
        assert_eq!(marked(&around("  Le \u{2}café\u{3}", 20)), ["café"]);
    }

    #[test]
    fn markers_inside_tags_go() {
        assert_eq!(
            unmark_tags("<\u{2}strong\u{3}>a \u{2}strong\u{3} case</\u{2}strong\u{3}>"),
            "<strong>a \u{2}strong\u{3} case</strong>"
        );
    }
}
