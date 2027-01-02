// SPDX-License-Identifier: AGPL-3.0-only
//! Pairing (CRYPTO_SPEC §15.4): `t` is the approved device that shows the code, `n` the new one
//! that reads it. The scenarios only have stand-ins for the code and the number, see
//! `device.rs`.

use std::time::Duration;

use serde_json::{json, Value};
use yapstack_sync_client::test_support::proxy::{At, Proxy};

use crate::device::wrong_number;
use crate::scenarios::{has, SOON};
use crate::world::{ensure, entries, own_entry, text, workspace, Account, Dev, Report, World};

pub const T_STATUS: &str = "sync_pair_status";
pub const N_STATUS: &str = "sync_pair_new_status";
const UPLOAD: &str = "PUT /devices/roster";

/// How long [`device`] leaves the question open before it looks.
const BEFORE_YES: Duration = Duration::from_secs(8);

/// Wait until a side of the pairing is at `phase`, and return what its screen gets. Stops early
/// if the pairing does.
pub fn until(w: &mut World, dev: Dev, status: &str, phase: &str) -> Result<Value, String> {
    let mut now = Value::Null;
    w.wait(&format!("{status} says {phase}"), SOON, |w| {
        now = w.on(dev).call(status, json!({}))?;
        if now["phase"] == json!("stopped") && phase != "stopped" {
            return Err(format!(
                "{status} stopped before {phase}: {}",
                now["reason"]
            ));
        }
        Ok(now["phase"] == json!(phase))
    })?;
    Ok(now)
}

/// Up to the question for the number: `n` has read `t`'s code and shows the number. Returns the
/// stand-ins for the code and the number.
pub fn show_number(w: &mut World, t: Dev, n: Dev) -> Result<(String, String), String> {
    w.room_to_pair();
    let shown = w.on(t).call("sync_pair_start", json!({}))?;
    let code = text(&shown, "code")?;
    let read = w
        .on(n)
        .call("sync_pair_read_code", json!({ "text": code }))?;
    ensure(read["relay"] == shown["relay"], || {
        "the screens name two relays".to_string()
    })?;
    w.on(n).call("sync_pair_accept", json!({}))?;
    let number = text(&until(w, n, N_STATUS, "showing")?, "number")?;
    until(w, t, T_STATUS, "comparing")?;
    Ok((code, number))
}

/// From the number typed on `t` to the question on `n`. Returns the new device's fingerprint.
pub fn add(
    w: &mut World,
    t: Dev,
    n: Dev,
    number: &str,
    account: &Account,
) -> Result<String, String> {
    let typed = w
        .on(t)
        .call("sync_pair_compare", json!({ "number": number }))?;
    ensure(typed["phase"] == json!("checking"), || {
        format!("the right number gave {typed}")
    })?;
    let added = w.on(t).call(
        "sync_pair_add_with_password",
        json!({ "password": account.password }),
    )?;
    ensure(added["phase"] == json!("added"), || {
        format!("the device wasn't added: {added}")
    })?;
    until(w, n, N_STATUS, "joined")?;
    w.wait("the approver hears that it is set up", SOON, |w| {
        Ok(w.on(t).call(T_STATUS, json!({}))?["finished"] == json!(true))
    })?;
    text(&added, "fingerprint")
}

/// Yes on `n`, then sync on.
pub fn yes(w: &mut World, n: Dev) -> Result<(), String> {
    w.on(n).call("sync_paired_yes", json!({}))?;
    w.remember_keys(n)?;
    w.enable(n)
}

/// `n` asks with `number`, and is signed out and has nothing of the account.
fn waits_for_yes(w: &mut World, n: Dev, number: &str, note: &str) -> Result<(), String> {
    let question = w.on(n).call("sync_paired_question", json!({}))?;
    ensure(question["number"] == json!(number), || {
        format!("the question is {question}")
    })?;
    let refused = w.on(n).call("sync_enable", json!({}));
    ensure(refused.is_err(), || "sync could be turned on".to_string())?;
    let status = w.on(n).status()?;
    ensure(status["phase"] == json!("disconnected"), || {
        format!("it says {status}")
    })?;
    let found = w.note(n, note)?;
    ensure(found.is_none(), || format!("it has {found:?}"))
}

/// Counts the devices that are signed in to the account.
pub fn signed_in(account: &Account) -> String {
    format!(
        "SELECT count(DISTINCT client_id) FROM refresh_tokens \
         WHERE NOT revoked AND rotated_at IS NULL AND workspace_id = {}",
        workspace(account)
    )
}

