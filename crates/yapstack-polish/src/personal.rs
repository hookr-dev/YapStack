use crate::token::{tokenize, Token};

/// A word or phrase the user wants written one way, with optional phrases the
/// recognizer writes instead when it mishears it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonalWord {
    pub spelling: String,
    pub sounds_like: Vec<String>,
}

/// Personal words compiled for matching. Build it once when the words change
/// and share it across dictations.
#[derive(Debug, Default)]
pub struct Lexicon {
    /// Sorted by first word, then longest phrase first, then entry order, so
    /// the first match found at a position is the one that wins.
    patterns: Vec<Pattern>,
}

#[derive(Debug)]
struct Pattern {
    /// Lowercased words. Every pair is separated by one space in the text.
    words: Vec<String>,
    spelling: String,
    kind: PatternKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PatternKind {
    /// The spelling itself in any letter case.
    Spelling,
    /// A sounds-like hint the user saved.
    Hint,
}

pub(crate) static EMPTY: Lexicon = Lexicon {
    patterns: Vec::new(),
};

impl Lexicon {
    /// Entries with an empty spelling are skipped. A phrase that holds a
    /// literal such as a URL or `Node.js` can't match, because the literal is
    /// protected before this stage runs; a sounds-like hint still can.
    pub fn new(words: &[PersonalWord]) -> Self {
        let mut patterns = Vec::new();
        for word in words {
            let spelling = word.spelling.trim();
            if spelling.is_empty() {
                continue;
            }
            let phrases = std::iter::once((spelling, PatternKind::Spelling)).chain(
                word.sounds_like
                    .iter()
                    .map(|hint| (hint.as_str(), PatternKind::Hint)),
            );
            for (phrase, kind) in phrases {
                if let Some(words) = phrase_words(phrase) {
                    patterns.push(Pattern {
                        words,
                        spelling: spelling.to_owned(),
                        kind,
                    });
                }
            }
        }
        // Stable, so entry order breaks ties between equal phrases.
        patterns.sort_by(|a, b| {
            a.words[0]
                .cmp(&b.words[0])
                .then(b.words.len().cmp(&a.words.len()))
        });
        Lexicon { patterns }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    fn starting_with<'l>(&'l self, first: &str) -> &'l [Pattern] {
        let start = self
            .patterns
            .partition_point(|p| p.words[0].as_str() < first);
        let end = start + self.patterns[start..].partition_point(|p| p.words[0].as_str() == first);
        &self.patterns[start..end]
    }
}

/// The phrase's words lowercased, or `None` when it is empty or holds
/// anything other than plain words.
fn phrase_words(phrase: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    for token in tokenize(phrase) {
        match token {
            Token::Word(word) => words.push(fold(&word)),
            Token::Space(_) => {}
            _ => return None,
        }
    }
    (!words.is_empty()).then_some(words)
}

fn fold(word: &str) -> String {
    word.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c == '’' { '\'' } else { c })
        .collect()
}

/// The token range `start..end` that a pattern of the allowed kinds matches
/// at `start`, with the spelling to write in its place.
pub(crate) fn match_at<'l>(
    tokens: &[Token<'_>],
    start: usize,
    lexicon: &'l Lexicon,
    hints: bool,
) -> Option<(usize, &'l str)> {
    let Some(Token::Word(first)) = tokens.get(start) else {
        return None;
    };
    let first = fold(first);
    lexicon
        .starting_with(&first)
        .iter()
        .filter(|p| hints || p.kind == PatternKind::Spelling)
        .find_map(|pattern| {
            let mut at = start + 1;
            for word in &pattern.words[1..] {
                match (tokens.get(at), tokens.get(at + 1)) {
                    (Some(Token::Space(space)), Some(Token::Word(next)))
                        if !space.contains('\n') && fold(next) == *word =>
                    {
                        at += 2;
                    }
                    _ => return None,
                }
            }
            Some((at, pattern.spelling.as_str()))
        })
}

/// Writes each saved phrase in its saved spelling, as a protected span so no
/// later stage can change it. Sounds-like hints apply only when `hints` is
/// set.
pub(crate) fn apply<'a>(
    tokens: Vec<Token<'a>>,
    lexicon: &'a Lexicon,
    hints: bool,
) -> Vec<Token<'a>> {
    if lexicon.is_empty() {
        return tokens;
    }
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if let Some((end, spelling)) = match_at(&tokens, i, lexicon, hints) {
            out.push(Token::Protected(spelling));
            i = end;
        } else {
            out.push(tokens[i].clone());
            i += 1;
        }
    }
    out
}
