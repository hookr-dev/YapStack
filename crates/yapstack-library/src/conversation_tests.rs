use super::*;
use crate::fixture::Fixture;
use crate::sql::assert_no_full_scan;
use chrono::Utc;
use rusqlite::params;

const WORDS: [&str; 12] = [
    "budget", "launch", "team", "Friday", "plan", "review", "pages", "support", "design", "month",
    "numbers", "agenda",
];

/// `words` words that differ from line to line, so that no line is a copy.
fn say(seed: usize, words: usize) -> String {
    (0..words)
        .map(|i| format!("{}{}", WORDS[(seed + i) % WORDS.len()], seed * 100 + i))
        .collect::<Vec<_>>()
        .join(" ")
}

fn line(fx: &Fixture, session: &str, source: &str, start: f64, seconds: f64, text: &str) -> String {
    let id = format!("{session}-{source}-{start}");
    fx.conn()
        .execute(
            "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
             chunk_duration_seconds) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, session, source, text, start, seconds],
        )
        .unwrap();
    id
}

/// Fills `seconds` of speech from `start` with 10-second lines.
fn speak(fx: &Fixture, session: &str, source: &str, start: f64, seconds: f64) {
    let mut at = 0.0;
    while at < seconds {
        let long = (seconds - at).min(10.0);
        let seed = (start + at) as usize + usize::from(source == "Mic") * 10_000;
        line(fx, session, source, start + at, long, &say(seed, 8));
        at += 10.0;
    }
}

const NOW: &str = "2026-12-02 12:00:00";

fn now() -> DateTime<Utc> {
    parse_db(NOW).unwrap()
}

/// A 20-minute call. You speak for 90 s in all, everyone else for 360:
///
/// | from | who | for | |
/// |---|---|---|---|
/// | 0:00 | others | 300 s | |
/// | 5:00 | you | 40 s | |
/// | 5:41 | you | 20 s | a 1 s pause: the same turn, 61 s long |
/// | 7:00 | you | 1 s | "yeah sure": two words, no turn |
/// | 10:00 | others | 60 s | |
/// | 10:20 | you | 9 s | over them |
/// | 16:40 | you | 20 s | |
fn hand_worked(fx: &Fixture) {
    fx.recorded("call", "Weekly", "2026-12-01 09:00:00", 1200.0);
    speak(fx, "call", "System", 0.0, 300.0);
    speak(fx, "call", "Mic", 300.0, 40.0);
    speak(fx, "call", "Mic", 341.0, 20.0);
    line(fx, "call", "Mic", 420.0, 1.0, "yeah sure");
    speak(fx, "call", "System", 600.0, 60.0);
    line(fx, "call", "Mic", 620.0, 9.0, &say(7, 8));
    speak(fx, "call", "Mic", 1000.0, 20.0);
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6, "{a} is not {b}");
}

fn read(fx: &Fixture, id: &str) -> std::result::Result<Talk, Without> {
    conversation(fx.conn(), id).unwrap()
}

#[test]
fn a_hand_worked_call() {
    let fx = Fixture::new();
    hand_worked(&fx);
    let talk = read(&fx, "call").unwrap();
    close(talk.share, 90.0 / 450.0);
    assert_eq!(talk.times_spoken, 3);
    assert_eq!(talk.parts, [false, true, true, true]);
    close(talk.last_part, 1.0);
    let longest = talk.longest.unwrap();
    close(longest.start, 300.0);
    close(longest.seconds, 61.0);
}

#[test]
fn overlapping_lines_count_once() {
    let fx = Fixture::new();
    hand_worked(&fx);
    line(&fx, "call", "Mic", 1005.0, 10.0, &say(9, 8));
    close(read(&fx, "call").unwrap().share, 90.0 / 450.0);
}

