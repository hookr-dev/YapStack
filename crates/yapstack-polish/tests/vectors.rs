//! The shared vectors in `vectors.json` are the cross-language contract:
//! any other binding of this crate must produce the same output for them.

use serde::Deserialize;
use yapstack_polish::{
    detect_language, is_non_actionable, polish_text, restore_spellings, Language, Lexicon,
    PersonalWord, PolishOptions,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    polish: Vec<PolishCase>,
    personal_words: PersonalWords,
    non_actionable: Vec<DropCase>,
    language: Vec<LanguageCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersonalWords {
    words: Vec<WordEntry>,
    polish: Vec<PolishCase>,
    unchanged: Vec<String>,
    restore: Vec<PolishCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WordEntry {
    spelling: String,
    sounds_like: Vec<String>,
}

impl PersonalWords {
    fn lexicon(&self) -> Lexicon {
        let words: Vec<PersonalWord> = self
            .words
            .iter()
            .map(|w| PersonalWord {
                spelling: w.spelling.clone(),
                sounds_like: w.sounds_like.clone(),
            })
            .collect();
        Lexicon::new(&words)
    }
}

#[derive(Deserialize)]
struct LanguageCase {
    text: String,
    english: bool,
}

#[derive(Deserialize)]
struct PolishCase {
    note: String,
    input: String,
    expected: String,
}

#[derive(Deserialize)]
struct DropCase {
    text: String,
    drop: bool,
}

fn vectors() -> Vectors {
    serde_json::from_str(include_str!("vectors.json")).expect("vectors.json parses")
}

#[test]
fn polish_vectors() {
    let failures: Vec<String> = vectors()
        .polish
        .into_iter()
        .filter_map(|case| {
            let got = polish_text(&case.input, &PolishOptions::default());
            (got != case.expected)
                .then(|| format!("{}: expected {:?}, got {:?}", case.note, case.expected, got))
        })
        .collect();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn polishing_twice_changes_nothing() {
    for case in vectors().polish {
        let once = polish_text(&case.input, &PolishOptions::default());
        assert_eq!(
            polish_text(&once, &PolishOptions::default()),
            once,
            "{}",
            case.note
        );
    }
}

#[test]
fn non_actionable_vectors() {
    for case in vectors().non_actionable {
        assert_eq!(is_non_actionable(&case.text), case.drop, "{:?}", case.text);
    }
}

#[test]
fn language_vectors() {
    for case in vectors().language {
        let expected = if case.english {
            Language::English
        } else {
            Language::Other
        };
        assert_eq!(detect_language(&case.text), expected, "{:?}", case.text);
    }
}

fn with_lexicon(lexicon: &Lexicon) -> PolishOptions<'_> {
    PolishOptions {
        lexicon,
        ..Default::default()
    }
}

#[test]
fn personal_word_vectors() {
    let personal = vectors().personal_words;
    let lexicon = personal.lexicon();
    let failures: Vec<String> = personal
        .polish
        .into_iter()
        .filter_map(|case| {
            let got = polish_text(&case.input, &with_lexicon(&lexicon));
            let again = polish_text(&got, &with_lexicon(&lexicon));
            (got != case.expected || again != got).then(|| {
                format!(
                    "{}: expected {:?}, got {:?}, then {:?}",
                    case.note, case.expected, got, again
                )
            })
        })
        .collect();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// The acceptance gate for personal words: nothing outside a saved phrase
/// changes. Every general vector and every near miss polishes exactly as it
/// does with no personal words saved.
#[test]
fn personal_words_change_nothing_outside_saved_phrases() {
    let vectors = vectors();
    let lexicon = vectors.personal_words.lexicon();
    let inputs = vectors
        .polish
        .iter()
        .map(|case| case.input.as_str())
        .chain(vectors.personal_words.unchanged.iter().map(String::as_str));
    for input in inputs {
        assert_eq!(
            polish_text(input, &with_lexicon(&lexicon)),
            polish_text(input, &PolishOptions::default()),
            "{input:?}"
        );
    }
}

#[test]
fn restore_spelling_vectors() {
    let personal = vectors().personal_words;
    let lexicon = personal.lexicon();
    for case in personal.restore {
        assert_eq!(
            restore_spellings(&case.input, &lexicon),
            case.expected,
            "{}",
            case.note
        );
    }
}
