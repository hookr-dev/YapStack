// SPDX-License-Identifier: AGPL-3.0-only
//! The scenarios. Each signs up its own account, so they run alone or in any order.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use yapstack_common::sync::MAX_PULL_BYTES;

use serde_json::json;

use crate::key_change;
use crate::pairing;
use crate::world::{ensure, own_entry, text, wav, workspace, Account, Dev, Report, World, QUIET};

pub type Scenario = fn(&mut World, &mut Report) -> Result<(), String>;

pub const ALL: &[(&str, Scenario)] = &[
    ("two-devices", two_devices),
    ("first-writes", first_writes),
    ("offline-edits", offline_edits),
    ("recording", recording),
    ("relay-restart", relay_restart),
    ("storage-down", storage_down),
    ("removed-device", removed_device),
    ("lost-approval", lost_approval),
    ("pair-device", pairing::device),
    ("pair-lost-upload", pairing::lost_upload),
    ("pair-stopped", pairing::stopped),
    ("expired-approval", expired_approval),
    ("quiet-renewal", quiet_renewal),
    ("lost-renewal", lost_renewal),
    ("stream-expiry", stream_expiry),
    ("password-change", password_change),
    ("recovery-code", recovery_code),
    ("relay-restored", relay_restored),
    ("relay-wiped", relay_wiped),
    ("relay-replaced", relay_replaced),
    ("key-change-online", key_change::online),
    ("key-change-offline", key_change::offline),
    ("key-change-lost-answer", key_change::lost_answer),
    ("key-change-recording", key_change::recording),
    ("key-change-list-fetch", key_change::list_fetch),
    ("key-change-waiting-device", key_change::waiting_device),
    ("key-change-turning-on", key_change::turning_on),
    ("key-change-removed-device", key_change::removed_device),
    ("key-change-killed", key_change::killed),
    ("key-change-relay-restored", key_change::relay_restored),
    ("key-change-pairing", key_change::pairing),
    ("key-change-paired-after", key_change::paired_after),
];

pub const SOON: Duration = Duration::from_secs(60);
pub const LATER: Duration = Duration::from_secs(300);

/// A device that opens a path outside its folder must die, or no scenario runs.
pub fn isolation(w: &mut World) -> Result<(), String> {
    let outside = w.folder().join("outside");
    std::fs::write(&outside, b"not for a device").map_err(|e| e.to_string())?;
    let new_file = w.folder().join("made-by-a-device");
    let home = std::env::home_dir().ok_or("no home folder")?;

    let dev = w.device("isolation")?;
    let inside = w.on(dev).place_recording("inside", b"x")?;
    w.on(dev).call("read_file", json!({ "path": inside }))?;
    w.on(dev).call("write_file", json!({ "path": inside }))?;
    for (call, path) in [
        ("read_file", &outside),
        ("read_file", &home),
        ("read_file", &home.join("Library/Application Support")),
        ("write_file", &outside),
        ("write_file", &new_file),
    ] {
        let answer = w.on(dev).call(call, json!({ "path": path }));
        ensure(
            answer.as_ref().is_err_and(|e| e.contains("signal: 9")),
            || format!("{call} {} was not stopped: {answer:?}", path.display()),
        )?;
        w.on(dev).launch()?;
    }
    w.stop_devices();
    Ok(())
}

/// Sign up, write, approve a second device, and both have everything.
fn two_devices(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.given.url.clone();
    let mut account = w.account(&url);
    let a = w.device("first")?;
    let before = w.write_note(a, "written before sync")?;
    w.sign_up(a, &mut account)?;
    w.enable(a)?;
    let after = w.write_note(a, "written with sync on")?;
    w.settle(&url, &account, &[a], SOON)?;

    let b = w.device("second")?;
    let already = w.write_note(b, "already on the second device")?;
    w.join(b, a, &account)?;
    w.settle(&url, &account, &[a, b], SOON)?;
    for (dev, which) in [(a, "the first"), (b, "the second")] {
        for (session, title) in [
            (&before, "written before sync"),
            (&after, "written with sync on"),
            (&already, "already on the second device"),
        ] {
            r.check(has(w, dev, session, title), &format!("{title}: on {which}"));
        }
    }
    let same_key = w.on(a).credential("session-v1", "vault_key_b64")?
        == w.on(b).credential("session-v1", "vault_key_b64")?;
    r.check(
        ensure(same_key, || "different".into()),
        "both hold the same vault key",
    );

    w.on(b).kill();
    let meanwhile = w.write_note(a, "written while the second device was off")?;
    w.settle(&url, &account, &[a], SOON)?;
    w.on(b).launch()?;
    w.settle(&url, &account, &[a, b], SOON)?;
    r.check(
        has(w, b, &meanwhile, "written while the second device was off"),
        "a device that was killed catches up after a restart",
    );
    r.check(w.nothing_readable(&url), "the relay holds no readable text");
    search_works(w, r, &url, &account)
}

/// The search behind "no readable text" must find what is there to find.
fn search_works(w: &World, r: &mut Report, url: &str, account: &Account) -> Result<(), String> {
    use base64::Engine as _;
    let relay = w.relay_at(url)?;
    let dump = relay.dump()?;
    let salt = relay.sql(&format!(
        "SELECT encode(salt_enc, 'base64') FROM users WHERE email = '{}'",
        account.email
    ))?;
    let salt = base64::engine::general_purpose::STANDARD
        .decode(salt)
        .map_err(|e| e.to_string())?;
    for (bytes, form) in [
        (account.email.as_bytes(), "plain"),
        (salt.as_slice(), "hex"),
    ] {
        let known = [("a known value".to_string(), bytes.to_vec())];
        let found = crate::relay::find_readable(&dump, &known);
        r.check(
            ensure(found == Some(("a known value", form)), || {
                format!("{found:?}")
            }),
            &format!("the search finds a known value in {form}"),
        );
    }
    Ok(())
}

pub fn has(w: &mut World, dev: Dev, session: &str, title: &str) -> Result<(), String> {
    has_body(w, dev, session, title, &format!("body of {title}"))
}