/// The list the relay holds: its counter and how many devices are on it.
fn list(w: &World, account: &Account) -> Result<(i64, i64), String> {
    let row = w.given.sql(&format!(
        "SELECT counter, jsonb_array_length(device_list->'devices') FROM device_roster WHERE workspace_id = {}",
        workspace(account)
    ))?;
    row.split_once('|')
        .and_then(|(counter, devices)| Some((counter.parse().ok()?, devices.parse().ok()?)))
        .ok_or_else(|| format!("not a list: {row}"))
}

/// One new list, with one more device than on `before`.
fn one_more(w: &World, account: &Account, before: (i64, i64)) -> Result<(), String> {
    let now = list(w, account)?;
    ensure(now == (before.0 + 1, before.1 + 1), || {
        format!("counter and devices went from {before:?} to {now:?}")
    })
}

/// `t` has the device once, with the number that was compared.
fn listed_once(w: &mut World, t: Dev, fingerprint: &str, number: &str) -> Result<(), String> {
    let mut found = entries(&w.on(t).status()?);
    found.retain(|d| d["fingerprint"] == json!(fingerprint));
    ensure(
        found.len() == 1
            && found[0]["pending"] == json!(false)
            && found[0]["pairedNumber"] == json!(number),
        || format!("it is listed as {found:?}"),
    )
}

fn logs_tell_nothing(w: &mut World, r: &mut Report, devs: &[Dev]) {
    for &dev in devs {
        let checked = w
            .on(dev)
            .log_tells()
            .and_then(|tells| ensure(!tells, || "it holds one of them".to_string()));
        let name = w.on(dev).name.clone();
        r.check(checked, &format!("no code or number in the log of {name}"));
    }
}

/// A wrong number ends a pairing. The next one adds the device, which syncs only after Yes.
pub fn device(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.given.url.clone();
    let mut account = w.account(&url);
    let t = w.first_device("shows the code", &mut account)?;
    let from_t = w.write_note(t, "written before pairing")?;
    let n = w.device("reads the code")?;
    let from_n = w.write_note(n, "already on the new device")?;
    let before = list(w, &account)?;

    let (code, number) = show_number(w, t, n)?;
    let wrong = json!({ "number": wrong_number(&number)? });
    let typed = w.on(t).call("sync_pair_compare", wrong)?;
    r.check(
        ensure(typed["phase"] == json!("stopped"), || {
            format!("it says {typed}")
        }),
        "a wrong number stops the pairing",
    );
    let again = w
        .on(t)
        .call("sync_pair_compare", json!({ "number": number }));
    r.check(
        ensure(again.is_err(), || "it was taken".to_string()),
        "the right number is refused after a wrong one",
    );
    let password = json!({ "password": account.password });
    let added = w.on(t).call("sync_pair_add_with_password", password);
    r.check(
        ensure(added.is_err(), || "it was added".to_string()),
        "the password adds nothing after a wrong number",
    );
    r.check(
        until(w, n, N_STATUS, "stopped").map(|_| ()),
        "the new device stops too",
    );
    let read = w.on(n).call("sync_pair_read_code", json!({ "text": code }));
    r.check(
        ensure(read.is_err(), || "it was read".to_string()),
        "the code can't be used again",
    );
    let now = list(w, &account)?;
    r.check(
        ensure(now == before, || format!("from {before:?} to {now:?}")),
        "the device list is as it was",
    );

    let (_, number) = show_number(w, t, n)?;
    let fingerprint = add(w, t, n, &number, &account)?;
    // Something that signs it in without Yes needn't do so at once.
    std::thread::sleep(BEFORE_YES);
    r.check(
        waits_for_yes(w, n, &number, &from_t),
        "before Yes the new device is signed out and has nothing",
    );
    yes(w, n)?;
    w.settle(&url, &account, &[t, n], SOON)?;
    r.check(
        has(w, n, &from_t, "written before pairing"),
        "after Yes the new device gets the notes",
    );
    r.check(
        has(w, t, &from_n, "already on the new device"),
        "and sends its own",
    );
    r.check(
        one_more(w, &account, before),
        "both tries together left one entry",
    );
    r.check(
        listed_once(w, t, &fingerprint, &number),
        "the number is shown with the device",
    );
    r.check(w.nothing_readable(&url), "the relay holds no readable text");
    logs_tell_nothing(w, r, &[t, n]);
    Ok(())
}

