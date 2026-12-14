use std::borrow::Cow;

use crate::token::Token;

/// One word of the text as the number rules read it: lowercased, with a
/// hyphenated word ("twenty-five") split into its parts.
struct Item {
    token: usize,
    text: String,
    capitalized: bool,
    /// Follows the previous item with only a plain space (or a hyphen)
    /// between, so the two can belong to one spoken number.
    joined: bool,
}

/// What a converted span stands for. Decides when it applies and whether a
/// small neighbour should follow it into digits ("five to 10 minutes").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Count,
    Decimal,
    Percent,
    Money,
    Time,
    Year,
    Ordinal,
    /// A count under ten. Stays a word unless a neighbour agrees.
    Small,
}

struct Conversion {
    /// Item range replaced by `text`.
    start: usize,
    end: usize,
    text: String,
    kind: Kind,
}

/// Phrases that keep their words even though they parse as numbers.
const IDIOMS: &[&[&str]] = &[
    &["twenty", "four", "seven"],
    &["catch", "twenty", "two"],
    &["eleventh", "hour"],
    &["forty", "winks"],
    &["nineteen", "to", "the", "dozen"],
];

const TIME_CONTEXT: &[&str] = &[
    "at", "by", "until", "till", "around", "before", "after", "from", "since",
];

/// Writes spoken numbers as digits where that is how they're normally
/// written: times ("three thirty pm"), years, money, percentages, decimals,
/// counts of ten or more and ordinals from 10th up. Counts under ten stay
/// words ("two people") unless they pair with a converted neighbour ("five
/// to ten minutes"). A count or ordinal opening a sentence, a capitalized
/// number word inside one ("the Ten Commandments") and the idioms above stay
/// as said. A run of number words that doesn't read as one number ("two
/// three four") is left alone.
pub(crate) fn convert(tokens: Vec<Token<'_>>) -> Vec<Token<'_>> {
    let items = items(&tokens);
    let mut conversions = Vec::new();
    let mut i = 0;
    while i < items.len() {
        if !is_number_word(&items[i].text) && items[i].text != "zero" {
            i += 1;
            continue;
        }
        if i > 0 && items[i].joined && is_number_word(&items[i - 1].text) {
            i += 1;
            continue;
        }
        let found = time(&tokens, &items, i)
            .or_else(|| year(&items, i))
            .or_else(|| quantity(&items, i));
        match found {
            Some(conversion) if !runs_on(&items, conversion.end) => {
                i = conversion.end;
                if applies(&tokens, &items, &conversion) {
                    conversions.push(conversion);
                }
            }
            _ => i += 1,
        }
    }
    agree_neighbours(&items, &mut conversions);
    conversions.retain(|c| c.kind != Kind::Small);
    apply(tokens, &items, &conversions)
}

fn items(tokens: &[Token<'_>]) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let Token::Word(word) = token else { continue };
        let joined = index >= 2
            && items.last().is_some_and(|last| last.token + 2 == index)
            && matches!(tokens[index - 1], Token::Space(s) if !s.contains('\n'));
        for (part_index, part) in word.split('-').enumerate() {
            items.push(Item {
                token: index,
                text: part.to_ascii_lowercase().replace('’', "'"),
                capitalized: part.starts_with(char::is_uppercase),
                joined: if part_index == 0 { joined } else { true },
            });
        }
    }
    items
}

fn unit(word: &str) -> Option<u64> {
    Some(match word {
        "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        _ => return None,
    })
}

fn teen(word: &str) -> Option<u64> {
    Some(match word {
        "ten" => 10,
        "eleven" => 11,
        "twelve" => 12,
        "thirteen" => 13,
        "fourteen" => 14,
        "fifteen" => 15,
        "sixteen" => 16,
        "seventeen" => 17,
        "eighteen" => 18,
        "nineteen" => 19,
        _ => return None,
    })
}

fn tens(word: &str) -> Option<u64> {
    Some(match word {
        "twenty" => 20,
        "thirty" => 30,
        "forty" => 40,
        "fifty" => 50,
        "sixty" => 60,
        "seventy" => 70,
        "eighty" => 80,
        "ninety" => 90,
        _ => return None,
    })
}

fn scale(word: &str) -> Option<u64> {
    Some(match word {
        "thousand" => 1_000,
        "million" => 1_000_000,
        "billion" => 1_000_000_000,
        _ => return None,
    })
}

/// Where a word sits in a spoken number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Start,
    Unit,
    Teen,
    Tens,
    Hundred,
    Scale,
    And,
}