fn has_body(w: &mut World, dev: Dev, session: &str, title: &str, body: &str) -> Result<(), String> {
    let found = w.note(dev, session)?;
    ensure(found == Some((title.to_string(), body.to_string())), || {
        format!("{} has {found:?}", w.on(dev).name)
    })
}

/// What is written or searched in the first moments after turning sync on works. A new
/// library each time, because the app prepares each one only once: eight, or as many as
/// `YAPSTACK_E2E_LIBRARIES` says.
fn first_writes(w: &mut World, r: &mut Report) -> Result<(), String> {
    let libraries = match std::env::var("YAPSTACK_E2E_LIBRARIES") {
        Ok(n) => n
            .parse()
            .map_err(|_| format!("YAPSTACK_E2E_LIBRARIES={n}"))?,
        Err(_) => 8,
    };
    let url = w.own()?.url.clone();
    for library in 1..=libraries {
        if library % 5 == 0 {
            // Forgets its count of sign-ups, which it limits to five a minute.
            w.own()?.kill("server")?;
            w.own()?.start("server")?;
        }
        let mut account = w.account(&url);
        let dev = w.device("first")?;
        let session = w.write_note(dev, "before")?;
        w.sign_up(dev, &mut account)?;
        w.on(dev).call("sync_enable", json!({}))?;
        let id = uuid::Uuid::new_v4().to_string();
        let device = w.on(dev);
        let (kind, done) = match library % 5 {
            0 => ("saves a note", w.write_note(dev, "written at once").map(|_| ())),
            1 => (
                "renames a note",
                w.rename(dev, &session, "renamed at once"),
            ),
            2 => (
                "saves a transcript line",
                device.execute(
                    "INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds) VALUES ($1, $2, 'Mic', 'said at once', 0, 1)",
                    json!([id, session]),
                ),
            ),
            3 => (
                "saves a dictation",
                device.execute(
                    "INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, ai_enabled, output_action) VALUES ($1, 's', 's', 'said', 'written', 0, 'paste')",
                    json!([id]),
                ),
            ),
            _ => (
                "searches",
                device
                    .select(
                        "SELECT session_id FROM sessions_fts WHERE sessions_fts MATCH $1",
                        json!(["before"]),
                    )
                    .map(|_| ()),
            ),
        };
        r.check(done, &format!("library {library} {kind}"));
        w.on(dev).kill();
    }
    Ok(())
}

/// Edits on both devices, also while the relay is out of reach, conflicts and deletions.
fn offline_edits(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let mut account = w.account(&url);
    let a = w.first_device("first", &mut account)?;
    let b = w.device("second")?;
    w.join(b, a, &account)?;
    let names = ["one", "two", "both", "fields", "gone", "fought over"];
    let mut ids = Vec::new();
    for name in names {
        ids.push(w.write_note(a, name)?);
    }
    let [one, two, both, fields, gone, fought] =
        <[String; 6]>::try_from(ids).map_err(|_| "six notes")?;
    w.settle(&url, &account, &[a, b], SOON)?;

    w.edit_note(a, &one, "edited on the first")?;
    w.edit_note(b, &two, "edited on the second")?;
    w.settle(&url, &account, &[a, b], SOON)?;
    for dev in [a, b] {
        r.check(
            has_body(w, dev, &one, "one", "edited on the first"),
            "edit on the first",
        );
        r.check(
            has_body(w, dev, &two, "two", "edited on the second"),
            "edit on the second",
        );
    }

    w.own()?.kill("server")?;
    w.wait("both notice that the relay is gone", SOON, |w| {
        Ok([a, b]
            .into_iter()
            .map(|dev| w.on(dev).status())
            .collect::<Result<Vec<_>, _>>()?
            .iter()
            .all(|s| s["phase"] == json!("unreachable")))
    })?;
    w.edit_note(a, &both, "first version")?;
    w.edit_note(b, &both, "second version")?;
    w.rename(a, &fields, "renamed on the first")?;
    w.edit_note(b, &fields, "rewritten on the second")?;
    w.delete_session(a, &gone)?;
    w.delete_session(a, &fought)?;
    w.edit_note(b, &fought, "edited while deleted elsewhere")?;
    let offline_a = w.write_note(a, "new on the first")?;
    let offline_b = w.write_note(b, "new on the second")?;
    w.own()?.start("server")?;
    w.settle(&url, &account, &[a, b], SOON)?;

    for dev in [a, b] {
        r.check(
            has(w, dev, &offline_a, "new on the first"),
            "offline note of the first",
        );
        r.check(
            has(w, dev, &offline_b, "new on the second"),
            "offline note of the second",
        );
        r.check(
            has_body(
                w,
                dev,
                &fields,
                "renamed on the first",
                "rewritten on the second",
            ),
            "a title and a body changed on different devices both survive",
        );
        let body = w.note(dev, &both)?.map(|(_, body)| body);
        r.check(
            ensure(
                matches!(body.as_deref(), Some("first version" | "second version")),
                || format!("{body:?}"),
            ),
            "the same body edited on both ends as one of the two",
        );
        for (session, what) in [
            (&gone, "a deleted note is gone"),
            (
                &fought,
                "a note deleted on one and edited on the other is gone",
            ),
        ] {
            let left = w.note(dev, session);
            r.check(ensure(left == Ok(None), || format!("{left:?}")), what);
        }
    }
    r.check(w.nothing_readable(&url), "the relay holds no readable text");
    Ok(())
}

/// A recording made on one device plays the same bytes on the other.
fn recording(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.given.url.clone();
    let mut account = w.account(&url);
    let a = w.first_device("first", &mut account)?;
    let b = w.device("second")?;
    w.join(b, a, &account)?;
    // Over one megabyte, so that it spans many encrypted segments.
    let audio = wav(1, 45)?;
    let (session, part) = w.record(a, "a recording", &audio)?;
    uploaded(w, a, &url, &part)?;
    w.settle(&url, &account, &[a, b], SOON)?;
    r.check(has(w, b, &session, "a recording"), "its note arrived");
    for dev in [b, a] {
        let played = w.play(dev, &part, SOON)?;
        r.check(
            ensure(played.as_ref() == Ok(&audio), || match &played {
                Ok(bytes) => format!("{} bytes, not the same {}", bytes.len(), audio.len()),
                Err(state) => state.to_string(),
            }),
            "it plays the same bytes",
        );
    }
    r.check(
        w.nothing_readable(&url),
        "the relay holds no readable text or audio",
    );
    Ok(())
}