/// The answer to the upload is lost, then the upload itself, which arrives after all when the
/// second one is on its way.
pub fn lost_upload(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.given.url.clone();
    let proxy = Proxy::start(&url)?;
    let mut account = w.account(&proxy.url);
    let t = w.first_device("shows the code", &mut account)?;
    let note = w.write_note(t, "written before pairing")?;

    let before = list(w, &account)?;
    let b = w.device("answer lost")?;
    let (_, number) = show_number(w, t, b)?;
    proxy.lose(UPLOAD, At::Answer);
    let fingerprint = add(w, t, b, &number, &account)?;
    r.check(
        one_more(w, &account, before),
        "one upload adds the device though its answer was lost",
    );
    r.check(
        listed_once(w, t, &fingerprint, &number),
        "it is listed once",
    );
    yes(w, b)?;

    let before = list(w, &account)?;
    let c = w.device("upload late")?;
    let (_, number) = show_number(w, t, c)?;
    let first = proxy.delay(UPLOAD);
    let second = proxy.hold(UPLOAD, At::Request);
    let delivery = std::thread::spawn(move || {
        second.wait(SOON)?;
        // `second` goes on when this ends.
        first.deliver()
    });
    let added = add(w, t, c, &number, &account);
    let delivered = delivery.join().map_err(|_| "the delivery failed")?;
    let fingerprint = added?;
    let status = delivered?;
    r.check(
        ensure(status == 200, || format!("it answered {status}")),
        "the relay takes the late upload",
    );
    r.check(
        one_more(w, &account, before),
        "the late upload adds the device, and the second one nothing",
    );
    r.check(
        listed_once(w, t, &fingerprint, &number),
        "it is listed once",
    );
    yes(w, c)?;

    w.settle(&url, &account, &[t, b, c], SOON)?;
    for (dev, which) in [(b, "the first"), (c, "the second")] {
        r.check(
            has(w, dev, &note, "written before pairing"),
            &format!("{which} new device gets the notes"),
        );
    }
    logs_tell_nothing(w, r, &[t, b, c]);
    Ok(())
}

/// The new device ends while its question waits. After No, another pairing works.
pub fn stopped(w: &mut World, r: &mut Report) -> Result<(), String> {
    let url = w.given.url.clone();
    let mut account = w.account(&url);
    let t = w.first_device("shows the code", &mut account)?;
    let note = w.write_note(t, "written before pairing")?;
    let n = w.device("reads the code")?;
    let signed_in = signed_in(&account);

    let (_, number) = show_number(w, t, n)?;
    let first = add(w, t, n, &number, &account)?;
    w.on(n).kill();
    w.on(n).launch()?;
    r.check(
        waits_for_yes(w, n, &number, &note),
        "the same question is there after a restart, and nothing else",
    );
    let count = w.given.sql(&signed_in)?;
    ensure(count == "2", || format!("{count} devices are signed in"))?;

    w.on(n).call("sync_paired_no", json!({}))?;
    let question = w.on(n).call("sync_paired_question", json!({}))?;
    r.check(
        ensure(question.is_null(), || format!("it is {question}")),
        "No ends the question",
    );
    let count = w.given.sql(&signed_in)?;
    r.check(
        ensure(count == "1", || format!("{count} devices are signed in")),
        "No ends the sign-in at the relay",
    );

    // The device had no id of its own, so No forgot the one made for this pairing: the next one
    // is a new entry (CRYPTO_SPEC §15.4).
    let before = list(w, &account)?;
    let (_, number) = show_number(w, t, n)?;
    let second = add(w, t, n, &number, &account)?;
    r.check(
        ensure(second != first, || "it is the first one".to_string()),
        "the next pairing is under a new id",
    );
    r.check(one_more(w, &account, before), "it adds one entry");
    yes(w, n)?;
    w.settle(&url, &account, &[t, n], SOON)?;
    r.check(
        has(w, n, &note, "written before pairing"),
        "the new device gets the notes",
    );
    r.check(
        listed_once(w, t, &second, &number),
        "its entry has the new number",
    );
    let own = own_entry(&w.on(n).status()?)?;
    r.check(
        ensure(own["fingerprint"] == json!(second), || own.to_string()),
        "the new device is that entry",
    );
    let count = w.given.sql(&signed_in)?;
    r.check(
        ensure(count == "2", || format!("{count} devices are signed in")),
        "of the two entries, only the new one is signed in",
    );
    logs_tell_nothing(w, r, &[t, n]);
    Ok(())
}
