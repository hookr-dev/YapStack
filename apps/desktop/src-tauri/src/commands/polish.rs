use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;
use yapstack_polish::{
    is_non_actionable, polish_text as polish, restore_spellings, Lexicon, PersonalWord,
    PolishOptions, Style,
};

/// The user's personal words, compiled once per change by
/// [`set_polish_lexicon`] and read by every dictation.
pub type PolishLexiconState = RwLock<Lexicon>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PolishedTextDto {
    /// Nothing worth delivering: empty, punctuation or only hesitations.
    NonActionable,
    Text {
        text: String,
    },
}

/// A dictation slot's style. `docs/DICTATION_STYLES.md` defines each one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PolishStyleDto {
    Verbatim,
    Standard,
    Formal,
    Casual,
}

impl From<PolishStyleDto> for Style {
    fn from(style: PolishStyleDto) -> Self {
        match style {
            PolishStyleDto::Verbatim => Style::Verbatim,
            PolishStyleDto::Standard => Style::Standard,
            PolishStyleDto::Formal => Style::Formal,
            PolishStyleDto::Casual => Style::Casual,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PersonalWordDto {
    pub spelling: String,
    pub sounds_like: Vec<String>,
}

fn polish_with(text: &str, style: Style, lexicon: &Lexicon) -> PolishedTextDto {
    if is_non_actionable(text) {
        PolishedTextDto::NonActionable
    } else {
        PolishedTextDto::Text {
            text: polish(
                text,
                &PolishOptions {
                    stages: style.stages(),
                    lexicon,
                },
            ),
        }
    }
}

#[tauri::command]
#[specta::specta]
pub fn polish_text(
    text: String,
    style: PolishStyleDto,
    lexicon: State<'_, PolishLexiconState>,
) -> PolishedTextDto {
    polish_with(
        &text,
        style.into(),
        &lexicon.read().unwrap_or_else(|e| e.into_inner()),
    )
}

/// Replaces the personal words every later dictation is polished with.
#[tauri::command]
#[specta::specta]
pub fn set_polish_lexicon(words: Vec<PersonalWordDto>, lexicon: State<'_, PolishLexiconState>) {
    let words: Vec<PersonalWord> = words
        .into_iter()
        .map(|w| PersonalWord {
            spelling: w.spelling,
            sounds_like: w.sounds_like,
        })
        .collect();
    let compiled = Lexicon::new(&words);
    *lexicon.write().unwrap_or_else(|e| e.into_inner()) = compiled;
}

/// Writes each personal word found in `text` in its saved spelling and
/// leaves every other character as it was. Used on an AI rewrite, which
/// never receives the personal words.
#[tauri::command]
#[specta::specta]
pub fn restore_polish_spellings(text: String, lexicon: State<'_, PolishLexiconState>) -> String {
    restore_spellings(&text, &lexicon.read().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_pure_hesitations_and_keeps_one_word_replies() {
        let lexicon = Lexicon::default();
        assert_eq!(
            polish_with("Um, uh.", Style::Verbatim, &lexicon),
            PolishedTextDto::NonActionable
        );
        assert_eq!(
            polish_with("yes", Style::Standard, &lexicon),
            PolishedTextDto::Text { text: "yes".into() }
        );
    }

    #[test]
    fn applies_the_personal_words() {
        let lexicon = Lexicon::new(&[PersonalWord {
            spelling: "Kubernetes".into(),
            sounds_like: vec!["cooper netties".into()],
        }]);
        assert_eq!(
            polish_with(
                "I think it runs on cooper netties.",
                Style::Standard,
                &lexicon
            ),
            PolishedTextDto::Text {
                text: "I think it runs on Kubernetes.".into()
            }
        );
    }

    #[test]
    fn serializes_as_a_tagged_union() {
        assert_eq!(
            serde_json::to_value(PolishedTextDto::NonActionable).unwrap(),
            serde_json::json!({ "kind": "nonActionable" })
        );
        assert_eq!(
            serde_json::to_value(polish_with(
                "Um, send it.",
                Style::Standard,
                &Lexicon::default()
            ))
            .unwrap(),
            serde_json::json!({ "kind": "text", "text": "Send it." })
        );
    }

    #[test]
    fn verbatim_keeps_the_recognizer_text() {
        assert_eq!(
            polish_with("Um, send it.", Style::Verbatim, &Lexicon::default()),
            PolishedTextDto::Text {
                text: "Um, send it.".into()
            }
        );
        let style: PolishStyleDto = serde_json::from_value(serde_json::json!("formal")).unwrap();
        assert_eq!(style, PolishStyleDto::Formal);
    }

    #[test]
    fn reads_personal_words_in_camel_case() {
        let word: PersonalWordDto = serde_json::from_value(
            serde_json::json!({ "spelling": "Daan", "soundsLike": ["dawn"] }),
        )
        .unwrap();
        assert_eq!(word.sounds_like, vec!["dawn".to_string()]);
    }
}
