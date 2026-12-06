//! The examples table in `docs/DICTATION_STYLES.md` is the styles' contract.

use yapstack_polish::{polish_text, Lexicon, PersonalWord, PolishOptions, Style};

const STYLES: [Style; 4] = [
    Style::Verbatim,
    Style::Standard,
    Style::Formal,
    Style::Casual,
];

fn examples() -> Vec<Vec<String>> {
    let doc = include_str!("../../../docs/DICTATION_STYLES.md");
    let table = doc
        .split("<!-- examples:start -->")
        .nth(1)
        .and_then(|rest| rest.split("<!-- examples:end -->").next())
        .expect("DICTATION_STYLES.md has an examples table");
    table
        .lines()
        .filter(|line| line.starts_with('|') && !line.starts_with("|---"))
        .skip(1)
        .map(|line| {
            line.trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().to_owned())
                .collect()
        })
        .collect()
}

fn polish(text: &str, style: Style) -> String {
    polish_text(
        text,
        &PolishOptions {
            stages: style.stages(),
            ..Default::default()
        },
    )
}

#[test]
fn every_documented_example_holds() {
    let rows = examples();
    assert!(rows.len() >= 8, "examples table parsed");
    let mut failures = Vec::new();
    for row in &rows {
        assert_eq!(row.len(), 5, "{row:?}");
        for (style, expected) in STYLES.iter().zip(&row[1..]) {
            let got = polish(&row[0], *style);
            if &got != expected {
                failures.push(format!(
                    "{style:?} {:?}: expected {expected:?}, got {got:?}",
                    row[0]
                ));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// One known exception: a spoken closing "period" becomes a typed "." that
/// Casual drops when its own output is polished again. Polish always starts
/// from the raw transcript, so that second pass never happens.
#[test]
fn every_style_is_idempotent_on_the_examples() {
    for row in examples() {
        for style in STYLES {
            let once = polish(&row[0], style);
            if style == Style::Casual && row[0].ends_with(" period") {
                continue;
            }
            assert_eq!(polish(&once, style), once, "{style:?} {:?}", row[0]);
        }
    }
}

/// Verbatim keeps today's output: only whitespace is tidied.
#[test]
fn verbatim_changes_nothing_but_whitespace() {
    for text in [
        "Um, so I I think we should, uh, ship it at three thirty pm comma new line okay",
        "gonna wanna kinda!!! i'm here",
        "yes",
    ] {
        assert_eq!(polish(text, Style::Verbatim), text);
    }
}

/// A spoken command is honoured in every style but Verbatim (invariant I2).
#[test]
fn spoken_commands_survive_every_finishing_style() {
    for style in [Style::Standard, Style::Formal, Style::Casual] {
        assert_eq!(
            polish("I think we are done period", style),
            "I think we are done.",
            "{style:?}"
        );
    }
}

#[test]
fn verbatim_applies_saved_spellings_but_not_sounds_like_phrases() {
    let lexicon = Lexicon::new(&[PersonalWord {
        spelling: "Kubernetes".into(),
        sounds_like: vec!["cooper netties".into()],
    }]);
    let options = PolishOptions {
        stages: Style::Verbatim.stages(),
        lexicon: &lexicon,
    };
    assert_eq!(
        polish_text("I think kubernetes, not cooper netties", &options),
        "I think Kubernetes, not cooper netties"
    );
}

/// A personal word is a word: Formal closes the sentence after it, while a
/// link at the end is still left alone.
#[test]
fn formal_closes_a_sentence_that_ends_on_a_personal_word() {
    let lexicon = Lexicon::new(&[PersonalWord {
        spelling: "Kubernetes".into(),
        sounds_like: vec!["cooper netties".into()],
    }]);
    let with = |style: Style| PolishOptions {
        stages: style.stages(),
        lexicon: &lexicon,
    };
    let said = "um i'm gonna deploy cooper netties";
    assert_eq!(
        polish_text(said, &with(Style::Formal)),
        "I'm going to deploy Kubernetes."
    );
    assert_eq!(
        polish_text(said, &with(Style::Standard)),
        "i'm gonna deploy Kubernetes"
    );
    assert_eq!(
        polish_text(
            "i deployed kubernetes to https://example.com",
            &with(Style::Formal)
        ),
        "I deployed Kubernetes to https://example.com"
    );
}
