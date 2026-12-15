use crate::token::{Command, Token};

/// Spoken cues, longest first so "semi colon" wins over "colon".
const CUES: &[(&[&str], Command)] = &[
    (&["question", "mark"], Command::QuestionMark),
    (&["exclamation", "point"], Command::ExclamationMark),
    (&["exclamation", "mark"], Command::ExclamationMark),
    (&["full", "stop"], Command::Period),
    (&["semi", "colon"], Command::Semicolon),
    (&["open", "quote"], Command::OpenQuote),
    (&["close", "quote"], Command::CloseQuote),
    (&["end", "quote"], Command::CloseQuote),
    (&["new", "line"], Command::NewLine),
    (&["new", "paragraph"], Command::NewParagraph),
    (&["bullet", "point"], Command::Bullet),
    (&["comma"], Command::Comma),
    (&["period"], Command::Period),
    (&["colon"], Command::Colon),
    (&["semicolon"], Command::Semicolon),
    (&["newline"], Command::NewLine),
];

/// Turns spoken cues into command tokens. A cue stays a word when the
/// sentence uses it as a noun: after a determiner or modifier ("the period
/// of time", "a new line of products", "add a comma"), inside a
/// prepositional phrase ("due for colon cancer screening", "a big question
/// mark for the team"), or, for a mark, with nothing before it to attach to
/// ("Period.").
///
/// The recognizer often punctuates around a cue it heard as a word ("so,
/// comma, then" or "done. Period."). That punctuation is replaced by the
/// command's own mark.
pub(crate) fn apply(tokens: Vec<Token<'_>>) -> Vec<Token<'_>> {
    let mut out: Vec<Token<'_>> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let Some((command, end)) = cue_at(&tokens, i) else {
            out.push(tokens[i].clone());
            i += 1;
            continue;
        };
        if is_literal(&out, &tokens, end, command) {
            // All of it, so the "colon" of a literal "semi colon" isn't
            // read as a cue of its own.
            out.extend_from_slice(&tokens[i..end]);
            i = end;
            continue;
        }
        if command != Command::OpenQuote {
            if matches!(out.last(), Some(Token::Space(s)) if !s.contains('\n')) {
                out.pop();
            }
            // A mark replaces whatever the recognizer put there; a break or a
            // closing quote only drops a comma ("milk, new line").
            let absorb = match out.last() {
                Some(Token::Punct(p)) if command.is_mark() => is_recognizer_mark(p),
                Some(token) => token.is_comma(),
                None => false,
            };
            if absorb {
                out.pop();
            }
        }
        out.push(Token::Command(command));
        i = end;
        let absorbs_following = command != Command::CloseQuote;
        if absorbs_following
            && matches!(tokens.get(i), Some(Token::Punct(p)) if is_recognizer_mark(p))
        {
            i += 1;
        }
    }
    out
}

/// A word that is part of some cue, such as "comma" or the "line" of "new line".
pub(crate) fn is_cue_word(word: &str) -> bool {
    CUES.iter()
        .any(|(words, _)| words.iter().any(|cue| word.eq_ignore_ascii_case(cue)))
}

fn is_recognizer_mark(punct: &str) -> bool {
    punct.chars().all(|c| ",.;:!?…".contains(c))
}

