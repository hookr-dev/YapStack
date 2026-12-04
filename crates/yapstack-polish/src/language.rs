use crate::token::Token;
use crate::{command, hesitation};

/// Which rule set a dictation gets. The recognizer reports no language, so
/// this is a guess from the words themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    /// Anything not confidently English. Only language-neutral stages run.
    Other,
}

/// English when at least one word in eight is a common English word, and at
/// least one is. Fillers, command cue words, numbers and protected literals
/// don't count either way. Erring towards `Other` only costs a missed
/// cleanup; erring towards `English` lets English rules rewrite another
/// language.
pub(crate) fn detect(tokens: &[Token<'_>]) -> Language {
    let (mut words, mut english) = (0usize, 0usize);
    for token in tokens {
        let Token::Word(word) = token else { continue };
        if hesitation::is_hesitation(word)
            || command::is_cue_word(word)
            || word.contains(|c: char| c.is_ascii_digit())
        {
            continue;
        }
        words += 1;
        if is_english_marker(word) {
            english += 1;
        }
    }
    if english > 0 && english * 8 >= words {
        Language::English
    } else {
        Language::Other
    }
}

/// A word that is common in English and is not an everyday word in German,
/// French, Spanish, Italian, Dutch or Portuguese. Words such as "in", "is",
/// "we", "so", "was", "die", "a", "no", "me", "on" and "do" are left out on
/// purpose. A homograph elsewhere ("to" in Polish, "for" in Danish) is
/// tolerated: the English rules match English words, and the one filler
/// that is a real word, "um", is German and Portuguese. Number words count,
/// except "six" (French) and "million" and "billion".
fn is_english_marker(word: &str) -> bool {
    // Italian uses lowercase "i" as an article; the recognizer capitalizes
    // the English pronoun.
    if word == "I" {
        return true;
    }
    let lower = word.to_ascii_lowercase().replace('’', "'");
    if ["'s", "n't", "'re", "'ve", "'ll", "'m", "'d"]
        .iter()
        .any(|suffix| lower.len() > suffix.len() && lower.ends_with(suffix))
    {
        return true;
    }
    matches!(
        lower.as_str(),
        "the"
            | "and"
            | "of"
            | "to"
            | "for"
            | "by"
            | "that"
            | "this"
            | "these"
            | "those"
            | "it"
            | "its"
            | "with"
            | "you"
            | "your"
            | "my"
            | "our"
            | "us"
            | "they"
            | "them"
            | "their"
            | "there"
            | "she"
            | "his"
            | "him"
            | "be"
            | "been"
            | "are"
            | "were"
            | "has"
            | "have"
            | "does"
            | "did"
            | "not"
            | "but"
            | "or"
            | "if"
            | "what"
            | "which"
            | "who"
            | "when"
            | "where"
            | "why"
            | "how"
            | "would"
            | "could"
            | "should"
            | "can"
            | "just"
            | "about"
            | "from"
            | "at"
            | "up"
            | "out"
            | "into"
            | "than"
            | "then"
            | "very"
            | "really"
            | "some"
            | "any"
            | "all"
            | "yes"
            | "yeah"
            | "thanks"
            | "thank"
            | "please"
            | "hello"
            | "bye"
            | "get"
            | "got"
            | "going"
            | "know"
            | "think"
            | "need"
            | "make"
            | "let"
            | "said"
            | "say"
            | "send"
            | "one"
            | "good"
            | "great"
            | "sounds"
            | "now"
            | "here"
            | "today"
            | "tomorrow"
            | "two"
            | "three"
            | "four"
            | "five"
            | "seven"
            | "eight"
            | "nine"
            | "ten"
            | "eleven"
            | "twelve"
            | "thirteen"
            | "fourteen"
            | "fifteen"
            | "sixteen"
            | "seventeen"
            | "eighteen"
            | "nineteen"
            | "twenty"
            | "thirty"
            | "forty"
            | "fifty"
            | "sixty"
            | "seventy"
            | "eighty"
            | "ninety"
            | "hundred"
            | "thousand"
    )
}
