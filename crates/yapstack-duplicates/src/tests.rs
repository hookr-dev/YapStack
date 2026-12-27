// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use Verdict::{Copy, NotCopy, Partial};

fn line(start: f64, duration: f64, text: &str) -> Line<'_> {
    Line {
        text,
        start,
        duration,
    }
}

fn verdicts(mic: &[Line], system: &[Line]) -> Vec<Verdict> {
    match_lines(mic, system, &Settings::default())
        .into_iter()
        .map(|m| m.verdict)
        .collect()
}

const LONG: &str = "we should move the launch to the second week of May";

#[test]
fn a_copy_is_found_across_the_usual_delays() {
    for offset in [-0.31, 0.0, 0.07, 0.5] {
        let found = match_lines(
            &[line(
                10.0 + offset,
                4.0,
                "We should move the launch to the second week of may.",
            )],
            &[line(10.0, 4.0, LONG)],
            &Settings::default(),
        );
        assert_eq!((found[0].verdict, found[0].share), (Copy, 1.0), "{offset}");
    }
}

#[test]
fn the_same_words_at_another_time_are_not_a_copy() {
    for offset in [-120.0, -6.0, 6.0, 120.0] {
        assert_eq!(
            verdicts(
                &[line(200.0 + offset, 4.0, LONG)],
                &[line(200.0, 4.0, LONG)]
            ),
            [NotCopy],
            "{offset}"
        );
    }
}

/// "Friday at three?" "Friday at three." The answer comes after the question.
#[test]
fn repeating_what_was_just_said_is_not_a_copy() {
    let system = [
        line(0.0, 4.0, LONG),
        line(5.0, 1.0, "Friday at three?"),
        line(9.0, 4.0, "great I will tell the rest of the team"),
    ];
    let mic = [
        line(0.1, 4.0, LONG),
        line(6.2, 1.0, "Friday at three."),
        line(9.1, 4.0, "great I will tell the rest of the team"),
    ];
    assert_eq!(verdicts(&mic, &system), [Copy, NotCopy, Copy]);

    let asked = [line(0.0, 1.6, "so that is Friday at three?")];
    let answered = [line(1.8, 1.6, "So that is Friday at three.")];
    assert_eq!(verdicts(&answered, &asked), [NotCopy]);
}

#[test]
fn a_short_line_needs_copies_on_both_sides() {
    let system = [
        line(0.0, 4.0, LONG),
        line(5.0, 0.6, "Okay."),
        line(7.0, 4.0, "and then we can tell the others about it"),
    ];
    let inside = [
        line(0.1, 4.0, LONG),
        line(5.1, 0.6, "okay"),
        line(7.1, 4.0, "and then we can tell the others about it"),
    ];
    assert_eq!(verdicts(&inside, &system), [Copy, Copy, Copy]);
    assert_eq!(verdicts(&inside[..2], &system), [Copy, NotCopy]);
    assert_eq!(verdicts(&inside[1..2], &system), [NotCopy]);

    let mut other = inside;
    other[2].text = "let me check my calendar for that week first";
    assert_eq!(verdicts(&other, &system)[1], NotCopy, "own words after it");
}

#[test]
fn a_short_reply_of_ones_own_stays_inside_a_run() {
    let system = [
        line(0.0, 4.0, LONG),
        line(7.0, 4.0, "and then we can tell the others about it"),
    ];
    let mic = [
        line(0.1, 4.0, LONG),
        line(4.5, 0.4, "Yes."),
        line(7.1, 4.0, "and then we can tell the others about it"),
    ];
    assert_eq!(verdicts(&mic, &system), [Copy, NotCopy, Copy]);
}

#[test]
fn a_short_line_far_from_the_copies_around_it_stays() {
    let system = [
        line(0.0, 4.0, LONG),
        line(30.0, 0.6, "Okay."),
        line(60.0, 4.0, LONG),
    ];
    assert_eq!(verdicts(&system, &system), [Copy, NotCopy, Copy]);
}

