// SPDX-License-Identifier: AGPL-3.0-only
//! The account's key changes while the real app runs (CRYPTO_SPEC §16, build step 6).
//!
//! No app can change the key before step 7, so a test client does it. The relay lets it only when
//! every device reports level 2. The app doesn't claim that level yet, so each device is behind a
//! proxy that says it.
//!
//! [`WAITING`] is what the app can't do yet. It isn't part of a normal run: name a scenario there,
//! or `key-change`. Once the app can, move it to `scenarios::ALL`.

use std::time::Duration;

use serde_json::json;
use yapstack_common::sync::SYNC_CAPABILITY_HEADER;
use yapstack_sync_client::pairing_staged::{OFFLINE, PAIR_AGAIN, SIGN_IN_AGAIN};
use yapstack_sync_client::test_support::proxy::{At, Proxy};
use yapstack_sync_client::test_support::test_device::TestDevice;

use crate::pairing::{add, show_number, signed_in, until, yes, N_STATUS};
use crate::scenarios::{has, uploaded, Scenario, LATER, SOON};
use crate::world::{ensure, text, wav, workspace, Account, Dev, Report, World, QUIET};

/// Following in the audio lane, which has its own copy of the key.
pub const WAITING: &[(&str, Scenario)] = &[("key-change-recording", recording)];

/// Level 2 says that the app follows a key change (CRYPTO_SPEC §16.11), so no build may claim it
/// while a scenario still waits here. This breaks the build, which CI does.
const _: () = assert!(
    yapstack_sync::SYNC_CAPABILITY_LEVEL < 2 || WAITING.is_empty(),
    "move the key-change scenarios to scenarios::ALL before the app claims level 2"
);

/// The test client, an approved device of the account.
struct Client {
    device: TestDevice,
    runtime: tokio::runtime::Runtime,
}

impl Client {
    fn join(w: &mut World, relay: &str, approver: Dev, account: &Account) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        // The relay limits the sign-ins of this computer, as in `World::call_throttled`.
        let mut tries = 0;
        let device = loop {
            let sign_in = TestDevice::sign_in(relay, &account.email, &account.password);
            match runtime.block_on(sign_in) {
                Err(e) if e.starts_with("relay error 429") && tries < 30 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_secs(5));
                }
                other => break other?,
            }
        };
        let fingerprint = device.fingerprint()?;
        let listed = json!(fingerprint);
        w.wait("the approver sees the test client", QUIET, |w| {
            Ok(crate::world::entries(&w.on(approver).status()?)
                .iter()
                .any(|d| d["fingerprint"] == listed))
        })?;
        w.on(approver)
            .call("sync_approve_device", json!({ "fingerprint": fingerprint }))?;
        Ok(Self { device, runtime })
    }

    fn shares_its_key(&self, w: &mut World, dev: Dev) -> Result<bool, String> {
        let session = &self.device.session;
        Ok(w.on(dev).status()?["vaultKeyEpoch"] == json!(session.epoch)
            && w.on(dev).credential("session-v1", "vault_key_b64")? == session.vault_key_b64)
    }

    /// The relay allows 10 a minute.
    fn change_key(&mut self) -> Result<(), String> {
        for _ in 0..30 {
            match self.runtime.block_on(self.device.change_key()) {
                Err(e) if e.starts_with("relay error 429") => {
                    std::thread::sleep(Duration::from_secs(5));
                }
                other => return other.map(|_| ()),
            }
        }
        Err("the relay still limits key changes".to_string())
    }
}

/// Two devices of the app that are in sync, and the test client.
struct Setup {
    relay: String,
    account: Account,
    a: Dev,
    b: Dev,
    /// In front of `b`.
    proxy: Proxy,
    client: Client,
    /// In front of every other device.
    _others: Proxy,
}

/// The relay as a device of level 2 reaches it.
fn level_2(relay: &str) -> Result<Proxy, String> {
    let proxy = Proxy::start(relay)?;
    proxy.set_header(SYNC_CAPABILITY_HEADER, "2");
    Ok(proxy)
}

