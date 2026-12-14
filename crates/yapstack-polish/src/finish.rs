//! Style finishing passes. They run last and decide casing and punctuation,
//! never content, apart from spelling out a few informal words.

use std::borrow::Cow;

use crate::token::{capitalize, Token};

/// Spells out informal contractions: "gonna" becomes "going to". A
/// capitalized word keeps its capital ("Gonna" becomes "Going to").
pub(crate) fn expand_informal(tokens: Vec<Token<'_>>) -> Vec<Token<'_>> {
    tokens
        .into_iter()
        .map(|token| match token {
            Token::Word(word) => match informal(&word) {
                Some(full) if word.starts_with(char::is_uppercase) => {
                    Token::Word(capitalize(Cow::Borrowed(full)))
                }
                Some(full) => Token::Word(Cow::Borrowed(full)),
                None => Token::Word(word),
            },
            other => other,
        })
        .collect()
}

fn informal(word: &str) -> Option<&'static str> {
    Some(match word.to_ascii_lowercase().as_str() {
        "gonna" => "going to",
        "wanna" => "want to",
        "gotta" => "got to",
        "kinda" => "kind of",
        "sorta" => "sort of",
        "lemme" => "let me",
        "gimme" => "give me",
        "dunno" => "don't know",
        "cuz" | "coz" => "because",
        _ => return None,
    })
}

/// Capitalizes the first word of the text and of every sentence after a
/// ".", "?" or "!", and the pronoun "i". An ellipsis doesn't end a sentence.
/// Protected spans keep their case.
pub(crate) fn sentence_case(tokens: Vec<Token<'_>>) -> Vec<Token<'_>> {
    let mut at_start = true;
    tokens
        .into_iter()
        .map(|token| match token {
            Token::Word(word) => {
                let start = std::mem::replace(&mut at_start, false);
                if start || is_lowercase_i(&word) {
                    Token::Word(capitalize(word))
                } else {
                    Token::Word(word)
                }
            }
            Token::Protected(_) | Token::FixedWord(_) => {
                at_start = false;
                token
            }
            Token::Punct(p) => {
                if p.ends_with(['.', '?', '!']) && !p.ends_with("..") {
                    at_start = true;
                }
                token
            }
            Token::Command(c) => {
                if token.ends_sentence() {
                    at_start = true;
                } else if c.is_mark() {
                    at_start = false;
                }
                token
            }
            Token::Space(_) => token,
        })
        .collect()
}

fn is_lowercase_i(word: &str) -> bool {
    word == "i" || ["i'm", "i'll", "i've", "i'd", "i’m", "i’ll", "i’ve", "i’d"].contains(&word)
}

/// Writes a run of exclamation marks as one: "!!!" becomes "!".
pub(crate) fn single_exclamation(tokens: Vec<Token<'_>>) -> Vec<Token<'_>> {
    tokens
        .into_iter()
        .map(|token| match token {
            Token::Punct(p) if p.len() > 1 && p.chars().all(|c| c == '!') => Token::Punct("!"),
            other => other,
        })
        .collect()
}

fn last_visible(tokens: &[Token<'_>]) -> Option<usize> {
    tokens.iter().rposition(|t| !matches!(t, Token::Space(_)))
}

/// Ends the text with a period when it ends on a word.
pub(crate) fn add_final_period(mut tokens: Vec<Token<'_>>) -> Vec<Token<'_>> {
    if let Some(last) = last_visible(&tokens) {
        if matches!(tokens[last], Token::Word(_) | Token::FixedWord(_)) {
            tokens.insert(last + 1, Token::Punct("."));
        }
    }
    tokens
}

/// Drops a single period the recognizer put at the very end. A spoken
/// "period", an ellipsis, "?" and "!" stay.
pub(crate) fn drop_final_period(mut tokens: Vec<Token<'_>>) -> Vec<Token<'_>> {
    if let Some(last) = last_visible(&tokens) {
        if matches!(tokens[last], Token::Punct(".")) {
            tokens.remove(last);
        }
    }
    tokens
}
