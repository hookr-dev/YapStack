use std::fmt::Write;
use std::path::Path;

use serde::Deserialize;
use yapstack_polish::{detect_language, polish_text, Language, PolishOptions, Stage};

#[derive(Debug, Deserialize)]
pub struct Row {
    pub raw: String,
    /// `None` until someone labels the row.
    pub expected: Option<String>,
    /// The capability a row was written to exercise. A word the label
    /// changes but polish leaves alone counts as that capability's miss.
    #[serde(default)]
    pub capability: Option<String>,
    #[serde(default)]
    pub split: Option<String>,
}

pub fn read_rows(path: &Path) -> Result<Vec<Row>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(n, line)| {
            serde_json::from_str(line).map_err(|e| format!("{}:{}: {e}", path.display(), n + 1))
        })
        .collect()
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Tally {
    /// Raw words the capability changed, labelled or not.
    fired: usize,
    /// Changed, and the label changes them too.
    hits: usize,
    /// Changed, but the label keeps them.
    false_positives: usize,
    /// The label changes them, nothing did, and the row names this capability.
    missed: usize,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Report {
    rows: usize,
    labelled: usize,
    exact: usize,
    english: usize,
    tallies: Vec<(Stage, Tally)>,
    unattributed_misses: usize,
    words_to_keep: usize,
    words_kept: usize,
    /// Labelled rows whose polished text differs from the label, with that text.
    mismatches: Vec<(usize, String)>,
}

fn stage_name(stage: Stage) -> String {
    format!("{stage:?}").to_lowercase()
}

/// Words compared after case folding and with edge punctuation stripped, so a
/// capitalization or comma change doesn't count as changing a word.
fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// For each word of `from`, whether a longest common subsequence with `to`
/// keeps it.
fn kept(from: &[String], to: &[String]) -> Vec<bool> {
    let (n, m) = (from.len(), to.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if from[i] == to[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut keep = vec![false; n];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if from[i] == to[j] {
            keep[i] = true;
            i += 1;
            j += 1;
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    keep
}

fn evaluate(rows: &[Row]) -> Report {
    let stages = PolishOptions::default().stages;
    let mut report = Report {
        rows: rows.len(),
        tallies: stages.iter().map(|&s| (s, Tally::default())).collect(),
        ..Report::default()
    };
    for (index, row) in rows.iter().enumerate() {
        if detect_language(&row.raw) == Language::English {
            report.english += 1;
        }
        let raw = words(&row.raw);
        // Run the stages as growing prefixes of the pipeline, so a word is
        // owned by the first stage whose run changes it. That credits
        // interactions to the later stage: "I uh I" needs hesitations to run
        // before stutters can collapse it.
        let mut changed_by: Vec<Option<usize>> = vec![None; raw.len()];
        let mut polished = String::new();
        for k in 0..stages.len() {
            polished = polish_text(
                &row.raw,
                &PolishOptions {
                    stages: &stages[..=k],
                    ..Default::default()
                },
            );
            for (owner, keep) in changed_by.iter_mut().zip(kept(&raw, &words(&polished))) {
                if !keep && owner.is_none() {
                    *owner = Some(k);
                }
            }
        }
        for owner in changed_by.iter().flatten() {
            report.tallies[*owner].1.fired += 1;
        }

        let Some(expected) = &row.expected else {
            continue;
        };
        report.labelled += 1;
        if polished == *expected {
            report.exact += 1;
        } else {
            report.mismatches.push((index, polished));
        }
        let named = row.capability.as_deref().and_then(|name| {
            stages
                .iter()
                .position(|&s| stage_name(s) == name.to_lowercase())
        });
        for (owner, keep) in changed_by.iter().zip(kept(&raw, &words(expected))) {
            match (owner, keep) {
                (Some(k), false) => report.tallies[*k].1.hits += 1,
                (Some(k), true) => report.tallies[*k].1.false_positives += 1,
                (None, false) => match named {
                    Some(k) => report.tallies[k].1.missed += 1,
                    None => report.unattributed_misses += 1,
                },
                (None, true) => {}
            }
            if keep {
                report.words_to_keep += 1;
                if owner.is_none() {
                    report.words_kept += 1;
                }
            }
        }
    }
    report
}

fn percent(part: usize, whole: usize) -> String {
    if whole == 0 {
        "n/a".to_owned()
    } else {
        format!("{:.1}%", 100.0 * part as f64 / whole as f64)
    }
}

pub fn score(rows: &[Row], show_mismatches: bool) -> String {
    let r = evaluate(rows);
    let mut out = String::new();
    if show_mismatches {
        for (index, polished) in &r.mismatches {
            let row = &rows[*index];
            let _ = writeln!(
                out,
                "raw       {}\nexpected  {}\npolished  {}\n",
                row.raw,
                row.expected.as_deref().unwrap_or_default(),
                polished
            );
        }
    }
    let _ = writeln!(
        out,
        "rows {}  labelled {}  exact match {} ({})  classed English {}",
        r.rows,
        r.labelled,
        r.exact,
        percent(r.exact, r.labelled),
        r.english
    );
    let _ = writeln!(
        out,
        "\n{:<14}{:>8}{:>18}{:>18}",
        "capability", "fired", "recall", "false positives"
    );
    for (stage, t) in &r.tallies {
        let _ = writeln!(
            out,
            "{:<14}{:>8}{:>18}{:>18}",
            stage_name(*stage),
            t.fired,
            format!(
                "{}/{} {}",
                t.hits,
                t.hits + t.missed,
                percent(t.hits, t.hits + t.missed)
            ),
            format!(
                "{} {}",
                t.false_positives,
                percent(t.false_positives, r.words_to_keep)
            ),
        );
    }
    let _ = writeln!(
        out,
        "\nmisses in rows naming no capability: {}",
        r.unattributed_misses
    );
    let _ = writeln!(
        out,
        "unchanged-word preservation: {}/{} ({})",
        r.words_kept,
        r.words_to_keep,
        percent(r.words_kept, r.words_to_keep)
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(raw: &str, expected: Option<&str>, capability: Option<&str>) -> Row {
        Row {
            raw: raw.to_owned(),
            expected: expected.map(str::to_owned),
            capability: capability.map(str::to_owned),
            split: None,
        }
    }

    fn tally(report: &Report, name: &str) -> Tally {
        report
            .tallies
            .iter()
            .find(|(s, _)| stage_name(*s) == name)
            .unwrap()
            .1
    }

    #[test]
    fn credits_hits_false_positives_and_misses() {
        let report = evaluate(&[
            // Hesitation hit, and a stutter hit that needs the hesitation gone.
            row(
                "I uh I think we should go.",
                Some("I think we should go."),
                None,
            ),
            // The label keeps the repeat, so collapsing it is a false positive.
            row(
                "Did you see the the band?",
                Some("Did you see the the band?"),
                None,
            ),
            // Polish keeps "very very", the label drops one: a stutter miss.
            row(
                "It was very very good.",
                Some("It was very good."),
                Some("stutters"),
            ),
            // Unlabelled rows only count as fired.
            row("um the the end of it", None, None),
        ]);
        assert_eq!((report.rows, report.labelled, report.exact), (4, 3, 1));
        assert_eq!(
            tally(&report, "hesitations"),
            Tally {
                fired: 2,
                hits: 1,
                false_positives: 0,
                missed: 0
            }
        );
        assert_eq!(
            tally(&report, "stutters"),
            Tally {
                fired: 3,
                hits: 1,
                false_positives: 1,
                missed: 1
            }
        );
        assert_eq!(report.unattributed_misses, 0);
        assert_eq!(report.words_to_keep, 5 + 6 + 4);
        assert_eq!(report.words_kept, report.words_to_keep - 1);
    }

    #[test]
    fn case_and_edge_punctuation_are_not_changes() {
        assert_eq!(
            kept(&words("Um, so we go"), &words("So we go.")),
            vec![false, true, true, true]
        );
    }

    #[test]
    fn every_fixture_row_matches_its_label() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let rows = read_rows(&path).unwrap();
            let report = evaluate(&rows);
            let mismatches: Vec<_> = report
                .mismatches
                .iter()
                .map(|(i, polished)| (&rows[*i].raw, polished))
                .collect();
            assert!(mismatches.is_empty(), "{}: {mismatches:#?}", path.display());
            assert_eq!(report.labelled, report.rows, "{}", path.display());
            for (stage, tally) in &report.tallies {
                assert_eq!(tally.false_positives, 0, "{}: {stage:?}", path.display());
            }
        }
    }
}