fn setup(w: &mut World) -> Result<Setup, String> {
    let relay = w.own()?.url.clone();
    let others = level_2(&relay)?;
    let mut account = w.account(&others.url);
    let a = w.first_device("first", &mut account)?;
    let proxy = level_2(&relay)?;
    let b = w.device("second")?;
    let behind_proxy = Account {
        url: proxy.url.clone(),
        ..account.clone()
    };
    w.join(b, a, &behind_proxy)?;
    let client = Client::join(w, &relay, a, &account)?;
    w.write_note(a, "before the change")?;
    w.settle(&relay, &account, &[a, b], SOON)?;
    Ok(Setup {
        relay,
        account,
        a,
        b,
        proxy,
        client,
        _others: others,
    })
}

impl Setup {
    /// Wait until these devices are on the client's key, then until nothing is left to do.
    fn on_the_new_key(&self, w: &mut World, devs: &[Dev]) -> Result<(), String> {
        for &dev in devs {
            w.wait("the device has the new key", LATER, |w| {
                self.client.shares_its_key(w, dev)
            })?;
            w.remember_keys(dev)?;
        }
        w.settle(&self.relay, &self.account, devs, LATER)?;
        w.nothing_readable(&self.relay)
    }

    fn all_have(&self, w: &mut World, r: &mut Report, notes: &[(String, &str)]) {
        for dev in [self.a, self.b] {
            for (session, title) in notes {
                r.check(has(w, dev, session, title), &format!("{title}: on both"));
            }
        }
    }
}

/// Both devices are in use. Nobody notices anything.
pub fn online(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = setup(w)?;
    let mut notes = Vec::new();
    for title in ["after one change", "after two changes"] {
        s.client.change_key()?;
        notes.push((w.write_note(s.a, title)?, title));
        s.on_the_new_key(w, &[s.a, s.b])?;
    }
    s.all_have(w, r, &notes);
    // One that joins now reads what was sealed under every key.
    let c = w.device("third")?;
    w.join(c, s.a, &s.account)?;
    s.on_the_new_key(w, &[s.a, s.b, c])?;
    for (session, title) in &notes {
        r.check(
            has(w, c, session, title),
            &format!("{title}: on a new device"),
        );
    }
    Ok(())
}

/// Three changes while a device is off, with notes it hasn't sent.
pub fn offline(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = setup(w)?;
    s.proxy.set_away(true);
    let unsent = w.write_note(s.b, "not sent yet")?;
    w.wait("the note is sealed to be sent", SOON, |w| {
        Ok(w.on(s.b).status()?["pendingEntries"].as_u64() > Some(0))
    })?;
    w.on(s.b).kill();
    s.proxy.set_away(false);
    let mut notes = vec![(unsent, "not sent yet")];
    for _ in 0..3 {
        s.client.change_key()?;
    }
    notes.push((w.write_note(s.a, "meanwhile")?, "meanwhile"));
    s.on_the_new_key(w, &[s.a])?;
    w.on(s.b).launch()?;
    s.on_the_new_key(w, &[s.a, s.b])?;
    s.all_have(w, r, &notes);
    Ok(())
}

/// A push arrives, its answer is lost, and the key changes before the next one.
pub fn lost_answer(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = setup(w)?;
    let held = s.proxy.hold("POST /sync/push", At::Answer);
    let note = (w.write_note(s.b, "sent twice")?, "sent twice");
    held.wait(SOON)?;
    w.on(s.b).kill();
    s.client.change_key()?;
    drop(held);
    w.on(s.b).launch()?;
    s.on_the_new_key(w, &[s.a, s.b])?;
    s.all_have(w, r, &[note]);
    Ok(())
}