#[test]
fn only_visible_lines_count() {
    let fx = Fixture::new();
    hand_worked(&fx);
    for (n, set) in [
        "deleted_at = datetime('now')",
        "hidden = 1",
        "auto_hidden_by = 'duplicate:1'",
    ]
    .iter()
    .enumerate()
    {
        let id = line(
            &fx,
            "call",
            "Mic",
            1100.0 + n as f64 * 20.0,
            10.0,
            &say(n, 8),
        );
        fx.exec(&format!("UPDATE segments SET {set} WHERE id = '{id}'"));
    }
    close(read(&fx, "call").unwrap().share, 90.0 / 450.0);
    // One the user brought back does count.
    fx.exec("UPDATE segments SET keep_visible = 1 WHERE auto_hidden_by IS NOT NULL");
    close(read(&fx, "call").unwrap().share, 100.0 / 460.0);
}

#[test]
fn an_edit_changes_nothing() {
    let fx = Fixture::new();
    hand_worked(&fx);
    fx.exec(
        "UPDATE segments SET original_text = text, text = 'ok', edited_at = datetime('now') \
         WHERE source = 'Mic' AND audio_offset_seconds >= 1000",
    );
    assert_eq!(read(&fx, "call").unwrap().times_spoken, 3);
}

#[test]
fn the_last_part_is_as_long_as_what_is_left() {
    let fx = Fixture::new();
    hand_worked(&fx);
    let with = |seconds: f64| {
        fx.exec(&format!("UPDATE sessions SET duration_seconds = {seconds}"));
        let talk = read(&fx, "call").unwrap();
        (talk.parts.len(), talk.last_part)
    };
    assert_eq!(with(1350.0), (5, 0.5));
    // Under a minute isn't a part of its own.
    assert_eq!(with(1230.0), (4, 1.1));
}

#[test]
fn a_stretch_ends_at_a_pause_or_when_someone_else_speaks() {
    let run = |start: f64, end: f64| Run {
        start,
        end,
        words: 5,
    };
    let check = |you: &[Run], others: &[Run], start: f64, seconds: f64| {
        let found = longest(you, others).unwrap();
        close(found.start, start);
        close(found.seconds, seconds);
    };
    // A pause of 2 s.
    check(&[run(0.0, 10.0), run(12.0, 30.0)], &[], 12.0, 18.0);
    check(&[run(0.0, 10.0), run(11.9, 30.0)], &[], 0.0, 30.0);
    // "Mm-hm" for half a second, then a second of speech, in the same pause.
    let you = [run(0.0, 10.0), run(11.5, 30.0)];
    check(&you, &[run(10.2, 10.7)], 0.0, 30.0);
    check(&you, &[run(10.2, 11.2)], 11.5, 18.5);
    // Someone talks over the middle, the end and the start.
    let you = [run(0.0, 30.0)];
    check(&you, &[run(10.0, 12.0)], 12.0, 18.0);
    check(&you, &[run(25.0, 40.0)], 0.0, 25.0);
    check(&you, &[run(-5.0, 4.0)], 4.0, 26.0);
    // Two of them, and one that spans two of the user's runs.
    check(&you, &[run(8.0, 10.0), run(20.0, 22.0)], 10.0, 10.0);
    let you = [run(0.0, 10.0), run(11.0, 20.0)];
    check(&you, &[run(7.0, 14.0)], 0.0, 7.0);
    // Talked over throughout.
    assert_eq!(longest(&[run(5.0, 9.0)], &[run(0.0, 20.0)]), None);
}

