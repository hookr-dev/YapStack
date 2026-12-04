use std::borrow::Cow;

use crate::token::Token;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hesitation {
    /// Never a word: "uh", "umm", "erm", "hmm".
    Filler,
    /// "um" is also a German preposition and the Portuguese article, so it
    /// only counts as a filler where it is set off by commas or sentence
    /// edges ("Um, I think", "so, um, yes").
    Um,
}

pub(crate) fn classify(word: &str) -> Option<Hesitation> {
    let bytes = word.as_bytes();
    if bytes.len() < 2 || !bytes.iter().all(u8::is_ascii_alphabetic) {
        return None;
    }
    let at = |i: usize| bytes[i].to_ascii_lowercase();
    let tail_in = |from: usize, set: &[u8]| (from..bytes.len()).all(|i| set.contains(&at(i)));

    if word.eq_ignore_ascii_case("um") {
        return Some(Hesitation::Um);
    }
    let filler = match at(0) {
        b'u' => tail_in(1, b"hm"),
        b'h' => tail_in(1, b"m"),
        b'e' => {
            at(1) == b'r' && bytes.len() > 2 && tail_in(2, b"rm") && at(bytes.len() - 1) == b'm'
        }
        _ => false,
    };
    filler.then_some(Hesitation::Filler)
}

/// Drops hesitations together with the comma that set them off, and
/// capitalizes the next word when a capitalized hesitation opened a sentence
/// ("Um, so we" becomes "So we").
pub(crate) fn remove(tokens: Vec<Token<'_>>) -> Vec<Token<'_>> {
    let mut out: Vec<Token<'_>> = Vec::with_capacity(tokens.len());
    let mut capitalize_next = false;
    let mut i = 0;
    while i < tokens.len() {
        if let Token::Word(word) = &tokens[i] {
            if let Some(kind) = classify(word) {
                let prev = out.iter().rposition(|t| !matches!(t, Token::Space(_)));
                let next = (i + 1..tokens.len()).find(|&j| !matches!(tokens[j], Token::Space(_)));
                let sentence_start = prev.is_none_or(|p| out[p].ends_sentence());
                let after_comma = prev.is_some_and(|p| out[p].is_comma());
                let next_comma = next.is_some_and(|j| tokens[j].is_comma());
                let next_terminal = next.is_some_and(|j| tokens[j].is_terminal());
                let removable = match kind {
                    Hesitation::Filler => true,
                    Hesitation::Um => {
                        (sentence_start || after_comma)
                            && (next_comma || next_terminal || next.is_none())
                    }
                };
                if removable {
                    if sentence_start && word.starts_with(char::is_uppercase) {
                        capitalize_next = true;
                    }
                    i += 1;
                    match (next, prev) {
                        (Some(j), _) if next_comma || (next_terminal && sentence_start) => {
                            i = j + 1;
                        }
                        (_, Some(p)) if after_comma => {
                            out.remove(p);
                        }
                        _ => {}
                    }
                    continue;
                }
            }
        }

        let token = tokens[i].clone();
        i += 1;
        match token {
            Token::Word(word) if capitalize_next => {
                capitalize_next = false;
                out.push(Token::Word(capitalize(word)));
            }
            Token::Protected(_) => {
                capitalize_next = false;
                out.push(token);
            }
            _ => out.push(token),
        }
    }
    out
}

fn capitalize(word: Cow<'_, str>) -> Cow<'_, str> {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) if first.is_lowercase() => {
            Cow::Owned(first.to_uppercase().chain(chars).collect())
        }
        _ => word,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_fillers_by_shape() {
        for word in [
            "uh", "Uh", "uhh", "uhm", "umm", "UMMM", "erm", "errm", "hm", "hmm", "hmmm",
        ] {
            assert_eq!(classify(word), Some(Hesitation::Filler), "{word}");
        }
        for word in ["um", "Um", "UM"] {
            assert_eq!(classify(word), Some(Hesitation::Um), "{word}");
        }
        for word in [
            "u", "er", "eh", "ah", "oh", "mm", "mhm", "huh", "hum", "ermine", "humm", "yes", "über",
        ] {
            assert_eq!(classify(word), None, "{word}");
        }
    }
}