/// The key changes while a recording is on its way up, and after another is there.
fn recording(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = setup(w)?;
    let (early, late) = (wav(11, 20)?, wav(12, 20)?);
    let (_, early_part) = w.record(s.b, "before the change", &early)?;
    uploaded(w, s.b, &s.relay, &early_part)?;
    let held = s.proxy.hold("POST /audio/presign", At::Request);
    let (_, late_part) = w.record(s.b, "during the change", &late)?;
    held.wait(SOON)?;
    s.client.change_key()?;
    drop(held);
    s.on_the_new_key(w, &[s.a, s.b])?;
    let failed = w.on(s.b).status()?["audioUploadFailed"].clone();
    r.check(
        ensure(failed == json!(0), || failed.to_string()),
        "no recording is marked as failed",
    );
    uploaded(w, s.b, &s.relay, &late_part)?;
    for (part, audio) in [(&early_part, &early), (&late_part, &late)] {
        let played = w.play(s.a, part, SOON)?;
        r.check(
            ensure(played.as_ref() == Ok(audio), || {
                format!("{:?}", played.err())
            }),
            "it plays the same bytes on the other device",
        );
    }
    Ok(())
}

/// The key changes while a list from before is on its way.
pub fn list_fetch(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = setup(w)?;
    let held = s.proxy.hold("GET /devices/roster", At::Answer);
    // The app also asks for the list by itself, but only every 15 minutes.
    w.on(s.b).kill();
    w.on(s.b).launch()?;
    held.wait(LATER)?;
    s.client.change_key()?;
    drop(held);
    let refused = w.wait("a refused list", QUIET, |w| {
        Ok(w.on(s.b).status()?["lastError"]
            .as_str()
            .is_some_and(|e| e.contains("doesn't fit this account's key")))
    });
    r.check(
        ensure(refused.is_err(), || "it said the list doesn't fit".into()),
        "the older list isn't called wrong",
    );
    s.on_the_new_key(w, &[s.a, s.b])
}

/// The key changes while a device waits for approval, which ends its sign-in.
pub fn waiting_device(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = setup(w)?;
    let c = w.device("third")?;
    w.sign_in(c, &s.account)?;
    s.client.change_key()?;
    s.on_the_new_key(w, &[s.a, s.b])?;
    w.join(c, s.a, &s.account)?;
    s.on_the_new_key(w, &[s.a, s.b, c])?;
    let approved = w.on(c).status()?["vaultKeyEpoch"].clone();
    r.check(
        ensure(approved == json!(1), || approved.to_string()),
        "it joins with the new key",
    );
    Ok(())
}

/// The key changes between the approval of a device and turning sync on there.
pub fn turning_on(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = setup(w)?;
    let c = w.device("third")?;
    let note = w.write_note(c, "already there")?;
    w.sign_in(c, &s.account)?;
    w.approve(c, s.a)?;
    s.client.change_key()?;
    w.enable(c)?;
    s.on_the_new_key(w, &[s.a, s.b, c])?;
    r.check(has(w, s.a, &note, "already there"), "its note arrives");
    Ok(())
}

/// A device is removed and the key changes. It learns nothing new.
pub fn removed_device(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = setup(w)?;
    let old_key = w.on(s.b).credential("session-v1", "vault_key_b64")?;
    let fingerprint = text(&w.on(s.b).status()?, "deviceFingerprint")?;
    w.call_throttled(
        s.a,
        "sync_remove_device",
        json!({ "fingerprint": fingerprint, "password": s.account.password }),
    )?;
    s.client.change_key()?;
    let secret = w.write_note(s.a, "not for the removed one")?;
    s.on_the_new_key(w, &[s.a])?;
    std::thread::sleep(QUIET);
    let found = w.note(s.b, &secret)?;
    r.check(
        ensure(found.is_none(), || format!("{found:?}")),
        "the removed device doesn't get the note",
    );
    // Signed out by the removal, or with the key it had.
    let key = w.on(s.b).credential("session-v1", "vault_key_b64");
    r.check(
        ensure(key.is_err() || key == Ok(old_key), || "another key".into()),
        "nor the new key",
    );
    Ok(())
}

/// A device is killed at many moments of following a change. It always comes back.
pub fn killed(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = setup(w)?;
    let mut notes = Vec::new();
    for round in 0..12 {
        let answered = s.proxy.hold("GET /account/keys", At::Answer);
        notes.push(w.write_note(s.b, "around a kill")?);
        s.client.change_key()?;
        answered.wait(LATER)?;
        drop(answered);
        std::thread::sleep(Duration::from_millis(round * 5));
        w.on(s.b).kill();
        w.on(s.b).launch()?;
        s.on_the_new_key(w, &[s.a, s.b])
            .map_err(|e| format!("killed {} ms after the answer: {e}", round * 5))?;
    }
    for note in &notes {
        r.check(has(w, s.a, note, "around a kill"), "its note arrives");
    }
    Ok(())
}