#[test]
fn a_line_with_words_of_ones_own_is_partly_copied() {
    // The user talks on after the copy.
    let system = [line(0.0, 4.0, LONG)];
    let mic = [line(
        0.1,
        6.5,
        "we should move the launch to the second week of May no wait that is a holiday",
    )];
    let found = match_lines(&mic, &system, &Settings::default())[0];
    assert_eq!(found.verdict, Partial);
    assert!(found.share > 0.3 && found.share < 0.85, "{found:?}");

    // Even one word, when nothing was said in its place.
    let mic = [line(
        0.1,
        4.4,
        "we should move the launch to the second week of May no",
    )];
    let found = match_lines(&mic, &system, &Settings::default())[0];
    assert!(found.share > 0.85, "{found:?}");
    assert_eq!(found.verdict, Partial);
}

#[test]
fn a_word_heard_differently_is_still_a_copy() {
    let mic = [line(
        0.1,
        4.0,
        "we should move the lunch to the second week of May",
    )];
    assert_eq!(verdicts(&mic, &[line(0.0, 4.0, LONG)]), [Copy]);
}

#[test]
fn one_line_can_cover_two_and_two_can_cover_one() {
    let both = "we should move the launch to May and tell the others about it today";
    let parts = [
        line(0.0, 2.6, "We should move the launch to May."),
        line(2.7, 2.6, "And tell the others about it today."),
    ];
    let whole = [line(0.1, 5.2, both)];
    assert_eq!(verdicts(&whole, &parts), [Copy]);
    assert_eq!(verdicts(&parts, &whole), [Copy, Copy]);
}

#[test]
fn headphones_leave_nothing_to_find() {
    let system = [
        line(0.0, 4.0, LONG),
        line(8.0, 3.0, "does that work for everyone here"),
    ];
    let mic = [
        line(4.5, 3.0, "let me check my calendar for that week"),
        line(11.5, 0.5, "Yes."),
    ];
    let found = match_lines(&mic, &system, &Settings::default());
    assert!(found.iter().all(|m| m.verdict == NotCopy), "{found:?}");
    assert!(!Settings::default().worth_offering(&found));
    assert_eq!(verdicts(&mic, &[]), [NotCopy, NotCopy]);
    assert!(verdicts(&[], &system).is_empty());
}

#[test]
fn text_without_spaces_is_compared_by_character() {
    let system = [line(0.0, 3.0, "我们下周五下午三点开会讨论发布计划")];
    assert_eq!(
        verdicts(
            &[line(0.1, 3.0, "我们下周五下午三点开会，讨论发布计划。")],
            &system
        ),
        [Copy]
    );
    assert_eq!(
        verdicts(
            &[line(0.1, 3.0, "好的我先看一下自己的日历再回复你")],
            &system
        ),
        [NotCopy]
    );
    // Six characters are three words: too short to go on its own.
    assert_eq!(
        verdicts(
            &[line(0.1, 1.0, "我们下周五下")],
            &[line(0.1, 1.0, "我们下周五下")]
        ),
        [NotCopy]
    );
    assert_eq!(
        verdicts(
            &[line(0.2, 3.0, "เราจะประชุมกันวันศุกร์หน้าตอนบ่ายสามโมง")],
            &[line(0.0, 3.0, "เราจะประชุมกัน วันศุกร์หน้า ตอนบ่ายสามโมง")]
        ),
        [Copy]
    );
}

#[test]
fn one_line_for_a_whole_recording_is_left_alone() {
    let text = format!("{LONG} ").repeat(200);
    let whole = [line(0.0, 1800.0, &text)];
    assert_eq!(verdicts(&whole, &whole), [NotCopy]);
}

#[test]
fn results_keep_the_order_of_the_lines_given() {
    let system = [line(0.0, 4.0, LONG)];
    let mic = [
        line(20.0, 4.0, "something else entirely from me this time"),
        line(0.1, 4.0, LONG),
        line(30.0, 1.0, "…"),
    ];
    assert_eq!(verdicts(&mic, &system), [NotCopy, Copy, NotCopy]);
}

#[test]
fn a_few_copies_are_not_worth_offering() {
    let result = |verdict| LineMatch {
        verdict,
        share: 1.0,
        words: 5.0,
    };
    let session = |copies, own| {
        let mut all = vec![result(Copy); copies];
        all.extend(vec![result(NotCopy); own]);
        Settings::default().worth_offering(&all)
    };
    assert!(session(5, 5));
    assert!(!session(4, 0), "too few");
    assert!(!session(5, 60), "too small a share");
    assert!(!session(0, 0));
}