#[test]
fn sessions_without_stats_say_why() {
    let fx = Fixture::new();
    let new = |id: &str, seconds: f64| fx.recorded(id, id, "2026-12-01 09:00:00", seconds);

    new("silent", 1200.0);
    assert_eq!(read(&fx, "silent"), Err(Without::NothingSaid));

    new("phone", 1200.0);
    line(&fx, "phone", "Mic", 0.0, 1200.0, &say(1, 500));
    assert_eq!(read(&fx, "phone"), Err(Without::OneTrack));

    let source = |id: &str, source: &str| {
        fx.exec(&format!(
            "UPDATE sessions SET source = '{source}' WHERE id = '{id}'"
        ));
    };
    new("you", 1200.0);
    speak(&fx, "you", "Mic", 0.0, 400.0);
    assert_eq!(read(&fx, "you"), Err(Without::NoneFromOthers));
    source("you", "MicOnly");
    assert_eq!(read(&fx, "you"), Err(Without::OnlyYou));

    new("others", 1200.0);
    speak(&fx, "others", "System", 0.0, 400.0);
    assert_eq!(read(&fx, "others"), Err(Without::NoneFromYou));
    source("others", "SystemOnly");
    assert_eq!(read(&fx, "others"), Err(Without::OnlyOthers));

    new("short", 599.0);
    speak(&fx, "short", "System", 0.0, 400.0);
    speak(&fx, "short", "Mic", 400.0, 100.0);
    assert_eq!(read(&fx, "short"), Err(Without::Short));
    fx.exec("UPDATE sessions SET duration_seconds = 600 WHERE id = 'short'");
    close(read(&fx, "short").unwrap().share, 0.2);

    new("quiet", 1200.0);
    speak(&fx, "quiet", "System", 0.0, 200.0);
    speak(&fx, "quiet", "Mic", 400.0, 99.0);
    assert_eq!(read(&fx, "quiet"), Err(Without::LittleSpeech));

    fx.note_only("note", "note", "2026-12-01 09:00:00");
    assert_eq!(read(&fx, "note"), Err(Without::NotRecorded));
    assert_eq!(read(&fx, "missing"), Err(Without::NotRecorded));
    fx.exec("UPDATE sessions SET status = 'recording' WHERE id = 'short'");
    assert_eq!(read(&fx, "short"), Err(Without::NotRecorded));
}

/// A 20-minute call: 400 s from the others, and 200 s of the user's own.
fn call(fx: &Fixture, id: &str, day: &str) {
    fx.recorded(id, id, &format!("{day} 09:00:00"), 1200.0);
    speak(fx, id, "System", 0.0, 400.0);
    speak(fx, id, "Mic", 600.0, 200.0);
}

#[test]
fn copied_lines_leave_no_share_until_they_are_dealt_with() {
    let fx = Fixture::new();
    call(&fx, "call", "2026-12-01");
    // Six lines the speakers played, heard again a little later.
    for n in 0..6 {
        let at = f64::from(n) * 10.0;
        let text = say(at as usize, 8);
        line(&fx, "call", "Mic", at + 0.2, 10.0, &text);
    }
    assert!(
        crate::copied_lines::copied_lines(fx.conn(), "call")
            .unwrap()
            .offered
    );
    assert_eq!(read(&fx, "call"), Err(Without::CopiedLines));

    // Hidden, they don't count.
    fx.exec("UPDATE segments SET auto_hidden_by = 'duplicate:1' WHERE source = 'Mic' AND audio_offset_seconds < 100");
    close(read(&fx, "call").unwrap().share, 200.0 / 600.0);

    // Kept, they are the user's own.
    fx.exec("UPDATE segments SET auto_hidden_by = NULL, keep_visible = 1 WHERE source = 'Mic' AND audio_offset_seconds < 100");
    close(read(&fx, "call").unwrap().share, 260.0 / 660.0);
}

#[test]
fn partly_copied_lines_leave_no_share_when_they_are_many() {
    let fx = Fixture::new();
    call(&fx, "call", "2026-12-01");
    let half = |n: usize| {
        let at = n as f64 * 10.0;
        let copied: Vec<String> = say(n * 10, 8).split(' ').map(String::from).collect();
        let text = format!("{} {}", copied[..4].join(" "), say(500 + n, 4));
        line(&fx, "call", "Mic", at + 0.2, 10.0, &text);
    };
    // 4 lines aren't enough of them.
    (0..4).for_each(half);
    assert!(read(&fx, "call").is_ok());
    (4..8).for_each(half);
    let found = crate::copied_lines::copied_lines(fx.conn(), "call").unwrap();
    assert_eq!((found.offered, found.partly_copied), (false, 8));
    assert_eq!(read(&fx, "call"), Err(Without::CopiesWithoutShare));
    // Nothing to do about it, so the list doesn't name it.
    assert!(calls(fx.conn(), &now()).unwrap().calls.is_empty());
}