fn ordinal(word: &str) -> Option<(u64, Slot)> {
    Some(match word {
        "first" => (1, Slot::Unit),
        "second" => (2, Slot::Unit),
        "third" => (3, Slot::Unit),
        "fourth" => (4, Slot::Unit),
        "fifth" => (5, Slot::Unit),
        "sixth" => (6, Slot::Unit),
        "seventh" => (7, Slot::Unit),
        "eighth" => (8, Slot::Unit),
        "ninth" => (9, Slot::Unit),
        "tenth" => (10, Slot::Teen),
        "eleventh" => (11, Slot::Teen),
        "twelfth" => (12, Slot::Teen),
        "thirteenth" => (13, Slot::Teen),
        "fourteenth" => (14, Slot::Teen),
        "fifteenth" => (15, Slot::Teen),
        "sixteenth" => (16, Slot::Teen),
        "seventeenth" => (17, Slot::Teen),
        "eighteenth" => (18, Slot::Teen),
        "nineteenth" => (19, Slot::Teen),
        "twentieth" => (20, Slot::Tens),
        "thirtieth" => (30, Slot::Tens),
        "fortieth" => (40, Slot::Tens),
        "fiftieth" => (50, Slot::Tens),
        "sixtieth" => (60, Slot::Tens),
        "seventieth" => (70, Slot::Tens),
        "eightieth" => (80, Slot::Tens),
        "ninetieth" => (90, Slot::Tens),
        "hundredth" => (100, Slot::Hundred),
        "thousandth" => (1_000, Slot::Scale),
        "millionth" => (1_000_000, Slot::Scale),
        _ => return None,
    })
}

fn digit(word: &str) -> Option<u64> {
    match word {
        "zero" | "oh" => Some(0),
        _ => unit(word),
    }
}

fn is_number_word(word: &str) -> bool {
    unit(word).is_some()
        || teen(word).is_some()
        || tens(word).is_some()
        || scale(word).is_some()
        || ordinal(word).is_some()
        || word == "hundred"
}

fn word(items: &[Item], at: usize) -> Option<&str> {
    items
        .get(at)
        .filter(|item| item.joined)
        .map(|item| item.text.as_str())
}

/// A number word right after `end` means the run doesn't read as one number.
fn runs_on(items: &[Item], end: usize) -> bool {
    word(items, end).is_some_and(|w| is_number_word(w) || w == "point")
}