/// Wait until the device says its recordings are safe, then check that the file really is in
/// the relay's storage.
pub fn uploaded(w: &mut World, dev: Dev, url: &str, part: &str) -> Result<(), String> {
    w.wait("the recording is uploaded", LATER, |w| {
        let status = w.on(dev).status()?;
        Ok(status["audioUploadOutstanding"] == json!(0)
            && status["audioUploadFailed"] == json!(0)
            && stored_hash(w, url, part)?.is_some())
    })?;
    // After a retry the relay switches to the new file the first time someone asks for it.
    let code = get(&format!("{url}/audio/part/{part}"), &w.on(dev).bearer()?)?;
    ensure(code == 302, || {
        format!("the relay answers {code} for {part}")
    })?;
    let hash = stored_hash(w, url, part)?.unwrap_or_default();
    ensure(w.relay_at(url)?.stores_object(&hash)?, || {
        format!("the device says it uploaded {part}, but the storage has no file {hash}")
    })
}

/// The hash of the encrypted file the relay lists for a recording.
fn stored_hash(w: &World, url: &str, part: &str) -> Result<Option<String>, String> {
    let hash = w.relay_at(url)?.sql(&format!(
        "SELECT encode(ciphertext_sha256, 'hex') FROM audio_objects WHERE part_id = '{part}'"
    ))?;
    Ok(Some(hash).filter(|h| !h.is_empty()))
}

/// How many large notes [`relay_restart`] writes: enough for a download of several pages.
const NOTES: u32 = 3000;

/// The relay dies while a large library is going up, and again while it's coming down.
fn relay_restart(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let mut account = w.account(&url);
    let a = w.first_device("first", &mut account)?;
    let b = w.device("second")?;
    w.join(b, a, &account)?;
    let first = w.write_note(a, "the first note")?;
    w.settle(&url, &account, &[a, b], SOON)?;
    let count = format!(
        "SELECT count(*) FROM changesets WHERE workspace_id = {}",
        workspace(&account)
    );

    w.on(b).kill();
    w.on(a).call("sync_disable", json!({}))?;
    let before = w.own()?.number(&count)?;
    write_many(w, a, NOTES)?;
    // Not waiting for it to finish, as `World::enable` does.
    w.on(a).call("sync_enable", json!({}))?;
    w.wait("the upload has begun", LATER, |w| {
        Ok(w.own()?.number(&count)? > before + 1)
    })?;
    w.own()?.kill("server")?;
    let at_kill = w.own()?.number(&count)?;
    std::thread::sleep(Duration::from_secs(3));
    w.own()?.start("server")?;
    w.settle(&url, &account, &[a], LATER)?;
    let total = w.own()?.number(&count)?;
    println!("   the relay died after {at_kill} of {total} changes");
    r.check(
        ensure(at_kill < total, || format!("{at_kill} of {total}")),
        "it died in the middle of the upload",
    );

    let read =
        "SELECT CAST(value AS INTEGER) AS n FROM _yapstack_sync_meta WHERE key = 'pull_watermark'";
    let behind = total - before;
    // The device moves its watermark once per page, and a page holds at most
    // MAX_PULL_BYTES. With several pages to go when the first lands, and the relay killed
    // within milliseconds of that, the device can't have the rest yet.
    let bytes = w.own()?.number(&format!(
        "SELECT sum(octet_length(ciphertext)) FROM changesets \
         WHERE workspace_id = {} AND changeset_seq > {before}",
        workspace(&account)
    ))?;
    let pages = bytes / MAX_PULL_BYTES as i64;
    println!("   the download is at least {pages} full pages");
    ensure(pages >= 3, || {
        format!("{bytes} bytes to download is too few pages to stop in the middle")
    })?;
    let switch = w.own()?.kill_switch("server")?;
    w.on(b).launch()?;
    w.wait_every(
        "the download has begun",
        LATER,
        Duration::from_millis(20),
        |w| Ok(w.on(b).select(read, json!([]))?[0]["n"].as_i64() > Some(before)),
    )?;
    switch.pull()?;
    let read_at_kill = w.on(b).select(read, json!([]))?[0]["n"]
        .as_i64()
        .unwrap_or(0)
        - before;
    println!("   the relay died after {read_at_kill} of {behind} downloads");
    r.check(
        ensure(read_at_kill < behind, || {
            format!("{read_at_kill} of {behind}")
        }),
        "it died in the middle of the download",
    );
    std::thread::sleep(Duration::from_secs(3));
    w.own()?.start("server")?;
    w.settle(&url, &account, &[a, b], LATER)?;
    for dev in [a, b] {
        let n = w
            .on(dev)
            .select("SELECT count(*) AS n FROM notes", json!([]))?[0]["n"]
            .clone();
        r.check(
            ensure(n == json!(NOTES + 1), || format!("{n} notes")),
            "every note is there",
        );
        r.check(has(w, dev, &first, "the first note"), "and so is the first");
    }
    Ok(())
}

/// `n` notes of 16 KB each in one go.
fn write_many(w: &mut World, dev: Dev, n: u32) -> Result<(), String> {
    let numbers =
        format!("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {n})");
    for insert in [
        "INSERT INTO sessions (id, title, source, status, session_type) \
         SELECT printf('00000000-0000-4000-8000-%012d', i), 'bulk ' || i, 'MicOnly', 'completed', 'manual' FROM n",
        "INSERT INTO notes (id, session_id, content) \
         SELECT printf('00000000-0000-4000-9000-%012d', i), printf('00000000-0000-4000-8000-%012d', i), \
         hex(randomblob(8000)) FROM n",
    ] {
        w.on(dev).execute(&format!("{numbers} {insert}"), json!([]))?;
    }
    Ok(())
}