#[test]
fn hiding_the_copies_is_only_offered_as_the_way_when_it_is_enough() {
    let fx = Fixture::new();
    call(&fx, "call", "2026-12-01");
    let heard = |n: usize, words: &str| {
        line(&fx, "call", "Mic", n as f64 * 10.0 + 0.2, 10.0, words);
    };
    (0..6).for_each(|n| heard(n, &say(n * 10, 8)));
    assert_eq!(read(&fx, "call"), Err(Without::CopiedLines));
    for n in 10..18 {
        let copied: Vec<String> = say(n * 10, 8).split(' ').map(String::from).collect();
        heard(n, &format!("{} {}", copied[..4].join(" "), say(500 + n, 4)));
    }
    assert_eq!(read(&fx, "call"), Err(Without::CopiesWithoutShare));
}

#[test]
fn hiding_isnt_offered_as_the_way_when_nothing_of_the_users_is_left() {
    let fx = Fixture::new();
    fx.recorded("call", "call", "2026-12-01 09:00:00", 1200.0);
    speak(&fx, "call", "System", 0.0, 400.0);
    for n in 0..6 {
        let at = f64::from(n) * 10.0;
        line(&fx, "call", "Mic", at + 0.2, 10.0, &say(at as usize, 8));
    }
    assert_eq!(read(&fx, "call"), Err(Without::CopiesWithoutShare));
    assert!(calls(fx.conn(), &now()).unwrap().calls.is_empty());
    fx.exec("UPDATE segments SET auto_hidden_by = 'duplicate:1' WHERE source = 'Mic'");
    assert_eq!(read(&fx, "call"), Err(Without::NoneFromYou));
}

#[test]
fn a_call_isnt_part_of_the_usual_it_is_set_against() {
    let fx = Fixture::new();
    for n in 0..10 {
        call(&fx, &format!("c{n}"), &format!("2026-11-{:02}", n + 10));
    }
    let others = |id: &str| usual_in_others(fx.conn(), &now(), id).unwrap();
    assert_eq!(
        others("c3"),
        Usual {
            range: None,
            calls: 9
        }
    );
    assert_eq!(calls(fx.conn(), &now()).unwrap().usual.calls, 10);
    // An eleventh call, all the user's, moves the usual of every call but its own.
    call(&fx, "loud", "2026-11-25");
    speak(&fx, "loud", "Mic", 800.0, 300.0);
    assert_eq!(others("loud").calls, 10);
    assert_eq!(others("loud"), calls_without_loud(&fx));
}

fn calls_without_loud(fx: &Fixture) -> Usual {
    fx.exec("UPDATE sessions SET status = 'recording' WHERE id = 'loud'");
    let usual = calls(fx.conn(), &now()).unwrap().usual;
    fx.exec("UPDATE sessions SET status = 'completed' WHERE id = 'loud'");
    usual
}

#[test]
fn the_usual_range_needs_ten_calls() {
    assert_eq!(usual(&[0.25; 9]), None);
    // Calls that don't vary still get a range: 25% is odds of 1 to 3, and 0.35
    // either side makes 19% and 32%.
    let (low, high) = usual(&[0.25; 10]).unwrap();
    assert_eq!(
        ((low * 100.0).round(), (high * 100.0).round()),
        (19.0, 32.0)
    );
    // Half at 20%, half at 50%: log-odds of -1.386 and 0, so -0.693 in the middle
    // and 0.693 from each, times 1.4826.
    let (low, high) = usual(&[0.2, 0.5].repeat(5)).unwrap();
    assert_eq!(
        ((low * 100.0).round(), (high * 100.0).round()),
        (15.0, 58.0)
    );
}

#[test]
fn calls_lists_four_weeks_and_the_usual_goes_further_back() {
    let fx = Fixture::new();
    // Four weeks from Wednesday 2 December start on Monday 9 November.
    for day in ["2026-12-01", "2026-11-09"] {
        call(&fx, day, day);
    }
    for n in 0..8 {
        let day = format!("2026-10-{:02}", 10 + n);
        call(&fx, &day, &day);
    }
    // Too long ago, too short, and one-sided.
    call(&fx, "old", "2026-08-01");
    call(&fx, "short", "2026-11-20");
    fx.exec("UPDATE sessions SET duration_seconds = 500 WHERE id = 'short'");
    call(&fx, "alone", "2026-11-21");
    fx.exec("DELETE FROM segments WHERE session_id = 'alone' AND source = 'System'");

    let found = calls(fx.conn(), &now()).unwrap();
    let ids: Vec<&str> = found.calls.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["2026-12-01", "2026-11-09"]);
    close(found.calls[0].share.unwrap(), 200.0 / 600.0);
    assert_eq!(found.usual.calls, 10);
    assert!(found.usual.range.is_some());
}