/// The command whose cue words start at `start`, and the index after them.
fn cue_at(tokens: &[Token<'_>], start: usize) -> Option<(Command, usize)> {
    CUES.iter().find_map(|(words, command)| {
        let matched = words.iter().enumerate().all(|(k, cue)| {
            let at = start + 2 * k;
            let spaced =
                k == 0 || matches!(&tokens.get(at - 1), Some(Token::Space(s)) if !s.contains('\n'));
            spaced && matches!(tokens.get(at), Some(Token::Word(w)) if w.eq_ignore_ascii_case(cue))
        });
        matched.then_some((*command, start + 2 * words.len() - 1))
    })
}

fn is_literal(out: &[Token<'_>], tokens: &[Token<'_>], end: usize, command: Command) -> bool {
    let previous = out.iter().rev().find(|t| !matches!(t, Token::Space(_)));
    if command.is_mark() || command == Command::CloseQuote {
        let attaches = match previous {
            None => false,
            Some(Token::Command(c)) => !c.is_break(),
            Some(_) => true,
        };
        if !attaches {
            return true;
        }
    }
    if matches!(previous, Some(Token::Word(w)) if makes_cue_a_noun(w)) {
        return true;
    }
    let says_period =
        matches!(&tokens[end - 1], Token::Word(w) if w.eq_ignore_ascii_case("period"));
    if says_period && names_a_stretch_of_time(out) {
        return true;
    }
    if matches!(previous, Some(Token::Word(w)) if is_one_of(w, TAKES_NOUN_OBJECT))
        && !ends_clause(tokens, end)
    {
        return true;
    }
    let next = tokens[end..].iter().find(|t| !matches!(t, Token::Space(_)));
    let Some(Token::Word(next)) = next else {
        return false;
    };
    next.eq_ignore_ascii_case("of")
        || (says_period && is_one_of(next, PERIOD_VERBS))
        || (command.is_mark() && command != Command::Comma && is_one_of(next, MODIFIES_NOUN))
}

/// Prepositions whose object is a noun, so a cue right after one is that
/// noun ("for colon cancer", "with comma separated values"). Particles that
/// can end a clause ("in", "on", "over") are left out.
const TAKES_NOUN_OBJECT: &[&str] = &[
    "for", "with", "without", "from", "about", "into", "between", "during", "via",
];

/// Prepositions that open a phrase describing the noun before them, so a
/// mark cue right before one is that noun ("a question mark over the plan").
/// The comma is exempt: "comma for" is how a spoken clause continues.
const MODIFIES_NOUN: &[&str] = &["for", "over", "about", "with", "between"];

/// What a stretch of time does, so a "period" right before one is its subject
/// ("the review period ends Friday").
const PERIOD_VERBS: &[&str] = &[
    "ends", "ended", "starts", "started", "begins", "began", "lasts", "lasted", "closes", "closed",
    "runs", "ran",
];

/// Words that describe a period of time. They only count inside a noun phrase
/// that opens with a determiner, so "keep it short period" stays a command.
const DESCRIBES_PERIOD: &[&str] = &[
    // Length and quality.
    "long",
    "short",
    "brief",
    "busy",
    "quiet",
    "slow",
    "difficult",
    "hard",
    "tough",
    "rough",
    "challenging",
    "stressful",
    "extended",
    "limited",
    "prolonged",
    // Which one.
    "certain",
    "given",
    "specific",
    "particular",
    "current",
    "previous",
    "initial",
    // Kinds.
    "pay",
    "reporting",
    "accounting",
    "transition",
    "transitional",
    "probationary",
    "cooling-off",
    "enrollment",
    "holding",
    "incubation",
    // Eras.
    "victorian",
    "colonial",
    "medieval",
    "postwar",
];

/// Words allowed between the describing words ("a very long and difficult period").
const JOINS_DESCRIPTIONS: &[&str] = &["very", "really", "and"];

/// Words that open a noun phrase. "This" and "that" are left out: before an
/// adjective they usually mean "so" ("it wasn't that hard period").
const DETERMINERS: &[&str] = &[
    "a", "an", "the", "my", "your", "his", "her", "its", "our", "their", "each", "every", "any",
    "some", "no", "another",
];

/// The words so far end in a determiner and a description of a period, as in
/// "it was a long and difficult".
fn names_a_stretch_of_time(out: &[Token<'_>]) -> bool {
    let mut words = out
        .iter()
        .rev()
        .filter(|t| !matches!(t, Token::Space(_)))
        .map_while(|t| match t {
            Token::Word(w) => Some(&**w),
            _ => None,
        });
    words.next().is_some_and(|w| is_one_of(w, DESCRIBES_PERIOD))
        && words
            .find(|w| !is_one_of(w, DESCRIBES_PERIOD) && !is_one_of(w, JOINS_DESCRIPTIONS))
            .is_some_and(|w| is_one_of(w, DETERMINERS))
}

fn is_one_of(word: &str, words: &[&str]) -> bool {
    words.iter().any(|w| word.eq_ignore_ascii_case(w))
}

/// The cue ending at `end` closes its clause: nothing follows it on the line
/// but punctuation or another cue ("what is it for question mark").
fn ends_clause(tokens: &[Token<'_>], end: usize) -> bool {
    let mut at = end;
    while let Some(Token::Space(s)) = tokens.get(at) {
        if s.contains('\n') {
            return true;
        }
        at += 1;
    }
    match tokens.get(at) {
        None => true,
        Some(Token::Punct(p)) => is_recognizer_mark(p),
        Some(_) => cue_at(tokens, at).is_some(),
    }
}

/// Words that, right before a cue, make it the name of the thing rather than
/// a request for it.
fn makes_cue_a_noun(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().replace('’', "'").as_str(),
        "a" | "an"
            | "the"
            | "this"
            | "that"
            | "these"
            | "those"
            | "my"
            | "your"
            | "his"
            | "her"
            | "its"
            | "our"
            | "their"
            | "each"
            | "every"
            | "any"
            | "some"
            | "no"
            | "another"
            | "one"
            | "first"
            | "second"
            | "third"
            | "next"
            | "last"
            | "final"
            | "same"
            | "whole"
            | "entire"
            | "single"
            | "extra"
            | "trailing"
            | "grace"
            | "waiting"
            | "billing"
            | "per"
            | "which"
            | "whose"
            | "missing"
            | "oxford"
            | "trial"
            | "time"
            | "notice"
    )
}