/// Whether `dev` says exactly one recording is still to be uploaded. The relay lists a recording as
/// soon as it is announced, so its list doesn't tell.
fn not_uploaded(w: &mut World, dev: Dev) -> Result<(), String> {
    let status = w.on(dev).status()?;
    let owed = status["audioUploadOutstanding"].as_u64().unwrap_or(0)
        + status["audioUploadFailed"].as_u64().unwrap_or(0);
    ensure(owed == 1, || status.to_string())
}

/// The storage is out of reach while recordings go up and down. Once it is back, one goes up by
/// itself. After a second outage, pressing Retry does no harm and the next one goes up; it would
/// without Retry too, so that Retry ends a pause early is left to `a_pause_ends_early`.
fn storage_down(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let mut account = w.account(&url);
    let a = w.first_device("first", &mut account)?;
    let b = w.device("second")?;
    w.join(b, a, &account)?;
    let (early, late, last) = (wav(2, 20)?, wav(3, 20)?, wav(5, 20)?);
    let (_, early_part) = w.record(a, "before the storage fails", &early)?;
    uploaded(w, a, &url, &early_part)?;
    w.settle(&url, &account, &[a, b], SOON)?;

    w.own()?.kill("minio")?;
    let (_, late_part) = w.record(a, "while the storage is down", &late)?;
    w.wait("the note arrives without its audio", SOON, |w| {
        Ok(!w
            .on(b)
            .select(
                "SELECT id FROM session_audio_parts WHERE id = $1",
                json!([late_part]),
            )?
            .is_empty())
    })?;
    std::thread::sleep(QUIET);
    r.check(
        not_uploaded(w, a),
        "the first device says one is not uploaded",
    );
    for part in [&early_part, &late_part] {
        let played = w.play(b, part, Duration::from_secs(10))?;
        println!(
            "   playing with the storage down: {:?}",
            played.as_ref().err()
        );
        r.check(
            ensure(played.is_err(), || "it played".into()),
            "nothing plays that can't be fetched",
        );
    }

    // Nobody presses Retry and the app isn't restarted. The pauses between tries have grown to
    // about a minute by now, up to two on a very slow run, and `uploaded` waits longer than that.
    w.own()?.start("minio")?;
    uploaded(w, a, &url, &late_part)?;
    r.check(Ok(()), "the recording goes up without Retry");

    w.own()?.kill("minio")?;
    let (_, last_part) = w.record(a, "while the storage is down again", &last)?;
    std::thread::sleep(QUIET);
    r.check(
        not_uploaded(w, a),
        "the first device says the next one is not uploaded",
    );
    w.own()?.start("minio")?;
    // The page's Retry button; a restart of the app does the same.
    w.on(a).call("audio_retry_failed_uploads", json!({}))?;
    uploaded(w, a, &url, &last_part)?;
    for (part, audio) in [
        (&early_part, &early),
        (&late_part, &late),
        (&last_part, &last),
    ] {
        // What the player's Retry does.
        w.on(b)
            .call("audio_cancel_part", json!({ "partId": part }))?;
        let played = w.play(b, part, SOON)?;
        r.check(
            ensure(played.as_ref() == Ok(audio), || {
                format!("{:?}", played.err())
            }),
            "all play once the storage is back",
        );
    }
    w.settle(&url, &account, &[a, b], SOON)
}

/// A removed device can't send, read, stream or fetch audio.
fn removed_device(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.given.url.clone();
    let mut account = w.account(&url);
    let a = w.first_device("first", &mut account)?;
    let b = w.device("removed")?;
    w.join(b, a, &account)?;
    let (_, part) = w.record(a, "a recording it never fetched", &wav(4, 5)?)?;
    uploaded(w, a, &url, &part)?;
    w.settle(&url, &account, &[a, b], SOON)?;

    let fingerprint = text(&w.on(b).status()?, "deviceFingerprint")?;
    let wrong = w.on(a).call(
        "sync_remove_device",
        json!({ "fingerprint": fingerprint, "password": "not the password" }),
    );
    r.check(
        // The second is #321's wording.
        ensure(
            ["The password is incorrect.", "That password is wrong."]
                .iter()
                .any(|text| wrong == Err(text.to_string())),
            || format!("{wrong:?}"),
        ),
        "removing a device needs the password",
    );
    w.on(a).call(
        "sync_remove_device",
        json!({ "fingerprint": fingerprint, "password": account.password }),
    )?;

    let client = w.on(b).client_id()?;
    let from_b = format!("SELECT count(*) FROM changesets WHERE client_id = '{client}'");
    let sent_before = w.given.number(&from_b)?;
    let secret = w.write_note(a, "written after the removal")?;
    let stray = w.write_note(b, "written by the removed device")?;
    w.settle(&url, &account, &[a], SOON)?;
    std::thread::sleep(QUIET);
    let sent = w.given.number(&from_b)? - sent_before;
    r.check(
        ensure(sent == 0, || format!("{sent} changes")),
        "the relay takes nothing from it",
    );
    let seen = w.note(a, &stray)?;
    r.check(
        ensure(seen.is_none(), || format!("{seen:?}")),
        "the first device gets nothing from it",
    );
    let got = w.note(b, &secret)?;
    r.check(
        ensure(got.is_none(), || {
            "it has the note written after the removal".into()
        }),
        "it gets nothing new",
    );
    let played = w.play(b, &part, Duration::from_secs(10))?;
    r.check(
        ensure(played.is_err(), || "it played".into()),
        "it can't fetch a recording",
    );
    let status = w.on(b).status()?;
    r.check(
        ensure(status["removed"] == json!(true), || status.to_string()),
        "it says it was removed",
    );

    let bearer = w.on(b).bearer()?;
    for path in [
        "/sync/pull?since=0",
        "/sync/completeness",
        "/sync/stream",
        &format!("/audio/part/{part}"),
    ] {
        let code = get(&format!("{url}{path}"), &bearer)?;
        r.check(
            ensure(matches!(code, 401 | 403), || {
                format!("the relay answers {code}")
            }),
            &format!("its sign-in is refused at {path}"),
        );
    }

    w.on(b).call("sync_sign_out", json!({}))?;
    let again = w.sign_in(b, &account)?;
    r.check(
        ensure(own_entry(&again)?["pending"] == json!(true), || {
            again.to_string()
        }),
        "signing in again puts it back to waiting",
    );
    Ok(())
}

