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
mod finish;
mod hesitation;
mod language;
mod number;
mod personal;
mod stutter;
mod token;

pub use language::Language;
pub use personal::{Lexicon, PersonalWord};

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
    /// Writes the user's personal words in their saved spelling: the
    /// spelling itself in any letter case, and in English also each saved
    /// sounds-like phrase. The result is protected from later stages.
    PersonalWords,
    /// Writes saved spellings in their saved letter case, without the
    /// sounds-like phrases.
    PersonalSpellings,
    /// Writes times, years, money, percentages, decimals, counts of ten or
    /// more and ordinals from 10th up as digits ("three thirty pm" becomes
    /// "3:30 pm", "twenty first" becomes "21st"). Small counts stay words.
    Numbers,
    /// Spells out informal contractions: "gonna" becomes "going to".
    ExpandInformal,
    /// Capitalizes the first word of each sentence and the pronoun "I".
    SentenceCase,
    /// Writes "!!" or "!!!" as "!".
    SingleExclamation,
    /// Ends text that ends on a word with a period.
    AddFinalPeriod,
    /// Drops the recognizer's period at the very end.
    DropFinalPeriod,
}

const STANDARD: &[Stage] = &[
    Stage::Commands,
    Stage::Hesitations,
    Stage::Stutters,
    Stage::PersonalWords,
    Stage::Numbers,
];

/// How much a dictation is rewritten. `docs/DICTATION_STYLES.md` defines
/// each style, and its examples are this crate's tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// The recognizer's text with only saved spellings applied.
    Verbatim,
    /// Removes noise and applies spoken commands, numbers and personal words.
    Standard,
    /// Standard, then sentence case, full words and a closing period.
    Formal,
    /// Standard without the closing period.
    Casual,
}

impl Style {
    pub fn stages(self) -> &'static [Stage] {
        match self {
            Style::Verbatim => &[Stage::PersonalSpellings],
            Style::Standard => STANDARD,
            Style::Formal => &[
                Stage::Commands,
                Stage::Hesitations,
                Stage::Stutters,
                Stage::PersonalWords,
                Stage::Numbers,
                Stage::ExpandInformal,
                Stage::SentenceCase,
                Stage::SingleExclamation,
                Stage::AddFinalPeriod,
            ],
            Style::Casual => &[
                Stage::Commands,
                Stage::Hesitations,
                Stage::Stutters,
                Stage::PersonalWords,
                Stage::Numbers,
                Stage::DropFinalPeriod,
            ],
        }
    }
}

impl Stage {
    /// The language a stage's rules are written for, or `None` when it is
    /// safe in any language.
    fn language(self) -> Option<Language> {
        match self {
            Stage::PersonalWords | Stage::PersonalSpellings => None,
            Stage::Commands
            | Stage::Hesitations
            | Stage::Stutters
            | Stage::Numbers
            | Stage::ExpandInformal
            | Stage::SentenceCase
            | Stage::SingleExclamation
            | Stage::AddFinalPeriod
            | Stage::DropFinalPeriod => Some(Language::English),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PolishOptions<'a> {
    pub stages: &'a [Stage],
    pub lexicon: &'a Lexicon,
}

impl Default for PolishOptions<'_> {
    fn default() -> Self {
        Self {
            stages: STANDARD,
            lexicon: &personal::EMPTY,
        }
    }
}

pub fn polish_text<'a>(input: &'a str, options: &PolishOptions<'a>) -> String {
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
            Stage::PersonalWords => {
                personal::apply(tokens, options.lexicon, language == Language::English)
            }
            Stage::PersonalSpellings => personal::apply(tokens, options.lexicon, false),
            Stage::Numbers => number::convert(tokens),
            Stage::ExpandInformal => finish::expand_informal(tokens),
            Stage::SentenceCase => finish::sentence_case(tokens),
            Stage::SingleExclamation => finish::single_exclamation(tokens),
            Stage::AddFinalPeriod => finish::add_final_period(tokens),
            Stage::DropFinalPeriod => finish::drop_final_period(tokens),
        };
    }
    token::render(&tokens)
}

/// Rewrites every saved spelling found in `text` in its saved letter case,
/// leaving every other byte as it was. For text that did not come from
/// [`polish_text`], such as an AI rewrite of polished text. Sounds-like
/// phrases are not applied.
pub fn restore_spellings(text: &str, lexicon: &Lexicon) -> String {
    if lexicon.is_empty() {
        return text.to_owned();
    }
    let tokens = token::tokenize(text);
    let offset =
        |token: &token::Token<'_>| token.as_str().as_ptr() as usize - text.as_ptr() as usize;
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    while i < tokens.len() {
        if let Some((end, spelling)) = personal::match_at(&tokens, i, lexicon, false) {
            let start = offset(&tokens[i]);
            let last = &tokens[end - 1];
            out.push_str(&text[copied..start]);
            out.push_str(spelling);
            copied = offset(last) + last.as_str().len();
            i = end;
        } else {
            i += 1;
        }
    }
    out.push_str(&text[copied..]);
    out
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
        token::Token::Protected(_) | token::Token::FixedWord(_) | token::Token::Command(_) => false,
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
            polish_text(
                raw,
                &PolishOptions {
                    stages: &[],
                    ..Default::default()
                }
            ),
            "uh send it, now"
        );
        assert_eq!(polish_text(raw, &PolishOptions::default()), "send it, now");
    }
}