/// The relay is restored from before a change. Until step 7 the devices stop, keep every key
/// and send nothing (§16.12, step 6).
pub fn relay_restored(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = setup(w)?;
    let backup = w.own()?.back_up()?;
    s.client.change_key()?;
    let note = w.write_note(s.a, "after the change")?;
    s.on_the_new_key(w, &[s.a, s.b])?;
    w.own()?.restore(&backup)?;
    let count = format!(
        "SELECT count(*) FROM changesets WHERE workspace_id = {}",
        workspace(&s.account)
    );
    let before = w.own()?.number(&count)?;
    w.write_note(s.a, "written after the restore")?;
    for dev in [s.a, s.b] {
        w.wait("the device says that it stopped", LATER, |w| {
            Ok(w.on(dev).status()?["keyStop"]["kind"] == json!("relayWentBack"))
        })?;
    }
    std::thread::sleep(QUIET);
    let after = w.own()?.number(&count)?;
    r.check(
        ensure(after == before, || format!("{before}, then {after}")),
        "nothing is sent",
    );
    for dev in [s.a, s.b] {
        w.on(dev).kill();
        w.on(dev).launch()?;
        let key = w.on(dev).credential("session-v1", "vault_key_b64")?;
        r.check(
            ensure(key == s.client.device.session.vault_key_b64, || {
                "another key".into()
            }),
            "it keeps the newer key, also over a restart",
        );
        r.check(has(w, dev, &note, "after the change"), "and its notes");
    }
    Ok(())
}

/// An account whose device `t` can show codes, and the test client.
struct PairSetup {
    relay: String,
    /// In front of `t` and every device that reads its code.
    proxy: Proxy,
    account: Account,
    t: Dev,
    client: Client,
}

fn pair_setup(w: &mut World) -> Result<PairSetup, String> {
    let relay = w.own()?.url.clone();
    let proxy = level_2(&relay)?;
    let mut account = w.account(&proxy.url);
    let t = w.first_device("shows the code", &mut account)?;
    let client = Client::join(w, &relay, t, &account)?;
    Ok(PairSetup {
        relay,
        proxy,
        account,
        t,
        client,
    })
}

/// Yes is refused with `sentence`, the question is gone, and the relay has only the sign-ins of the
/// other two.
fn yes_ends_it(w: &mut World, s: &PairSetup, n: Dev, sentence: &str) -> Result<(), String> {
    let answer = w.on(n).call("sync_paired_yes", json!({}));
    ensure(answer.as_ref().is_err_and(|e| e.contains(sentence)), || {
        format!("it answered {answer:?}")
    })?;
    let question = w.on(n).call("sync_paired_question", json!({}))?;
    ensure(question.is_null(), || format!("it asks {question}"))?;
    let status = w.on(n).status()?;
    ensure(status["phase"] == json!("disconnected"), || {
        format!("it says {status}")
    })?;
    let query = signed_in(&s.account);
    w.wait("its sign-in ends", SOON, |w| {
        Ok(w.own()?.number(&query)? == 2)
    })
}