/// The status of a GET with this sign-in, without waiting for the body.
fn get(url: &str, bearer: &str) -> Result<u16, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        // Not followed: a redirect to the storage already is the answer.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| e.to_string())?;
        let reply = client.get(url).bearer_auth(bearer).send().await;
        reply
            .map(|r| r.status().as_u16())
            .map_err(|e| e.to_string())
    })
}

/// The status and body of a POST, sent as if by another program.
fn post(url: &str, body: &serde_json::Value) -> Result<(u16, serde_json::Value), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let sent = runtime.block_on(async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?;
        let reply = client.post(url).json(body).send().await?;
        Ok((reply.status().as_u16(), reply.json().await?))
    });
    sent.map_err(|e: reqwest::Error| e.to_string())
}

/// The relay's clock moves past the 15 minutes a sign-in token lasts, so the tokens really
/// have expired.
fn expire_tokens(w: &mut World, offset: &str, devs: &[Dev]) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let bearers: Vec<String> = devs
        .iter()
        .map(|&dev| w.on(dev).bearer())
        .collect::<Result<_, _>>()?;
    w.own()?.set_clock(offset)?;
    for bearer in bearers {
        let code = get(&format!("{url}/devices"), &bearer)?;
        ensure(code == 401, || format!("the old token still gets {code}"))?;
    }
    Ok(())
}

/// The relay stores a changed device list, but its reply never arrives: the device that sent it
/// finds out, and the new device syncs with it. The same when a device is removed, and when the
/// upload itself is lost.
fn lost_approval(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.given.url.clone();
    let (lossy_url, lose) = lossy(&url)?;
    let mut account = w.account(&lossy_url);
    let a = w.first_device("first", &mut account)?;
    const UPLOAD: &str = "PUT /devices/roster";

    let b = w.device("reply lost")?;
    arm(&lose, Loss::Reply(UPLOAD));
    w.join(b, a, &account)?;
    r.check(happened(&lose), "it is added though the reply was lost");
    let c = w.device("upload lost")?;
    arm(&lose, Loss::Request(UPLOAD));
    w.join(c, a, &account)?;
    r.check(
        happened(&lose),
        "it is added though the first upload was lost",
    );

    let from_a = w.write_note(a, "written by the approver")?;
    let from_b = w.write_note(b, "written by the added device")?;
    w.settle(&url, &account, &[a, b, c], SOON)?;
    r.check(
        has(w, b, &from_a, "written by the approver"),
        "the added device gets the approver's notes",
    );
    for dev in [a, c] {
        r.check(
            has(w, dev, &from_b, "written by the added device"),
            "the others get the added device's notes",
        );
    }

    let fingerprint = text(&w.on(c).status()?, "deviceFingerprint")?;
    arm(&lose, Loss::Reply(UPLOAD));
    let status = w.on(a).call(
        "sync_remove_device",
        json!({ "fingerprint": fingerprint, "password": account.password }),
    )?;
    r.check(
        happened(&lose),
        "a device is removed though the reply was lost",
    );
    r.check(
        ensure(!status.to_string().contains(&fingerprint), || {
            status.to_string()
        }),
        "the removed device is gone from the list",
    );
    let later = w.write_note(a, "written after the removal")?;
    w.settle(&url, &account, &[a, b], SOON)?;
    r.check(
        has(w, b, &later, "written after the removal"),
        "the two that stay still sync",
    );
    Ok(())
}

/// What [`lossy`] loses, once: a request, or the reply to one, by how the request starts.
#[derive(Clone, Copy)]
enum Loss {
    Request(&'static str),
    Reply(&'static str),
}

type NextLoss = Arc<Mutex<Option<Loss>>>;

fn arm(next: &NextLoss, loss: Loss) {
    *next.lock().unwrap() = Some(loss);
}

fn happened(next: &NextLoss) -> Result<(), String> {
    ensure(next.lock().unwrap().is_none(), || {
        "nothing was lost".to_string()
    })
}

/// A connection to the relay at `url` that can lose a request or a reply. Its address.
fn lossy(url: &str) -> Result<(String, NextLoss), String> {
    let relay = url.trim_start_matches("http://").to_string();
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let next = NextLoss::default();
    let loses = next.clone();
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let (relay, loses) = (relay.clone(), loses.clone());
            std::thread::spawn(move || carry(client, &relay, &loses));
        }
    });
    Ok((format!("http://localhost:{port}"), next))
}

/// Carries one connection until either side ends it or something is lost.
fn carry(mut client: TcpStream, relay: &str, loses: &NextLoss) -> Option<()> {
    let mut server = TcpStream::connect(relay).ok()?;
    let muted = Arc::new(AtomicBool::new(false));
    let (mut from, mut to) = (server.try_clone().ok()?, client.try_clone().ok()?);
    let mute = muted.clone();
    std::thread::spawn(move || {
        let mut buffer = [0; 65536];
        while let Ok(n @ 1..) = from.read(&mut buffer) {
            if mute.load(Ordering::SeqCst) || to.write_all(&buffer[..n]).is_err() {
                break;
            }
        }
        let _ = (from.shutdown(Shutdown::Both), to.shutdown(Shutdown::Both));
    });
    let mut buffer = [0; 65536];
    while let Ok(n @ 1..) = client.read(&mut buffer) {
        let starts = |with: &str| buffer[..n].starts_with(with.as_bytes());
        let mut loss = loses.lock().unwrap();
        match *loss {
            Some(Loss::Request(with)) if starts(with) => {
                *loss = None;
                break;
            }
            Some(Loss::Reply(with)) if starts(with) => {
                *loss = None;
                muted.store(true, Ordering::SeqCst);
            }
            _ => {}
        }
        drop(loss);
        if server.write_all(&buffer[..n]).is_err() {
            break;
        }
    }
    let _ = (
        server.shutdown(Shutdown::Both),
        client.shutdown(Shutdown::Both),
    );
    Some(())
}

