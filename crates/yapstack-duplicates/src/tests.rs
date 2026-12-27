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
        let heard = "We should move the launch to the second week of may.";
        let found = in_a_call(line(10.0 + offset, 4.0, heard), line(10.0, 4.0, LONG));
        assert_eq!((found.verdict, found.share), (Copy, 1.0), "{offset}");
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
    let mic = system.map(|l| line(l.start + 0.1, l.duration, l.text));
    assert_eq!(verdicts(&mic, &system), [Copy, NotCopy, Copy]);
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
    let parts = |at: f64| {
        [
            line(at, 2.6, "We should move the launch to May."),
            line(at + 2.7, 2.6, "And tell the others about it today."),
        ]
    };
    let whole = [line(0.1, 5.2, both)];
    assert_eq!(verdicts(&whole, &parts(0.0)), [Copy]);
    assert_eq!(verdicts(&parts(0.2), &whole), [Copy, Copy]);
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

const THIRTY: &str = "so what I would like us to do before the end of this quarter is finish the \
    new onboarding flow and then have the whole team look at the numbers together on Friday morning";

/// `THIRTY` as the microphone heard it, its last words replaced by `end`.
fn talked_over(end: &str) -> String {
    let mut words: Vec<&str> = THIRTY.split_whitespace().collect();
    words.truncate(words.len() - end.split_whitespace().count());
    format!("{} {end}", words.join(" "))
}

fn against(mic: &str, system: &str) -> LineMatch {
    let duration = system.split_whitespace().count().max(10) as f64 * 0.35;
    in_a_call(line(0.1, duration, mic), line(0.0, duration, system))
}

/// The result for `mic` in a session with two ordinary copies later on.
fn in_a_call(mic: Line, system: Line) -> LineMatch {
    let rest = |by: f64| {
        [
            line(100.0 + by, 4.0, CALL[1]),
            line(110.0 + by, 4.0, CALL[2]),
        ]
    };
    let (mic, system) = (
        [&[mic][..], &rest(0.07)].concat(),
        [&[system][..], &rest(0.0)].concat(),
    );
    match_lines(&mic, &system, &Settings::default())[0]
}

#[test]
fn words_said_over_the_end_of_a_line_are_the_users() {
    for end in ["no I disagree", "yes agreed", "no", "yes", "not"] {
        let found = against(&talked_over(end), THIRTY);
        assert!(found.share > 0.85, "{end}: {found:?}");
        assert_eq!(found.verdict, Partial, "{end}");
    }
}

#[test]
fn words_said_over_the_start_or_middle_are_the_users() {
    let start = THIRTY.replacen("so what I", "no wait I", 1);
    assert_eq!(against(&start, THIRTY).verdict, Partial);
    let one = THIRTY.replacen("so what", "no what", 1);
    assert_eq!(against(&one, THIRTY).verdict, Partial);
    let middle = THIRTY.replacen("onboarding flow", "sorry when", 1);
    assert_eq!(against(&middle, THIRTY).verdict, Partial);
    // One word heard nearly the same doesn't cover for the one next to it.
    let beside = THIRTY.replacen("Friday morning", "Fridays no", 1);
    assert_eq!(against(&beside, THIRTY).verdict, Partial);
}

#[test]
fn words_followed_by_more_system_audio_are_still_the_users() {
    let mic = talked_over("no I disagree");
    let system = [
        line(0.0, 10.0, THIRTY),
        line(10.1, 4.0, "and after that we can plan the next one"),
    ];
    assert_eq!(verdicts(&[line(0.1, 10.0, &mic)], &system), [Partial]);
}

#[test]
fn the_same_speech_recognised_differently_is_still_a_copy() {
    for (mic, system) in [
        (
            "we're gonna need about fifteen people for the workshops next week",
            "we are going to need about 15 people for the workshop next week",
        ),
        (
            "the data base has twenty five tables and it's growing every single day",
            "the database has 25 tables and it is growing every single day",
        ),
        (
            "okay I don't think that the customers will notice it",
            "ok I do not think that the customer will notice it",
        ),
        // A different word in the middle is the recogniser's mistake.
        (
            "we should move the lunch and then ask what everyone thinks of it today",
            "we should move the launch and then ask what anyone thinks of it today",
        ),
    ] {
        assert_eq!(against(mic, system).verdict, Copy, "{mic}");
        assert_eq!(against(system, mic).verdict, Copy, "{system}");
    }
}

#[test]
fn small_words_that_change_the_meaning_are_not_recogniser_differences() {
    for (mic, system) in [
        (
            "we can do it by the end of next week no",
            "we can do it by the end of next week now",
        ),
        (
            "can't we do it by the end of next week",
            "can we do it by the end of next week",
        ),
        (
            "we can do it by the end of next week 20",
            "we can do it by the end of next week fifteen",
        ),
    ] {
        assert_eq!(against(mic, system).verdict, Partial, "{mic}");
    }
}

#[test]
fn characters_said_over_the_end_are_the_users() {
    let system = "我们下周五下午三点开会讨论发布计划然后再决定预算";
    assert_eq!(
        against("我们下周五下午三点开会讨论发布计划然后再不同意", system).verdict,
        Partial
    );
    assert_eq!(
        against("我们下周五下午三点开会讨论发步计划然后再决定预算", system).verdict,
        Copy
    );
}

