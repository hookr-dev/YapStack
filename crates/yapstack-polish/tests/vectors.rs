//! The shared vectors in `vectors.json` are the cross-language contract:
//! any other binding of this crate must produce the same output for them.

use serde::Deserialize;
use yapstack_polish::{detect_language, is_non_actionable, polish_text, Language, PolishOptions};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    polish: Vec<PolishCase>,
    non_actionable: Vec<DropCase>,
    language: Vec<LanguageCase>,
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