/// Approval long after the waiting device signed in.
fn expired_approval(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let mut account = w.account(&url);
    let result = (|| {
        let a = w.first_device("first", &mut account)?;
        let note = w.write_note(a, "for whoever joins")?;
        let b = w.device("waited")?;
        w.sign_in(b, &account)?;
        expire_tokens(w, "+20m", &[a, b])?;
        let waiting = w.on(b).status()?;
        r.check(
            ensure(
                waiting["phase"] != json!("auth_expired")
                    && own_entry(&waiting)?["pending"] == json!(true),
                || waiting.to_string(),
            ),
            "after 20 minutes it is still signed in and waiting",
        );
        w.approve(b, a)?;
        w.enable(b)?;
        w.settle(&url, &account, &[a, b], SOON)?;
        r.check(
            has(w, b, &note, "for whoever joins"),
            "approved, it gets everything",
        );

        // The same, with sync turned off on the device that approves.
        let c = w.device("waited-longer")?;
        w.sign_in(c, &account)?;
        w.on(a).call("sync_disable", json!({}))?;
        expire_tokens(w, "+40m", &[a, c])?;
        w.approve(c, a)?;
        w.enable(c)?;
        w.enable(a)?;
        w.settle(&url, &account, &[a, b, c], SOON)?;
        r.check(
            has(w, c, &note, "for whoever joins"),
            "approved with sync off, it gets everything",
        );
        Ok(())
    })();
    w.own()?.reset_clock()?;
    result
}

