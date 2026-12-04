//! The shared vectors in `vectors.json` are the cross-language contract:
//! any other binding of this crate must produce the same output for them.

use serde::Deserialize;
use yapstack_polish::{is_non_actionable, polish_text, PolishOptions};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    polish: Vec<PolishCase>,
    non_actionable: Vec<DropCase>,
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
    for case in vectors().polish {
        assert_eq!(
            polish_text(&case.input, &PolishOptions::default()),
            case.expected,
            "{}",
            case.note
        );
    }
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
