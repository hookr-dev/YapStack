use std::sync::Arc;

use yapstack_polish::PolishOptions;

#[derive(uniffi::Enum)]
pub enum Style {
    Verbatim,
    Standard,
    Formal,
    Casual,
}

impl From<Style> for yapstack_polish::Style {
    fn from(style: Style) -> Self {
        match style {
            Style::Verbatim => Self::Verbatim,
            Style::Standard => Self::Standard,
            Style::Formal => Self::Formal,
            Style::Casual => Self::Casual,
        }
    }
}

#[derive(uniffi::Record)]
pub struct PersonalWord {
    pub spelling: String,
    pub sounds_like: Vec<String>,
}

/// Personal words compiled for matching. Build it when the words change and
/// pass the same one to every dictation.
#[derive(uniffi::Object)]
pub struct Lexicon(yapstack_polish::Lexicon);

#[uniffi::export]
impl Lexicon {
    #[uniffi::constructor]
    pub fn new(words: Vec<PersonalWord>) -> Arc<Self> {
        let words: Vec<yapstack_polish::PersonalWord> = words
            .into_iter()
            .map(|w| yapstack_polish::PersonalWord {
                spelling: w.spelling,
                sounds_like: w.sounds_like,
            })
            .collect();
        Arc::new(Self(yapstack_polish::Lexicon::new(&words)))
    }
}

#[uniffi::export]
pub fn polish_text(input: String, style: Style, lexicon: Arc<Lexicon>) -> String {
    yapstack_polish::polish_text(
        &input,
        &PolishOptions {
            stages: yapstack_polish::Style::from(style).stages(),
            lexicon: &lexicon.0,
        },
    )
}

#[uniffi::export]
pub fn is_non_actionable(text: String) -> bool {
    yapstack_polish::is_non_actionable(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_and_lexicon_reach_the_polish_crate() {
        let lexicon = Lexicon::new(vec![PersonalWord {
            spelling: "Kubernetes".into(),
            sounds_like: vec!["cooper netties".into()],
        }]);
        let said = "um i'm gonna deploy cooper netties today";
        assert_eq!(
            polish_text(said.into(), Style::Verbatim, lexicon.clone()),
            said
        );
        assert_eq!(
            polish_text(said.into(), Style::Formal, lexicon),
            "I'm going to deploy Kubernetes today."
        );
    }

    #[test]
    fn hesitations_alone_are_non_actionable() {
        assert!(is_non_actionable("Uh, um.".into()));
        assert!(!is_non_actionable("yes".into()));
    }
}
