// SPDX-License-Identifier: AGPL-3.0-only
//! Whether two recognitions of the same moment differ only in how the words were
//! written down: "gonna" and "going to", "15" and "fifteen", "team" and "teams".
//! The word lists are English. In other languages those pairs count as different,
//! which can only keep a line.

/// Most words on one side that can stand for one word on the other.
pub(crate) const MAX_JOINED: usize = 3;

pub(crate) fn alike(a: &[&str], b: &[&str]) -> bool {
    if let (Some(a), Some(b)) = (number(a), number(b)) {
        return a == b;
    }
    let (a_text, b_text) = (written_out(a), written_out(b));
    if a_text == b_text {
        return true;
    }
    // Only single words may differ by a letter or two. Joined ones would let a
    // short word of the user's hide behind a long one: "workshop no", "workshops".
    // Nor may words of three letters ("no", "now") or numbers.
    let digits = |s: &str| s.chars().any(|c| c.is_ascii_digit());
    let (a_len, b_len) = (a_text.chars().count(), b_text.chars().count());
    a.len() == 1
        && b.len() == 1
        && a_len.min(b_len) > 3
        && !digits(&a_text)
        && !digits(&b_text)
        && !yes_or_no(a[0])
        && !yes_or_no(b[0])
        && distance(&a_text, &b_text) * 3 < a_len.max(b_len)
}

/// Whether a word says yes or no. Getting one wrong turns a sentence round, so
/// they are never taken for a recogniser's mistake.
pub(crate) fn yes_or_no(word: &str) -> bool {
    const WORDS: [&str; 25] = [
        "yes", "yeah", "yea", "yah", "yep", "yup", "aye", "no", "nah", "nay", "nope", "not",
        "never", "none", "nobody", "nothing", "nowhere", "neither", "nor", "cannot", "without",
        "dont", "cant", "wont", "didnt",
    ];
    WORDS.contains(&word) || word.ends_with("n't")
}

/// The words without spaces, contractions and spoken forms in full.
fn written_out(words: &[&str]) -> String {
    words
        .iter()
        .map(|word| {
            let whole = match *word {
                "gonna" => "goingto",
                "wanna" => "wantto",
                "gotta" => "gotto",
                "kinda" => "kindof",
                "cause" => "because",
                "ok" => "okay",
                "can't" => "cannot",
                "won't" => "willnot",
                _ => "",
            };
            if !whole.is_empty() {
                return whole.to_string();
            }
            for (short, long) in [
                ("n't", "not"),
                ("'re", "are"),
                ("'ll", "will"),
                ("'ve", "have"),
                ("'m", "am"),
                ("'s", "is"),
                ("'d", "would"),
            ] {
                if let Some(stem) = word.strip_suffix(short) {
                    return format!("{stem}{long}");
                }
            }
            word.replace('\'', "")
        })
        .collect()
}

/// The digits of a number written in digits or in words. Numbers read out one
/// after the other are joined, as in "twenty twenty five".
fn number(words: &[&str]) -> Option<String> {
    const UP_TO_NINETEEN: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    if let [word] = words {
        let digits = word.replace(',', "");
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            return Some(digits);
        }
    }
    let mut said: Vec<usize> = Vec::new();
    for word in words {
        let last = said.last().copied();
        if *word == "hundred" {
            match last {
                Some(n) if n < 100 => *said.last_mut()? = n * 100,
                Some(_) => return None,
                None => said.push(100),
            }
            continue;
        }
        let (value, below) = match UP_TO_NINETEEN.iter().position(|w| w == word) {
            Some(n) => (n, if (1..10).contains(&n) { 10 } else { 100 }),
            None => ((TENS.iter().position(|w| w == word)? + 2) * 10, 100),
        };
        match last {
            Some(n) if value > 0 && n >= 2 * below.min(50) && n % below == 0 => {
                *said.last_mut()? += value
            }
            _ => said.push(value),
        }
    }
    // Joined numbers are digits or, as in a year, two digits at a time.
    let digits = said.iter().all(|&n| n < 10);
    let pairs = said.iter().skip(1).all(|&n| (10..100).contains(&n));
    (!said.is_empty() && (digits || pairs)).then(|| said.iter().map(usize::to_string).collect())
}

/// How many letters have to be added, removed or changed.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let changed = diagonal + usize::from(x != *y);
            diagonal = row[j + 1];
            row[j + 1] = changed.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: &str, b: &str) -> bool {
        let words = |s: &'static str| s.split(' ').collect::<Vec<_>>();
        let (a, b) = (a.to_string().leak(), b.to_string().leak());
        assert_eq!(alike(&words(a), &words(b)), alike(&words(b), &words(a)));
        alike(&words(a), &words(b))
    }

    #[test]
    fn ways_to_write_the_same_words() {
        for (a, b) in [
            ("gonna", "going to"),
            ("it's", "it is"),
            ("don't", "do not"),
            ("ok", "okay"),
            ("database", "data base"),
            ("team", "teams"),
            ("team's", "teams"),
            ("launch", "lunch"),
            ("15", "fifteen"),
            ("25", "twenty five"),
            ("2025", "twenty twenty five"),
            ("300", "three hundred"),
            ("1,500", "fifteen hundred"),
        ] {
            assert!(same(a, b), "{a} / {b}");
        }
    }

    #[test]
    fn words_that_are_not_the_same() {
        for (a, b) in [
            ("no", "now"),
            ("not", "note"),
            ("yes", "yeah"),
            ("can", "can't"),
            ("should", "shouldn't"),
            ("agree", "disagree"),
            ("never", "ever"),
            ("none", "done"),
            ("don't", "donut"),
            ("workshop no", "workshops"),
            ("15", "sixteen"),
            ("2025", "2026"),
            ("105", "ten five"),
            ("我", "你"),
        ] {
            assert!(!same(a, b), "{a} / {b}");
        }
    }
}