struct Cardinal {
    value: u64,
    end: usize,
    ordinal: bool,
    /// The phrase ended on "million" or "billion": "5 million" reads better.
    trailing_scale: Option<(u64, &'static str)>,
}

fn cardinal(items: &[Item], start: usize) -> Option<Cardinal> {
    let (mut total, mut group, mut last, mut previous_scale) = (0u64, 0u64, Slot::Start, u64::MAX);
    let mut k = start;
    let mut is_ordinal = false;
    while let Some(w) = if k == start {
        items.get(k).map(|item| item.text.as_str())
    } else {
        word(items, k)
    } {
        let (value, slot, ends) = if let Some(v) = unit(w) {
            (v, Slot::Unit, false)
        } else if let Some(v) = teen(w) {
            (v, Slot::Teen, false)
        } else if let Some(v) = tens(w) {
            (v, Slot::Tens, false)
        } else if w == "hundred" {
            (100, Slot::Hundred, false)
        } else if let Some(v) = scale(w) {
            (v, Slot::Scale, false)
        } else if w == "and" {
            (0, Slot::And, false)
        } else if let Some((v, slot)) = ordinal(w) {
            (v, slot, true)
        } else {
            break;
        };
        let allowed = match slot {
            Slot::Unit => matches!(
                last,
                Slot::Start | Slot::Tens | Slot::Hundred | Slot::Scale | Slot::And
            ),
            Slot::Teen | Slot::Tens => {
                matches!(last, Slot::Start | Slot::Hundred | Slot::Scale | Slot::And)
            }
            Slot::Hundred => matches!(last, Slot::Unit | Slot::Teen | Slot::Tens) && group < 100,
            Slot::Scale => {
                matches!(last, Slot::Unit | Slot::Teen | Slot::Tens | Slot::Hundred)
                    && value < previous_scale
            }
            Slot::And => {
                matches!(last, Slot::Hundred | Slot::Scale)
                    && word(items, k + 1).is_some_and(|w| unit(w).or(teen(w)).or(tens(w)).is_some())
            }
            Slot::Start => false,
        };
        if !allowed {
            break;
        }
        match slot {
            Slot::Unit | Slot::Teen | Slot::Tens => group += value,
            Slot::Hundred => group *= value,
            Slot::Scale => {
                total += group * value;
                group = 0;
                previous_scale = value;
            }
            Slot::And | Slot::Start => {}
        }
        last = slot;
        k += 1;
        if ends {
            is_ordinal = true;
            break;
        }
    }
    if last == Slot::Start {
        return None;
    }
    let trailing_scale = match items[k - 1].text.as_str() {
        "million" if !is_ordinal => Some((1_000_000, "million")),
        "billion" if !is_ordinal => Some((1_000_000_000, "billion")),
        _ => None,
    };
    Some(Cardinal {
        value: total + group,
        end: k,
        ordinal: is_ordinal,
        trailing_scale,
    })
}

/// "three thirty pm", "seven am", "five o'clock", or "at three thirty".
fn time(tokens: &[Token<'_>], items: &[Item], start: usize) -> Option<Conversion> {
    let hour =
        unit(&items[start].text).or_else(|| teen(&items[start].text).filter(|&h| h <= 12))?;
    let (minutes, end) = match word(items, start + 1) {
        Some("oh") => (Some(digit(word(items, start + 2)?)?), start + 3),
        Some(w) if teen(w).is_some() => (teen(w), start + 2),
        Some(w) if tens(w).is_some_and(|t| t < 60) => match word(items, start + 2).and_then(unit) {
            Some(u) => (Some(tens(w)? + u), start + 3),
            None => (tens(w), start + 2),
        },
        _ => (None, start + 1),
    };
    let o_clock = minutes.is_none() && word(items, start + 1) == Some("o'clock");
    let marked = o_clock || meridiem_after(tokens, items[end - 1].token);
    let after_context =
        start > 0 && items[start].joined && TIME_CONTEXT.contains(&items[start - 1].text.as_str());
    if !(marked || (minutes.is_some() && after_context)) {
        return None;
    }
    let text = match minutes {
        Some(m) => format!("{hour}:{m:02}"),
        None => hour.to_string(),
    };
    Some(Conversion {
        start,
        end,
        text,
        kind: Kind::Time,
    })
}

/// "am", "PM", "a.m." or "p.m." right after the token at `index`.
fn meridiem_after(tokens: &[Token<'_>], index: usize) -> bool {
    if !matches!(tokens.get(index + 1), Some(Token::Space(s)) if !s.contains('\n')) {
        return false;
    }
    match tokens.get(index + 2) {
        Some(Token::Word(w)) => w.eq_ignore_ascii_case("am") || w.eq_ignore_ascii_case("pm"),
        Some(Token::Protected(p)) => p.eq_ignore_ascii_case("a.m") || p.eq_ignore_ascii_case("p.m"),
        _ => false,
    }
}

/// "nineteen eighty four", "twenty twenty six", "twenty oh five",
/// "nineteen hundred".
fn year(items: &[Item], start: usize) -> Option<Conversion> {
    let century = match items[start].text.as_str() {
        "nineteen" => 19,
        "twenty" => 20,
        _ => return None,
    };
    let (rest, end) = match word(items, start + 1)? {
        "hundred" if century == 19 => (0, start + 2),
        "oh" => (digit(word(items, start + 2)?)?, start + 3),
        w if teen(w).is_some() => (teen(w)?, start + 2),
        w if tens(w).is_some() => match word(items, start + 2).and_then(unit) {
            Some(u) => (tens(w)? + u, start + 3),
            None => (tens(w)?, start + 2),
        },
        _ => return None,
    };
    Some(Conversion {
        start,
        end,
        text: (century * 100 + rest).to_string(),
        kind: Kind::Year,
    })
}

/// A cardinal or ordinal with whatever unit follows it.
fn quantity(items: &[Item], start: usize) -> Option<Conversion> {
    if items[start].text == "zero" {
        return decimal(items, start, 0, start + 1);
    }
    let number = cardinal(items, start)?;
    if number.ordinal {
        let compound_second = number.end - start > 1 && items[number.end - 1].text == "second";
        if number.value < 10 || compound_second {
            return None;
        }
        // "a tenth", "one hundredth": fractions, not positions.
        let fraction = (start > 0
            && items[start].joined
            && matches!(items[start - 1].text.as_str(), "a" | "an"))
            || (number.end - start == 2 && unit(&items[start].text).is_some());
        if fraction {
            return None;
        }
        return Some(Conversion {
            start,
            end: number.end,
            text: format!("{}{}", number.value, ordinal_suffix(number.value)),
            kind: Kind::Ordinal,
        });
    }
    if word(items, number.end) == Some("point") {
        return decimal(items, start, number.value, number.end);
    }
    let text = match number.trailing_scale {
        Some((size, name)) if number.value % size == 0 => {
            format!("{} {name}", group_thousands(number.value / size))
        }
        _ => group_thousands(number.value),
    };
    with_unit(items, start, number.end, text, number.value)
}

/// "two point five", "zero point seven five", optionally "million".
fn decimal(items: &[Item], start: usize, whole: u64, point: usize) -> Option<Conversion> {
    if word(items, point) != Some("point") {
        return None;
    }
    let mut end = point + 1;
    let mut text = format!("{whole}.");
    while let Some(d) = word(items, end).and_then(digit) {
        text.push(char::from(b'0' + d as u8));
        end += 1;
    }
    if end == point + 1 {
        return None;
    }
    if let Some(name @ ("million" | "billion")) = word(items, end) {
        text = format!("{text} {name}");
        end += 1;
    }
    let mut conversion = with_unit(items, start, end, text, u64::MAX)?;
    if conversion.kind == Kind::Count {
        conversion.kind = Kind::Decimal;
    }
    Some(conversion)
}

/// Attaches "percent", "dollars" (with cents), "euros" or "cents" when one
/// follows, and decides how a bare count is written.
fn with_unit(
    items: &[Item],
    start: usize,
    end: usize,
    number: String,
    value: u64,
) -> Option<Conversion> {
    let conversion = |end, text, kind| {
        Some(Conversion {
            start,
            end,
            text,
            kind,
        })
    };
    match word(items, end) {
        Some("percent") => conversion(end + 1, format!("{number}%"), Kind::Percent),
        Some("per") if word(items, end + 1) == Some("cent") => {
            conversion(end + 2, format!("{number}%"), Kind::Percent)
        }
        Some("dollars" | "dollar") => {
            let (cents, end) = cents_after(items, end + 1).unwrap_or((None, end + 1));
            let text = match cents {
                Some(c) if !number.contains([' ', '.']) => format!("${number}.{c:02}"),
                _ => format!("${number}"),
            };
            conversion(end, text, Kind::Money)
        }
        Some("euros" | "euro") => conversion(end + 1, format!("€{number}"), Kind::Money),
        Some("cents" | "cent") => conversion(end, number, Kind::Money),
        _ if value < 10 => conversion(end, number, Kind::Small),
        _ => conversion(end, number, Kind::Count),
    }
}

/// "and fifty cents", "fifty cents", or a bare "fifty" after "dollars".
fn cents_after(items: &[Item], start: usize) -> Option<(Option<u64>, usize)> {
    let and = word(items, start) == Some("and");
    let at = if and { start + 1 } else { start };
    word(items, at)?;
    let cents = cardinal(items, at).filter(|c| !c.ordinal && (1..100).contains(&c.value))?;
    match word(items, cents.end) {
        Some("cents" | "cent") => Some((Some(cents.value), cents.end + 1)),
        _ if !and => Some((Some(cents.value), cents.end)),
        _ => None,
    }
}

fn ordinal_suffix(value: u64) -> &'static str {
    match (value % 100, value % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    }
}

/// Four-digit numbers stay ungrouped so they read like years; from 10,000
/// up, commas group the thousands.
fn group_thousands(value: u64) -> String {
    let digits = value.to_string();
    if value < 10_000 {
        return digits;
    }
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, c) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn applies(tokens: &[Token<'_>], items: &[Item], conversion: &Conversion) -> bool {
    let (start, end) = (conversion.start, conversion.end);
    let whole_words = (start == 0 || items[start - 1].token != items[start].token)
        && (end == items.len() || items[end].token != items[end - 1].token);
    if !whole_words || in_idiom(items, start, end) {
        return false;
    }
    let opens_sentence = sentence_start(tokens, items, start);
    let spelled_out_at_start =
        matches!(conversion.kind, Kind::Count | Kind::Decimal | Kind::Ordinal);
    if opens_sentence && spelled_out_at_start {
        return false;
    }
    // A capital inside the phrase marks a name or title: "the Ten
    // Commandments", "Nineteen Eighty-Four".
    !items[start..end]
        .iter()
        .enumerate()
        .any(|(k, item)| item.capitalized && !(k == 0 && opens_sentence))
}

fn sentence_start(tokens: &[Token<'_>], items: &[Item], start: usize) -> bool {
    tokens[..items[start].token]
        .iter()
        .rev()
        .find(|t| !matches!(t, Token::Space(_)))
        .is_none_or(Token::ends_sentence)
}

fn in_idiom(items: &[Item], start: usize, end: usize) -> bool {
    IDIOMS.iter().any(|idiom| {
        (start.saturating_sub(idiom.len())..end).any(|from| {
            from + idiom.len() > start
                && idiom.iter().enumerate().all(|(k, w)| {
                    items
                        .get(from + k)
                        .is_some_and(|item| item.text == *w && (k == 0 || item.joined))
                })
        })
    })
}

/// "five to ten minutes" becomes "5 to 10 minutes": a small count joined by
/// "to", "or", "and" or "through" to a converted count, decimal or
/// percentage follows it into digits.
fn agree_neighbours(items: &[Item], conversions: &mut [Conversion]) {
    let agrees = |kind| matches!(kind, Kind::Count | Kind::Decimal | Kind::Percent);
    let linked = |left_end: usize, right_start: usize| {
        right_start == left_end + 1
            && items[right_start].joined
            && word(items, left_end).is_some_and(|w| matches!(w, "to" | "or" | "and" | "through"))
    };
    for index in 0..conversions.len() {
        if conversions[index].kind != Kind::Small {
            continue;
        }
        let small = &conversions[index];
        let before = index
            .checked_sub(1)
            .map(|p| &conversions[p])
            .is_some_and(|c| agrees(c.kind) && linked(c.end, small.start));
        let after = conversions
            .get(index + 1)
            .is_some_and(|c| agrees(c.kind) && linked(small.end, c.start));
        if before || after {
            conversions[index].kind = Kind::Count;
        }
    }
}

fn apply<'a>(tokens: Vec<Token<'a>>, items: &[Item], conversions: &[Conversion]) -> Vec<Token<'a>> {
    if conversions.is_empty() {
        return tokens;
    }
    let mut out = Vec::with_capacity(tokens.len());
    let mut next = conversions.iter().peekable();
    let mut index = 0;
    while index < tokens.len() {
        match next.peek() {
            Some(c) if items[c.start].token == index => {
                out.push(Token::Word(Cow::Owned(c.text.clone())));
                index = items[c.end - 1].token + 1;
                next.next();
            }
            _ => {
                out.push(tokens[index].clone());
                index += 1;
            }
        }
    }
    out
}