/// The key changes around a pairing: a device that waits for Yes follows or is told to start again
/// (CRYPTO_SPEC §15.4).
pub fn pairing(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = pair_setup(w)?;
    let n = w.device("removed while it waits")?;
    let (_, number) = show_number(w, s.t, n)?;
    let fingerprint = add(w, s.t, n, &number, &s.account)?;
    w.call_throttled(
        s.t,
        "sync_remove_device",
        json!({ "fingerprint": fingerprint, "password": s.account.password }),
    )?;
    r.check(
        yes_ends_it(w, &s, n, SIGN_IN_AGAIN),
        "Yes on a removed device is refused",
    );

    let n = w.device("before its sign-in")?;
    let (_, number) = show_number(w, s.t, n)?;
    let sign_in = s.proxy.hold("POST /auth/pair/finish", At::Request);
    w.on(s.t)
        .call("sync_pair_compare", json!({ "number": number }))?;
    w.on(s.t).call(
        "sync_pair_add_with_password",
        json!({ "password": s.account.password }),
    )?;
    sign_in.wait(SOON)?;
    s.client.change_key()?;
    drop(sign_in);
    until(w, n, N_STATUS, "stopped")?;
    let question = w.on(n).call("sync_paired_question", json!({}))?;
    r.check(
        ensure(question.is_null(), || format!("it asks {question}")),
        "a change before the new device signs in leaves nothing to answer",
    );

    let mut s = pair_setup(w)?;
    let n = w.device("changed envelope")?;
    let (_, number) = show_number(w, s.t, n)?;
    add(w, s.t, n, &number, &s.account)?;
    s.client.change_key()?;
    w.own()?.sql(&format!(
        "UPDATE vault_key_envelopes SET envelope = set_byte(envelope, 40, get_byte(envelope, 40) # 1) \
         WHERE workspace_id = {}",
        workspace(&s.account)
    ))?;
    r.check(
        yes_ends_it(w, &s, n, PAIR_AGAIN),
        "Yes with a changed envelope is refused",
    );

    let mut s = pair_setup(w)?;
    let before = w.write_note(s.t, "before the change")?;
    w.settle(&s.relay, &s.account, &[s.t], SOON)?;
    let n = w.device("waits")?;
    let (_, number) = show_number(w, s.t, n)?;
    add(w, s.t, n, &number, &s.account)?;
    for at in [At::Request, At::Answer] {
        s.proxy.lose("GET /account/keys", at);
        let answer = w.on(n).call("sync_paired_yes", json!({}));
        ensure(answer.as_ref().is_err_and(|e| e.contains(OFFLINE)), || {
            format!("it answered {answer:?}")
        })?;
        w.on(n).kill();
        w.on(n).launch()?;
        let question = w.on(n).call("sync_paired_question", json!({}))?;
        r.check(
            ensure(question["number"] == json!(number), || question.to_string()),
            "without an answer about the key, the question is there again after a restart",
        );
    }
    s.client.change_key()?;
    yes(w, n)?;
    let same = s.client.shares_its_key(w, n)?;
    r.check(
        ensure(same, || "it has another key".to_string()),
        "Yes takes the new key",
    );
    w.wait("the approver has the new key", LATER, |w| {
        s.client.shares_its_key(w, s.t)
    })?;
    let after = w.write_note(s.t, "after the change")?;
    w.settle(&s.relay, &s.account, &[s.t, n], LATER)?;
    for (note, title) in [(before, "before the change"), (after, "after the change")] {
        r.check(
            has(w, n, &note, title),
            &format!("{title}: on the new device"),
        );
    }
    w.nothing_readable(&s.relay)
}

/// A computer signs out, the key changes, and it is paired again. It remembers the earlier key, and
/// the keyring proves the new one, so no password is needed.
pub fn paired_after(w: &mut World, r: &mut Report) -> Result<(), String> {
    let mut s = pair_setup(w)?;
    let n = w.device("signed out meanwhile")?;
    w.join(n, s.t, &s.account)?;
    let before = w.write_note(s.t, "before the change")?;
    w.settle(&s.relay, &s.account, &[s.t, n], SOON)?;
    w.on(n).call("sync_sign_out", json!({}))?;
    s.client.change_key()?;
    let after = w.write_note(s.t, "after the change")?;
    w.wait("the approver has the new key", LATER, |w| {
        s.client.shares_its_key(w, s.t)
    })?;

    let (_, number) = show_number(w, s.t, n)?;
    add(w, s.t, n, &number, &s.account)?;
    yes(w, n)?;
    let same = s.client.shares_its_key(w, n)?;
    r.check(
        ensure(same, || "it has another key".to_string()),
        "it has the new key",
    );
    w.settle(&s.relay, &s.account, &[s.t, n], LATER)?;
    for (note, title) in [(before, "before the change"), (after, "after the change")] {
        r.check(
            has(w, n, &note, title),
            &format!("{title}: it has the note"),
        );
    }
    w.nothing_readable(&s.relay)
}
