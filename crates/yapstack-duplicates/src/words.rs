// SPDX-License-Identifier: AGPL-3.0-only
//! Splitting a line into the pieces that are compared.

use unicode_segmentation::UnicodeSegmentation;

/// One comparable piece of a line: a word, or a single character of a script
/// that is written without spaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Piece {
    pub text: String,
    /// Whether this is one character of an unspaced script.
    pub character: bool,
}

/// The pieces of `text`, lower case and without punctuation, so two recognitions
/// of the same speech compare equal whatever their capitals and commas.
pub(crate) fn pieces(text: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    for word in text.unicode_words() {
        // Word boundaries need a dictionary in these scripts, and two
        // recognitions rarely agree on them, so characters are compared.
        if word.chars().any(is_unspaced) {
            out.extend(word.graphemes(true).map(|g| Piece {
                text: g.to_lowercase(),
                character: true,
            }));
        } else {
            out.push(Piece {
                text: word.to_lowercase().replace('\u{2019}', "'"),
                character: false,
            });
        }
    }
    out
}

/// Thai, Lao, Myanmar, Khmer, kana and Han. Korean is written with spaces.
fn is_unspaced(c: char) -> bool {
    matches!(u32::from(c),
        0x0E00..=0x0EFF
        | 0x1000..=0x109F
        | 0x1780..=0x17FF
        | 0x3040..=0x30FF
        | 0x31F0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0xFF66..=0xFF9D
        | 0x20000..=0x3FFFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str) -> Vec<String> {
        pieces(text).into_iter().map(|p| p.text).collect()
    }

    #[test]
    fn case_punctuation_and_apostrophes_do_not_matter() {
        assert_eq!(texts("It’s 3.5%, OK?"), ["it's", "3.5", "ok"]);
        assert_eq!(texts("it's 3.5 ok"), texts("It’s 3.5%, OK?"));
        assert!(texts("… — ?!").is_empty());
    }

    #[test]
    fn accents_and_other_alphabets_are_words() {
        assert_eq!(texts("Über Čau, Привет"), ["über", "čau", "привет"]);
        assert_eq!(texts("नमस्ते दुनिया").len(), 2);
        assert_eq!(texts("금요일에 만나요").len(), 2);
    }

    #[test]
    fn unspaced_scripts_split_into_characters() {
        assert_eq!(texts("我们周五见。"), ["我", "们", "周", "五", "见"]);
        assert_eq!(texts("カタカナ").len(), 4);
        assert!(texts("สวัสดีครับ").len() > 4);
        assert_eq!(texts("OK 明天"), ["ok", "明", "天"]);
    }
}
