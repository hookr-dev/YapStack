use std::borrow::Cow;
use std::ops::Range;

use crate::token::{capitalize, Token};

const MAX_PHRASE_WORDS: usize = 3;

/// How a word may take part in a collapsed repeat. Speakers restart on
/// function words ("I I think", "the the", "in the in the"); a repeated
/// content word ("very very", "no no no", "bye bye") is almost always meant.
/// Words left out of every class are never collapsed, which keeps
/// grammatical doubles such as "had had", "that that" and "is is".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Repeatable {
    /// Can't end a clause, so a repeat is a restart even across a comma:
    /// "I, I think", "the, the plan".
    Opener,
    /// Collapsed only when nothing separates the copies: "it it works".
    /// "I love it, it works" keeps both.
    Adjacent,
    /// A particle that can legitimately meet a preposition of the same
    /// spelling ("check in in five minutes"), so collapsed only inside a
    /// repeated phrase: "in the in the box".
    PhraseOnly,
}

fn repeatable(word: &str) -> Option<Repeatable> {
    if word.len() > 9 {
        return None;
    }
    match word.to_ascii_lowercase().replace('’', "'").as_str() {
        "the" | "a" | "an" | "and" | "but" | "or" | "because" | "if" | "i" | "i'm" | "i've"
        | "i'll" | "i'd" | "you're" | "we're" | "they're" | "it's" | "there's" | "that's" => {
            Some(Repeatable::Opener)
        }
        "you" | "we" | "he" | "she" | "they" | "it" | "this" | "of" | "to" | "for" | "with"
        | "from" => Some(Repeatable::Adjacent),
        "in" | "on" | "at" | "by" | "up" | "out" => Some(Repeatable::PhraseOnly),
        _ => None,
    }
}

/// Collapses restarts: a function word or short function-word phrase said
/// twice or more in a row keeps its first copy, and a cut-off fragment such
/// as "f-" before "fidgeting" is dropped.
pub(crate) fn collapse(mut tokens: Vec<Token<'_>>) -> Vec<Token<'_>> {
    let mut i = 0;
    while i < tokens.len() {
        if let Some(repeat) = repeat_at(&tokens, i) {
            tokens.drain(repeat);
            continue;
        }
        if let Some(word) = completed_fragment(&tokens, i) {
            tokens.drain(i..i + 2);
            tokens[i] = Token::Word(word);
            continue;
        }
        i += 1;
    }
    tokens
}

fn inline_space(token: Option<&Token<'_>>) -> bool {
    matches!(token, Some(Token::Space(s)) if !s.contains('\n'))
}

fn word_class(token: Option<&Token<'_>>) -> Option<Repeatable> {
    match token {
        Some(Token::Word(word)) => repeatable(word),
        _ => None,
    }
}

/// Where an `n`-word phrase of repeatable words separated by plain spaces,
/// starting at `start`, ends.
fn phrase_end(tokens: &[Token<'_>], start: usize, n: usize) -> Option<usize> {
    for k in 0..n {
        let at = start + 2 * k;
        if k > 0 && !inline_space(tokens.get(at - 1)) {
            return None;
        }
        word_class(tokens.get(at))?;
    }
    Some(start + 2 * n - 1)
}

/// The range to drop when the phrase at `start` is immediately said again:
/// the separator and the second copy.
fn repeat_at(tokens: &[Token<'_>], start: usize) -> Option<Range<usize>> {
    let opening = word_class(tokens.get(start))?;
    (1..=MAX_PHRASE_WORDS).rev().find_map(|n| {
        if n == 1 && opening == Repeatable::PhraseOnly {
            return None;
        }
        let first_end = phrase_end(tokens, start, n)?;
        let mut second = first_end;
        if tokens.get(second).is_some_and(Token::is_comma) {
            if word_class(tokens.get(first_end - 1)) != Some(Repeatable::Opener) {
                return None;
            }
            second += 1;
        }
        if !inline_space(tokens.get(second)) {
            return None;
        }
        second += 1;
        let second_end = phrase_end(tokens, second, n)?;
        (0..n)
            .all(|k| same_word(&tokens[start + 2 * k], &tokens[second + 2 * k]))
            .then_some(first_end..second_end)
    })
}

fn same_word(a: &Token<'_>, b: &Token<'_>) -> bool {
    matches!((a, b), (Token::Word(a), Token::Word(b)) if a.eq_ignore_ascii_case(b))
}

/// The word a cut-off fragment ("f-", "Fidg-") was the start of, capitalized
/// when the fragment was.
fn completed_fragment<'a>(tokens: &[Token<'a>], start: usize) -> Option<Cow<'a, str>> {
    let Some(Token::Word(fragment)) = tokens.get(start) else {
        return None;
    };
    let stem = fragment.strip_suffix('-')?;
    if stem.is_empty()
        || !stem.chars().all(char::is_alphabetic)
        || !inline_space(tokens.get(start + 1))
    {
        return None;
    }
    let Some(Token::Word(word)) = tokens.get(start + 2) else {
        return None;
    };
    let completes = word.len() > stem.len()
        && word
            .get(..stem.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(stem));
    if !completes {
        return None;
    }
    Some(if stem.starts_with(char::is_uppercase) {
        capitalize(word.clone())
    } else {
        word.clone()
    })
}
