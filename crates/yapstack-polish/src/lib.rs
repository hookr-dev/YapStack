//! Deterministic, on-device cleanup of dictated text.
//!
//! Text is split into a typed token stream (words, punctuation, whitespace
//! and protected literals such as URLs, emails, paths and code). Each
//! [`Stage`] rewrites only the tokens it understands, so a protected literal
//! always comes out byte-identical. The stream is then joined back with
//! whitespace and punctuation spacing repaired.
//!
//! Every rule written so far is English. A [`Language`] gate guesses the
//! dictation's language from its words, and stages that only make sense in
//! English are skipped for anything else.

mod command;
mod hesitation;
mod language;
mod number;
mod stutter;
mod token;

pub use language::Language;

/// One rewriting pass over the token stream, run in the order given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Turns spoken "comma", "period", "new line" and the like into the
    /// mark or break. Runs first, so no later stage can undo a command.
    Commands,
    /// Drops "um", "uh", "erm" and "hmm" used as fillers.
    Hesitations,
    /// Collapses restarts on function words ("I I think", "the the") and
    /// cut-off fragments ("f- fidgeting").
    Stutters,
    /// Writes times, years, money, percentages, decimals, counts of ten or
    /// more and ordinals from 10th up as digits ("three thirty pm" becomes
    /// "3:30 pm", "twenty first" becomes "21st"). Small counts stay words.
    Numbers,
}

impl Stage {
    /// The language a stage's rules are written for, or `None` when it is
    /// safe in any language.
    fn language(self) -> Option<Language> {
        match self {
            Stage::Commands | Stage::Hesitations | Stage::Stutters | Stage::Numbers => {
                Some(Language::English)
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PolishOptions<'a> {
    pub stages: &'a [Stage],
}

impl Default for PolishOptions<'static> {
    fn default() -> Self {
        Self {
            stages: &[
                Stage::Commands,
                Stage::Hesitations,
                Stage::Stutters,
                Stage::Numbers,
            ],
        }
    }
}

pub fn polish_text(input: &str, options: &PolishOptions<'_>) -> String {
    let mut tokens = token::tokenize(input);
    let language = language::detect(&tokens);
    for stage in options.stages {
        if stage
            .language()
            .is_some_and(|required| required != language)
        {
            continue;
        }
        tokens = match stage {
            Stage::Commands => command::apply(tokens),
            Stage::Hesitations => hesitation::remove(tokens),
            Stage::Stutters => stutter::collapse(tokens),
            Stage::Numbers => number::convert(tokens),
        };
    }
    token::render(&tokens)
}

/// The language the polish rules treat `text` as.
pub fn detect_language(text: &str) -> Language {
    language::detect(&token::tokenize(text))
}

/// True when the text carries nothing worth delivering: it is empty, only
/// punctuation, or only hesitations. A one-word reply such as "yes" or
/// "okay" is actionable.
pub fn is_non_actionable(text: &str) -> bool {
    token::tokenize(text).iter().all(|t| match t {
        token::Token::Space(_) | token::Token::Punct(_) => true,
        token::Token::Word(w) => hesitation::is_hesitation(w),
        token::Token::Protected(_) | token::Token::Command(_) => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_empty_punctuation_and_pure_hesitations() {
        for text in [
            "",
            "   ",
            "...",
            "Um.",
            "uh",
            "Uh, um.",
            "hmm... erm?",
            "UMM",
        ] {
            assert!(is_non_actionable(text), "{text:?} is dropped");
        }
    }

    #[test]
    fn keeps_one_word_replies() {
        for text in [
            "yes",
            "Yes.",
            "okay",
            "no",
            "thanks",
            "Thank you.",
            "so",
            "right",
            "you",
            "bye",
            "Um, yes.",
            "example.com",
        ] {
            assert!(!is_non_actionable(text), "{text:?} is kept");
        }
    }

    #[test]
    fn stages_are_opt_in() {
        let raw = "uh  send it , now";
        assert_eq!(
            polish_text(raw, &PolishOptions { stages: &[] }),
            "uh send it, now"
        );
        assert_eq!(polish_text(raw, &PolishOptions::default()), "send it, now");
    }
}
