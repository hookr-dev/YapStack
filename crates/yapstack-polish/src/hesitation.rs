use crate::token::{capitalize, Token};

/// "uh", "um", "umm", "erm", "hmm" and their lengthened forms. "er" is left
/// out: it is the German "he".
pub(crate) fn is_hesitation(word: &str) -> bool {
    let bytes = word.as_bytes();
    if bytes.len() < 2 || !bytes.iter().all(u8::is_ascii_alphabetic) {
        return false;
    }
    let at = |i: usize| bytes[i].to_ascii_lowercase();
    let tail_in = |from: usize, set: &[u8]| (from..bytes.len()).all(|i| set.contains(&at(i)));
    match at(0) {
        b'u' => tail_in(1, b"hm"),
        b'h' => tail_in(1, b"m"),
        b'e' => {
            at(1) == b'r' && bytes.len() > 2 && tail_in(2, b"rm") && at(bytes.len() - 1) == b'm'
        }
        _ => false,
    }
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
            if is_hesitation(word) {
                let prev = out.iter().rposition(|t| !matches!(t, Token::Space(_)));
                let next = (i + 1..tokens.len()).find(|&j| !matches!(tokens[j], Token::Space(_)));
                let sentence_start = prev.is_none_or(|p| out[p].ends_sentence());
                let after_comma = prev.is_some_and(|p| out[p].is_comma());
                let next_comma = next.is_some_and(|j| tokens[j].is_comma());
                let next_terminal = next.is_some_and(|j| tokens[j].is_terminal());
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
                // Keep one whitespace run where the filler stood, so later
                // stages see the neighbours as adjacent words.
                if let (Some(Token::Space(kept)), Some(Token::Space(dropped))) =
                    (out.last_mut(), tokens.get(i))
                {
                    if dropped.contains('\n') {
                        *kept = dropped;
                    }
                    i += 1;
                }
                continue;
            }
        }

        let token = tokens[i].clone();
        i += 1;
        match token {
            Token::Word(word) if capitalize_next => {
                capitalize_next = false;
                out.push(Token::Word(capitalize(word)));
            }
            Token::Protected(_) | Token::FixedWord(_) => {
                capitalize_next = false;
                out.push(token);
            }
            _ => out.push(token),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_fillers_by_shape() {
        for word in [
            "uh", "Uh", "uhh", "uhm", "um", "UM", "umm", "UMMM", "erm", "errm", "hm", "hmm", "hmmm",
        ] {
            assert!(is_hesitation(word), "{word}");
        }
        for word in [
            "u", "er", "eh", "ah", "oh", "mm", "mhm", "huh", "hum", "ermine", "humm", "yes", "über",
        ] {
            assert!(!is_hesitation(word), "{word}");
        }
    }
}