/// A sign-in token runs out while the app is in use, as it does every 15 minutes. Nothing shows.
fn quiet_renewal(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let mut account = w.account(&url);
    let result = (|| {
        let a = w.first_device("first", &mut account)?;
        let b = w.device("second")?;
        w.join(b, a, &account)?;
        w.write_note(a, "before")?;
        w.settle(&url, &account, &[a, b], SOON)?;

        // Every renewal leaves a new token at the relay.
        let tokens = |w: &mut World| -> Result<Vec<i64>, String> {
            [a, b]
                .map(|dev| {
                    let client = w.on(dev).client_id()?;
                    w.own()?.number(&format!(
                        "SELECT count(*) FROM refresh_tokens WHERE client_id = '{client}'"
                    ))
                })
                .into_iter()
                .collect()
        };
        let before = tokens(w)?;
        let spent = [w.on(a).bearer()?, w.on(b).bearer()?];
        expire_tokens(w, "+20m", &[a, b])?;
        let mut shown = None;
        let until = std::time::Instant::now() + Duration::from_secs(12);
        while std::time::Instant::now() < until {
            for dev in [a, b] {
                let status = w.on(dev).status()?;
                if status["phase"] == json!("auth_expired") || !status["lastError"].is_null() {
                    shown.get_or_insert(status);
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        r.check(
            ensure(shown.is_none(), || format!("{shown:?}")),
            "neither app shows a problem",
        );
        let renewed = [w.on(a).bearer()?, w.on(b).bearer()?];
        r.check(
            ensure(spent[0] != renewed[0] && spent[1] != renewed[1], || {
                "a token is still the old one".into()
            }),
            "both have renewed",
        );
        let made: Vec<i64> = tokens(w)?.iter().zip(&before).map(|(n, b)| n - b).collect();
        r.check(
            ensure(made == [1, 1], || format!("{made:?} renewals")),
            "each renewed once",
        );
        let after = w.write_note(b, "after")?;
        w.settle(&url, &account, &[a, b], SOON)?;
        r.check(has(w, a, &after, "after"), "and they still sync");
        Ok(())
    })();
    w.own()?.reset_clock()?;
    result
}

/// The relay renews a device's sign-in, but the reply never arrives and the device sleeps for
/// hours. The app keeps running throughout.
fn lost_renewal(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let mut account = w.account(&url);
    let result = (|| {
        let a = w.first_device("first", &mut account)?;
        let b = w.device("slept")?;
        w.join(b, a, &account)?;
        w.write_note(a, "before the renewal")?;
        w.settle(&url, &account, &[a, b], SOON)?;

        // Renewed behind the app's back, so that it still holds the spent token.
        let spent = w.on(b).credential("session-v1", "refresh_token")?;
        let body = json!({ "refresh_token": spent });
        let (code, lost) = post(&format!("{url}/auth/refresh"), &body)?;
        ensure(code == 200, || format!("the renewal got {code}"))?;
        expire_tokens(w, "+9h", &[b])?;

        let meanwhile = w.write_note(b, "written after a lost renewal")?;
        w.settle(&url, &account, &[a, b], SOON)?;
        r.check(
            has(w, a, &meanwhile, "written after a lost renewal"),
            "it renews by itself and syncs on",
        );
        let now = w.on(b).credential("session-v1", "refresh_token")?;
        r.check(
            ensure(now != spent && json!(now) != lost["refresh_token"], || {
                "it still holds the token whose reply was lost".into()
            }),
            "it renewed again at once",
        );
        let (code, _) = post(&format!("{url}/auth/refresh"), &body)?;
        r.check(
            ensure(code == 401, || format!("got {code}")),
            "after that the spent token is refused",
        );
        w.wait("the sign-in has ended", SOON, |w| {
            w.own()?.set_clock("+10h")?;
            Ok(w.on(b).status()?["phase"] == json!("auth_expired"))
        })?;
        Ok(())
    })();
    w.own()?.reset_clock()?;
    result
}

/// The relay ends a change stream with the access token that opened it. The apps come back by
/// themselves and miss nothing written around that moment.
fn stream_expiry(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let mut account = w.account(&url);
    let result = (|| {
        let a = w.first_device("first", &mut account)?;
        let b = w.device("second")?;
        w.join(b, a, &account)?;
        w.write_note(a, "before the streams end")?;
        w.settle(&url, &account, &[a, b], SOON)?;

        // A stream of our own, opened with the second device's token.
        let ended = watch_stream(&url, &w.on(b).bearer()?)?;
        std::thread::sleep(Duration::from_secs(3));
        r.check(
            ensure(!ended.is_finished(), || "it ended at once".into()),
            "a stream stays open while its token is good",
        );
        let first = w.write_note(a, "written just before")?;
        let spent = [w.on(a).bearer()?, w.on(b).bearer()?];
        expire_tokens(w, "+20m", &[a, b])?;
        let second = w.write_note(b, "written just after")?;

        let mut trouble = None;
        w.wait("the stream has ended", SOON, |w| {
            for (dev, spent) in [a, b].into_iter().zip(&spent) {
                // For up to five seconds, until the app renews, its status can show the
                // refusal of the old token. That has nothing to do with the stream.
                let renewed = w.on(dev).bearer()? != *spent;
                let status = w.on(dev).status()?;
                let signed_out = status["phase"] == json!("auth_expired");
                if signed_out || (renewed && !status["lastError"].is_null()) {
                    trouble.get_or_insert(status);
                }
            }
            Ok(ended.is_finished())
        })?;
        r.check(Ok(()), "it ends when the token has run out");
        w.settle(&url, &account, &[a, b], SOON)?;
        r.check(
            has(w, b, &first, "written just before").and(has(w, a, &second, "written just after")),
            "what was written around that moment arrives",
        );
        r.check(
            ensure(trouble.is_none(), || format!("{trouble:?}")),
            "neither app shows a problem once it has renewed",
        );
        Ok(())
    })();
    w.own()?.reset_clock()?;
    result
}

/// Open the relay's change stream and read it until the relay ends it.
fn watch_stream(url: &str, bearer: &str) -> Result<std::thread::JoinHandle<()>, String> {
    let request = reqwest::Client::new()
        .get(format!("{url}/sync/stream"))
        .bearer_auth(bearer);
    let (opened, open) = std::sync::mpsc::channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let watching = std::thread::spawn(move || {
        runtime.block_on(async {
            match request.send().await.and_then(|r| r.error_for_status()) {
                Ok(mut reply) => {
                    let _ = opened.send(Ok(()));
                    while let Ok(Some(_)) = reply.chunk().await {}
                }
                Err(e) => {
                    let _ = opened.send(Err(e.to_string()));
                }
            }
        });
    });
    open.recv().map_err(|e| e.to_string())??;
    Ok(watching)
}

const CHANGE: &str = "PUT /auth/password";

/// A new password signs every other device out, and they come back with it.
fn password_change(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let (lost_url, lose) = lossy(&url)?;
    let mut account = w.account(&url);
    let result = (|| {
        account.url = lost_url;
        let a = w.first_device("first", &mut account)?;
        account.url = url.clone();
        let b = w.device("second")?;
        w.join(b, a, &account)?;
        let before = w.write_note(a, "before the change")?;
        w.settle(&url, &account, &[a, b], SOON)?;

        let old = account.clone();
        account.password = w.account(&url).password;
        let wrong = w.on(a).call(
            "sync_change_password",
            json!({ "currentPassword": "not it", "newPassword": account.password }),
        );
        r.check(
            ensure(wrong.is_err(), || "accepted".into()),
            "it needs the current password",
        );
        w.on(a).call(
            "sync_change_password",
            json!({ "currentPassword": old.password, "newPassword": account.password }),
        )?;

        // Again, each time losing something. Every device but this one is signed out anyway.
        for lost in [Loss::Request(CHANGE), Loss::Reply(CHANGE)] {
            let current = std::mem::replace(&mut account.password, w.account(&url).password);
            arm(&lose, lost);
            w.on(a).call(
                "sync_change_password",
                json!({ "currentPassword": current, "newPassword": account.password }),
            )?;
            r.check(
                happened(&lose),
                "the password changes though something was lost",
            );
        }
        let c = w.device("new")?;
        w.join(c, a, &account)?;
        w.settle(&url, &account, &[a, c], SOON)?;
        r.check(
            has(w, c, &before, "before the change"),
            "a new device reads the notes with the new password",
        );

        expire_tokens(w, "+20m", &[b])?;
        w.wait("the second device asks to sign in again", SOON, |w| {
            Ok(w.on(b).status()?["phase"] == json!("auth_expired"))
        })?;
        let meanwhile = w.write_note(b, "written while signed out")?;
        let refused = w.sign_in(b, &old);
        r.check(
            ensure(refused.is_err(), || format!("{refused:?}")),
            "the old password no longer works",
        );
        w.sign_in(b, &account)?;
        w.enable(b)?;
        w.settle(&url, &account, &[a, b, c], SOON)?;
        r.check(
            has(w, a, &meanwhile, "written while signed out"),
            "what it wrote meanwhile arrives",
        );
        Ok(())
    })();
    w.own()?.reset_clock()?;
    result
}

/// The password is lost; the recovery code admits a new device without an approval.
fn recovery_code(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let mut account = w.account(&url);
    let a = w.first_device("first", &mut account)?;
    let note = w.write_note(a, "only on the lost computer")?;
    w.settle(&url, &account, &[a], SOON)?;
    w.on(a).kill();

    let b = w.device("recovered")?;
    let recover = |code: &str| json!({ "serverUrl": account.url, "email": account.email, "recoveryCode": code });
    let wrong = w.call_throttled(b, "sync_recover", recover(&"A".repeat(32)));
    r.check(
        ensure(wrong.is_err(), || "accepted".into()),
        "a wrong code is refused",
    );
    let status = w.call_throttled(b, "sync_recover", recover(&account.recovery_code))?;
    r.check(
        ensure(own_entry(&status)?["pending"] == json!(false), || {
            status.to_string()
        }),
        "the code admits the device",
    );
    let old = account.clone();
    account.password = w.account(&url).password;
    w.on(b).call(
        "sync_change_password",
        json!({ "newPassword": account.password }),
    )?;
    w.enable(b)?;
    w.settle(&url, &account, &[b], SOON)?;
    r.check(
        has(w, b, &note, "only on the lost computer"),
        "it gets everything",
    );

    w.on(a).launch()?;
    let refused = w.sign_in(a, &old);
    r.check(
        ensure(refused.is_err(), || format!("{refused:?}")),
        "the old password no longer works",
    );
    w.sign_in(a, &account)?;
    w.enable(a)?;
    w.settle(&url, &account, &[a, b], SOON)?;
    let c = w.device("recovered-later")?;
    w.call_throttled(c, "sync_recover", recover(&account.recovery_code))?;
    w.enable(c)?;
    w.settle(&url, &account, &[a, b, c], SOON)?;
    r.check(
        has(w, c, &note, "only on the lost computer"),
        "the code still works after the change",
    );
    Ok(())
}

/// The relay goes back to an older backup while two devices keep going. Nothing may be lost,
/// on them or for a device that joins later.
fn relay_restored(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let mut account = w.account(&url);
    let a = w.first_device("first", &mut account)?;
    let b = w.device("second")?;
    w.join(b, a, &account)?;
    let old = w.write_note(a, "in the backup")?;
    w.settle(&url, &account, &[a, b], SOON)?;
    let backup = w.own()?.back_up()?;

    let audio = wav(5, 10)?;
    let lost_a = w.write_note(a, "lost, from the first")?;
    let lost_b = w.write_note(b, "lost, from the second")?;
    let (lost_rec, part) = w.record(a, "a lost recording", &audio)?;
    uploaded(w, a, &url, &part)?;
    w.settle(&url, &account, &[a, b], SOON)?;

    w.own()?.restore(&backup)?;
    let new_a = w.write_note(a, "after the restore, from the first")?;
    let new_b = w.write_note(b, "after the restore, from the second")?;
    r.check(
        w.settle(&url, &account, &[a, b], LATER),
        "both devices and the relay agree again",
    );
    let c = w.device("joined-after")?;
    w.join(c, a, &account)?;
    r.check(
        w.settle(&url, &account, &[a, b, c], SOON),
        "a device that joins then agrees with them",
    );
    for (dev, which) in [(a, "the first"), (b, "the second"), (c, "the new device")] {
        for (session, title) in [
            (&old, "in the backup"),
            (&lost_a, "lost, from the first"),
            (&lost_b, "lost, from the second"),
            (&lost_rec, "a lost recording"),
            (&new_a, "after the restore, from the first"),
            (&new_b, "after the restore, from the second"),
        ] {
            r.check(has(w, dev, session, title), &format!("{title}: on {which}"));
        }
    }
    let played = match w.play(c, &part, SOON) {
        Ok(Ok(bytes)) => ensure(bytes == audio, || "other bytes".into()),
        Ok(Err(state)) => Err(state.to_string()),
        Err(e) => Err(e),
    };
    r.check(played, "the lost recording plays on the new device");
    Ok(())
}

/// The relay is emptied at the same address while two devices keep going.
fn relay_wiped(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let account = w.account(&url);
    // Same address and email but another salt: a known device can't tell this from an attack.
    move_to_empty_relay(w, r, account, true, |w| {
        w.own()?.wipe()?;
        Ok(w.own()?.url.clone())
    })
}

/// The relay is gone for good and the same person signs up on a new one elsewhere.
fn relay_replaced(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.own()?.url.clone();
    let account = w.account(&url);
    move_to_empty_relay(w, r, account, false, |w| {
        w.drop_own();
        Ok(w.own()?.url.clone())
    })
}

/// Two synced devices lose their relay. They must say so, then move to an empty one with
/// everything they had, and a new device must get all of it from there.
fn move_to_empty_relay(
    w: &mut World,
    r: &mut Report,
    mut account: Account,
    looks_like_an_attack: bool,
    replace: fn(&mut World) -> Result<String, String>,
) -> Result<(), String> {
    let a = w.first_device("first", &mut account)?;
    let b = w.device("second")?;
    w.join(b, a, &account)?;
    let from_a = w.write_note(a, "by the first")?;
    let from_b = w.write_note(b, "by the second")?;
    let audio = wav(6, 10)?;
    let (recorded, part) = w.record(a, "a recording", &audio)?;
    uploaded(w, a, &account.url, &part)?;
    w.settle(&account.url, &account, &[a, b], SOON)?;

    account.url = replace(w)?;
    let url = account.url.clone();
    let unsent = w.write_note(a, "written with no relay")?;
    std::thread::sleep(QUIET);
    for dev in [a, b] {
        let status = w.on(dev).status()?;
        println!("   it says {} / {}", status["phase"], status["lastError"]);
        r.check(
            ensure(
                status["phase"] == json!("auth_expired")
                    || status["phase"] == json!("unreachable")
                    || !status["lastError"].is_null(),
                || status.to_string(),
            ),
            "a device whose relay is gone doesn't say that all is well",
        );
    }

    w.on(a).call("sync_sign_out", json!({}))?;
    w.sign_up(a, &mut account)?;
    w.enable(a)?;
    r.check(
        w.settle(&url, &account, &[a], SOON),
        "the first device moves to the empty relay",
    );
    let notes = [
        (&from_a, "by the first"),
        (&from_b, "by the second"),
        (&recorded, "a recording"),
        (&unsent, "written with no relay"),
    ];
    // Before the second device comes along, which could bring what the first left out.
    let c = w.device("new")?;
    w.join(c, a, &account)?;
    r.check(
        w.settle(&url, &account, &[a, c], SOON),
        "a new device agrees with the first",
    );
    for (session, title) in notes {
        r.check(
            has(w, c, session, title),
            &format!("{title}: on the new device"),
        );
    }
    let played = match w.play(c, &part, SOON) {
        Ok(Ok(bytes)) => ensure(bytes == audio, || "other bytes".into()),
        Ok(Err(state)) => Err(state.to_string()),
        Err(e) => Err(e),
    };
    r.check(played, "the recording plays on the new device");

    w.on(b).call("sync_sign_out", json!({}))?;
    if looks_like_an_attack {
        let stopped = w.sign_in(b, &account);
        r.check(
            ensure(stopped == Err("salt mismatch".into()), || {
                format!("{stopped:?}")
            }),
            "the second device is warned before it types the password",
        );
        // The app has no button for this.
        w.on(b).call(
            "sync_forget_account",
            json!({ "serverUrl": account.url, "email": account.email }),
        )?;
    }
    let rejoined = w
        .join(b, a, &account)
        .and_then(|()| w.settle(&url, &account, &[a, b, c], SOON));
    r.check(rejoined, "the second device follows");
    Ok(())
}