#[test]
fn a_call_with_copied_lines_is_listed_without_a_share() {
    let fx = Fixture::new();
    call(&fx, "call", "2026-12-01");
    for n in 0..6 {
        let at = f64::from(n) * 10.0;
        line(&fx, "call", "Mic", at + 0.2, 10.0, &say(at as usize, 8));
    }
    let found = calls(fx.conn(), &now()).unwrap();
    assert_eq!((found.calls.len(), found.calls[0].share), (1, None));
    assert_eq!(
        found.usual,
        Usual {
            range: None,
            calls: 0
        }
    );
}

#[test]
fn the_usual_covers_the_newest_twenty() {
    let fx = Fixture::new();
    for n in 0..25 {
        call(&fx, &format!("c{n:02}"), &format!("2026-10-{:02}", n + 1));
    }
    assert_eq!(calls(fx.conn(), &now()).unwrap().usual.calls, 20);
}

/// `cargo test --release -p yapstack-library -- --ignored --nocapture calls_timing`
#[test]
#[ignore]
fn calls_timing() {
    let mut seed = 1u64;
    let mut random = |below: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below
    };
    // 1,000 sessions of 250 lines, over a year and then all in four weeks.
    for minutes_apart in [525, 38] {
        let fx = Fixture::new();
        let tx = fx.conn().unchecked_transaction().unwrap();
        for s in 0..1_000 {
            let id = format!("s{s:04}");
            tx.execute(
                "INSERT INTO sessions (id, title, created_at, status, session_type, \
                 duration_seconds) VALUES (?1, 'Call', datetime('now', ?2), 'completed', \
                 'transcription', 1500)",
                params![id, format!("-{} minutes", s * minutes_apart)],
            )
            .unwrap();
            for l in 0..250 {
                // Everyday words repeat across both sides, as they do in a call.
                let text: Vec<String> = (0..15).map(|_| format!("w{}", random(400))).collect();
                tx.execute(
                    "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, \
                     chunk_duration_seconds) VALUES (?1, ?2, ?3, ?4, ?5, 5.5)",
                    params![
                        format!("{id}-{l}"),
                        id,
                        if random(4) == 0 { "Mic" } else { "System" },
                        text.join(" "),
                        l as f64 * 6.0
                    ],
                )
                .unwrap();
            }
        }
        tx.commit().unwrap();
        let time = |what: &str, f: &dyn Fn()| {
            let mut took: Vec<_> = (0..11)
                .map(|_| {
                    let start = std::time::Instant::now();
                    f();
                    start.elapsed()
                })
                .collect();
            let first = took[0];
            took.sort();
            println!(
                "{what}: first {first:?}, median {:?}, slowest {:?}",
                took[5], took[10]
            );
        };
        let found = calls(fx.conn(), &Utc::now()).unwrap();
        println!(
            "{} calls listed, usual of {}",
            found.calls.len(),
            found.usual.calls
        );
        time("calls", &|| drop(calls(fx.conn(), &Utc::now()).unwrap()));
        time("usual in others", &|| {
            usual_in_others(fx.conn(), &Utc::now(), "s0003").unwrap();
        });
        time("one session", &|| {
            drop(conversation(fx.conn(), "s0003").unwrap())
        });
        time("its lines alone", &|| {
            drop(lines(fx.conn(), "s0003").unwrap())
        });
    }
}

#[test]
fn reading_a_session_uses_the_index() {
    let fx = Fixture::new();
    let plan = crate::sql::Sql::new(
        "SELECT id FROM segments WHERE session_id = ? AND deleted_at IS NULL AND hidden = 0 \
         ORDER BY audio_offset_seconds, id",
    )
    .with("s".to_owned())
    .plan(fx.conn());
    assert_no_full_scan(&plan);
}
