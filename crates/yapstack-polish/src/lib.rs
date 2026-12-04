//! Deterministic, on-device cleanup of dictated text.
//!
//! Text is split into a typed token stream (words, punctuation, whitespace
//! and protected literals such as URLs, emails, paths and code). Each
//! [`Stage`] rewrites only the tokens it understands, so a protected literal
//! always comes out byte-identical. The stream is then joined back with
//! whitespace and punctuation spacing repaired.

mod hesitation;
mod token;

/// One rewriting pass over the token stream, run in the order given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Drops "um", "uh", "erm" and "hmm" used as fillers.
    Hesitations,
}

#[derive(Debug, Clone, Copy)]
pub struct PolishOptions<'a> {
    pub stages: &'a [Stage],
}

impl Default for PolishOptions<'static> {
    fn default() -> Self {
        Self {
            stages: &[Stage::Hesitations],
        }
    }
}

pub fn polish_text(input: &str, options: &PolishOptions<'_>) -> String {
    let mut tokens = token::tokenize(input);
    for stage in options.stages {
        tokens = match stage {
            Stage::Hesitations => hesitation::remove(tokens),
        };
    }
    token::render(&tokens)
}

/// True when the text carries nothing worth delivering: it is empty, only
/// punctuation, or only hesitations. A one-word reply such as "yes" or
/// "okay" is actionable.
pub fn is_non_actionable(text: &str) -> bool {
    token::tokenize(text).iter().all(|t| match t {
        token::Token::Space(_) | token::Token::Punct(_) => true,
        token::Token::Word(w) => hesitation::classify(w).is_some(),
        token::Token::Protected(_) => false,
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
