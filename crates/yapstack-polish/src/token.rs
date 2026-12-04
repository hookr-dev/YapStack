use std::borrow::Cow;

/// One piece of the text. Every stage reads and writes this stream, so a
/// stage can only rewrite what it can see by type: a `Protected` span has no
/// rewritable shape and always renders byte-identical.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    Space(&'a str),
    Word(Cow<'a, str>),
    Punct(&'a str),
    /// URLs, emails, handles, paths and code-like tokens.
    Protected(&'a str),
}

impl Token<'_> {
    fn as_str(&self) -> &str {
        match self {
            Token::Word(w) => w,
            Token::Space(s) | Token::Punct(s) | Token::Protected(s) => s,
        }
    }

    pub(crate) fn is_comma(&self) -> bool {
        matches!(self, Token::Punct(","))
    }

    /// A run made only of sentence-ending marks: ".", "?!", "...".
    pub(crate) fn is_terminal(&self) -> bool {
        matches!(self, Token::Punct(p) if p.chars().all(is_terminal_mark))
    }

    /// Closing punctuation that finishes a sentence, quotes included: `."`.
    pub(crate) fn ends_sentence(&self) -> bool {
        matches!(self, Token::Punct(p) if p.chars().any(is_terminal_mark))
    }
}

fn is_terminal_mark(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…')
}

fn is_opening(c: char) -> bool {
    matches!(
        c,
        '(' | '[' | '{' | '"' | '\'' | '“' | '‘' | '«' | '¿' | '¡'
    )
}

fn is_closing(c: char) -> bool {
    matches!(
        c,
        ',' | '.' | ';' | ':' | '!' | '?' | '…' | ')' | ']' | '}' | '"' | '\'' | '”' | '’' | '»'
    )
}

pub(crate) fn tokenize(text: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let is_space = first.is_whitespace();
        let end = rest
            .find(|c: char| c.is_whitespace() != is_space)
            .unwrap_or(rest.len());
        let (run, tail) = rest.split_at(end);
        if is_space {
            tokens.push(Token::Space(run));
        } else {
            push_chunk(run, &mut tokens);
        }
        rest = tail;
    }
    tokens
}

/// Splits one whitespace-free chunk into opening punctuation, a core and
/// closing punctuation, so "(um," yields a bare `um` and "example.com." keeps
/// its sentence period outside the protected span.
fn push_chunk<'a>(chunk: &'a str, tokens: &mut Vec<Token<'a>>) {
    let after_opening = chunk.trim_start_matches(is_opening);
    let opening = &chunk[..chunk.len() - after_opening.len()];
    let core = after_opening.trim_end_matches(is_closing);
    let closing = &after_opening[core.len()..];

    if !opening.is_empty() {
        tokens.push(Token::Punct(opening));
    }
    if !core.is_empty() {
        tokens.push(if is_protected(core) {
            Token::Protected(core)
        } else {
            Token::Word(Cow::Borrowed(core))
        });
    }
    if !closing.is_empty() {
        tokens.push(Token::Punct(closing));
    }
}

/// Literal text no rule may touch. Deliberately broad: wrongly protecting a
/// word only means a later rule skips it, while wrongly rewriting a URL or an
/// identifier corrupts it.
fn is_protected(core: &str) -> bool {
    const LITERAL_MARKS: &str = ".:@#/\\_=<>(){}[]`|$%^&*~+";
    core.contains(|c| LITERAL_MARKS.contains(c)) || is_camel_case(core)
}

fn is_camel_case(core: &str) -> bool {
    let mut prev_lower = false;
    for c in core.chars() {
        if prev_lower && c.is_uppercase() {
            return true;
        }
        prev_lower = c.is_lowercase();
    }
    false
}

/// Joins the stream back into text. Whitespace runs collapse to one space
/// (or to their newlines), leading and trailing whitespace is dropped, and a
/// comma or period never follows a space.
pub(crate) fn render(tokens: &[Token<'_>]) -> String {
    let mut out = String::with_capacity(tokens.iter().map(|t| t.as_str().len()).sum());
    let mut pending_space = false;
    let mut pending_newlines = 0;
    for token in tokens {
        if let Token::Space(s) = token {
            pending_space = true;
            pending_newlines += s.matches('\n').count();
            continue;
        }
        if !out.is_empty() {
            if pending_newlines > 0 {
                out.extend(std::iter::repeat_n('\n', pending_newlines));
            } else if pending_space && !joins_previous(token) {
                out.push(' ');
            }
        }
        pending_space = false;
        pending_newlines = 0;
        out.push_str(token.as_str());
    }
    out
}

fn joins_previous(token: &Token<'_>) -> bool {
    matches!(token, Token::Punct(p) if p.starts_with([',', '.']))
}

/// Uppercases the first letter, for a word that now opens a sentence.
pub(crate) fn capitalize(word: Cow<'_, str>) -> Cow<'_, str> {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) if first.is_lowercase() => {
            Cow::Owned(first.to_uppercase().chain(chars).collect())
        }
        _ => word,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<Token<'_>> {
        tokenize(text)
            .into_iter()
            .filter(|t| !matches!(t, Token::Space(_)))
            .collect()
    }

    #[test]
    fn protects_literals_and_splits_their_sentence_punctuation() {
        for (text, literal) in [
            (
                "see https://example.com/um?q=1.",
                "https://example.com/um?q=1",
            ),
            ("mail uh@example.com,", "uh@example.com"),
            ("open ~/src/um.rs", "~/src/um.rs"),
            ("open C:\\Users\\um", "C:\\Users\\um"),
            ("set erm_count=0 now", "erm_count=0"),
            ("ping @um", "@um"),
            ("tag #uh", "#uh"),
            ("bump to v2.10.", "v2.10"),
            ("use useState", "useState"),
            ("go to www.example.org", "www.example.org"),
        ] {
            assert!(
                kinds(text).contains(&Token::Protected(literal)),
                "{literal} protected in {text:?}"
            );
        }
    }

    #[test]
    fn plain_words_are_not_protected() {
        for word in ["um", "don't", "well-known", "Café", "yes"] {
            assert_eq!(kinds(word), vec![Token::Word(Cow::Borrowed(word))]);
        }
    }

    #[test]
    fn render_round_trips_tidy_text() {
        for text in [
            "Hello, world. See https://example.com/a,b.",
            "First line\nsecond line",
            "\"Quoted,\" she said (twice)...",
        ] {
            assert_eq!(render(&tokenize(text)), text);
        }
    }
}