const CALL: [&str; 6] = [
    LONG,
    "and then we can tell the others about it",
    "the pricing page will be ready by then",
    "can you send the new plan to everyone today",
    "I will ask the design team for the pictures",
    "so let us meet again on Thursday at three",
];

/// `CALL` on both tracks, the microphone's line `delays[i]` after the system's.
fn call(delays: [f64; 6]) -> Vec<Verdict> {
    let at = |i: usize| i as f64 * 6.0 + 2.0;
    let system: Vec<Line> = (0..6).map(|i| line(at(i), 4.0, CALL[i])).collect();
    let mic: Vec<Line> = (0..6)
        .map(|i| line(at(i) + delays[i], 4.0, CALL[i]))
        .collect();
    verdicts(&mic, &system)
}

/// A call that sends the user's own voice back: their line is the original.
#[test]
fn the_users_voice_coming_back_is_not_a_copy() {
    for delay in [0.2, 0.4, 0.8] {
        assert_eq!(call([-delay; 6]), [NotCopy; 6], "{delay}");
    }
    assert_eq!(call([-0.2, -0.8, -0.4, 0.1, -0.6, -0.3]), [NotCopy; 6]);
}

/// It can come back within a few hundredths of a second, and line starts are a
/// little out as well.
#[test]
fn a_voice_that_comes_back_almost_at_once_is_not_a_copy() {
    for delay in [0.01, 0.02, 0.035] {
        assert_eq!(call([-delay; 6]), [NotCopy; 6], "{delay}");
    }
    assert_eq!(call([-0.02, 0.09, -0.12, 0.04, -0.03, -0.06]), [NotCopy; 6]);
}

/// The returned lines are shorter here, so words guessed from the length of a line
/// seem to come after the call's. Where the lines start shows otherwise.
#[test]
fn a_returned_voice_is_judged_by_where_lines_start() {
    let at = |i: usize| i as f64 * 6.0 + 2.0;
    let mic: Vec<Line> = (0..6).map(|i| line(at(i), 4.0, CALL[i])).collect();
    let system: Vec<Line> = (0..6).map(|i| line(at(i) - 0.02, 3.8, CALL[i])).collect();
    assert_eq!(verdicts(&mic, &system), [NotCopy; 6]);
}

/// Copies this early look the same as a returned voice, so they are left visible.
#[test]
fn copies_heard_almost_at_once_are_left_visible() {
    assert_eq!(call([0.01; 6]), [NotCopy; 6]);
    assert_eq!(call([0.02, -0.09, 0.12, -0.04, 0.03, 0.02]), [NotCopy; 6]);
    assert_eq!(call([0.05; 6]), [Copy; 6]);
}

/// Every microphone line begins partway through one of the system's.
#[test]
fn a_session_without_line_starts_to_compare_has_no_copies() {
    let at = |i: usize| i as f64 * 6.0 + 2.0;
    let mic: Vec<Line> = (0..6).map(|i| line(at(i) + 0.5, 3.6, CALL[i])).collect();
    let whole: Vec<String> = CALL.iter().map(|text| format!("well {text}")).collect();
    let system: Vec<Line> = (0..6).map(|i| line(at(i), 4.0, &whole[i])).collect();
    assert_eq!(verdicts(&mic, &system), [NotCopy; 6]);
}

/// Recognisers place the same speech a little differently, so single lines of a
/// real copy can seem to come first.
#[test]
fn one_early_line_does_not_make_the_session_the_users() {
    assert_eq!(call([-0.31, 0.07, 0.5, 0.1, -0.1, 0.07]), [Copy; 6]);
}

#[test]
fn a_line_clearly_before_its_match_stays_in_any_session() {
    let found = call([0.1, 0.07, -0.7, 0.1, 0.2, 0.07]);
    assert_eq!(found, [Copy, Copy, NotCopy, Copy, Copy, Copy]);
}

/// The system audio may have said the opposite of the user at the same moment.
#[test]
fn a_yes_or_no_is_never_misheard() {
    for (mic, system) in [
        (
            "I think we should do that before the release goes out",
            "I think we should not that before the release goes out",
        ),
        (
            "I think we should not that before the release goes out",
            "I think we should do that before the release goes out",
        ),
        (
            "well we always yeah ship it after the canary has passed",
            "well we always just ship it after the canary has passed",
        ),
        (
            "well we always nope ship it after the canary has passed",
            "well we always just ship it after the canary has passed",
        ),
        (
            "we can ship the new build before the canary has passed",
            "we can't ship the new build before the canary has passed",
        ),
        (
            "we have never shipped a build before the canary has passed",
            "we have ever shipped a build before the canary has passed",
        ),
        (
            "I think they don't want a new plan for the next quarter",
            "I think they donut want a new plan for the next quarter",
        ),
        (
            "the plan is none before the end of this quarter I think",
            "the plan is done before the end of this quarter I think",
        ),
    ] {
        let found = against(mic, system);
        assert!(found.share >= 0.85, "{mic}: {found:?}");
        assert_eq!(found.verdict, Partial, "{mic}");
    }
    assert_eq!(
        against(
            "I think they don't want a new plan for next quarter",
            "I think they do not want a new plan for next quarter"
        )
        .verdict,
        Copy
    );
}
