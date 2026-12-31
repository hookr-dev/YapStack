// SPDX-License-Identifier: AGPL-3.0-only
//! What the scenarios share: the relays, the running devices, the steps a person takes, and
//! the checks on what every device and the relay hold afterwards.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tempfile::TempDir;
use yapstack_sync::schema::SYNC_TABLES;

use crate::device::{codes, forget_numbers, Device};
use crate::relay::{find_readable, Relay};

/// In every text a device writes, so one search finds any of it.
pub const MARKER: &str = "heronlantern";

/// Two drain cycles and some: enough for anything that is going to happen to have happened.
pub const QUIET: Duration = Duration::from_secs(15);

/// The start of the name of every run's folder.
const FOLDER: &str = "yapstack-sync-e2e-";

/// A file in that folder, locked while the run lasts. macOS lets go of it however the run ends.
const RUNNING: &str = "running.lock";

/// A run that was killed couldn't delete the numbers of its pairings, so the next one does. Only in
/// folders with the lock file, which this test makes, and only if no run holds it.
fn forget_numbers_of_ended_runs(temp: &Path) -> Result<(), String> {
    for run in std::fs::read_dir(temp).map_err(|e| e.to_string())? {
        let Ok(run) = run else { continue };
        let ours = run.file_name().to_string_lossy().starts_with(FOLDER)
            && run.file_type().is_ok_and(|kind| kind.is_dir());
        if !ours {
            continue;
        }
        let Ok(lock) = std::fs::File::open(run.path().join(RUNNING)) else {
            continue;
        };
        if lock.try_lock().is_err() {
            continue;
        }
        let devices = std::fs::read_dir(run.path()).map_err(|e| e.to_string())?;
        for device in devices.flatten() {
            if device.file_type().is_ok_and(|kind| kind.is_dir()) {
                forget_numbers(&device.path())
                    .map_err(|e| format!("{}: {e}", device.path().display()))?;
            }
        }
    }
    Ok(())
}

/// An index into [`World::devices`].
pub type Dev = usize;

pub struct World {
    // Dropped in this order: devices end before their folders go.
    devices: Vec<Device>,
    /// The relay at the given address. Never stopped or changed.
    pub given: Relay,
    own: Option<Relay>,
    folder: PathBuf,
    temp: Option<TempDir>,
    /// Holds the lock on [`RUNNING`].
    _running: std::fs::File,
    secrets: Vec<(String, Vec<u8>)>,
    serial: usize,
    /// When devices here signed in or paired, for the relay's limits by address.
    sign_ins: Vec<Instant>,
    pairings: Vec<Instant>,
}

/// One account and the relay it lives on.
#[derive(Clone)]
pub struct Account {
    pub url: String,
    pub email: String,
    pub password: String,
    pub recovery_code: String,
}

impl World {
    pub fn new(address: &str) -> Result<World, String> {
        forget_numbers_of_ended_runs(&std::env::temp_dir())?;
        let temp = tempfile::Builder::new()
            .prefix(FOLDER)
            .tempdir()
            .map_err(|e| e.to_string())?;
        let running =
            std::fs::File::create(temp.path().join(RUNNING)).map_err(|e| e.to_string())?;
        running.lock().map_err(|e| e.to_string())?;
        Ok(World {
            devices: Vec::new(),
            given: Relay::at(address)?,
            own: None,
            folder: temp.path().canonicalize().map_err(|e| e.to_string())?,
            temp: Some(temp),
            _running: running,
            secrets: vec![("a text".to_string(), MARKER.as_bytes().to_vec())],
            serial: 0,
            sign_ins: Vec::new(),
            pairings: Vec::new(),
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Leave the devices' folders on disk.
    pub fn keep(&mut self) -> &Path {
        if let Some(temp) = self.temp.take() {
            let _ = temp.keep();
        }
        &self.folder
    }

    /// The relay this test started itself, and may stop, wipe and set the clock of.
    pub fn own(&mut self) -> Result<&Relay, String> {
        if self.own.is_none() {
            println!("   starting a separate relay");
            self.own = Some(Relay::start_own(&self.given, &self.folder)?);
        }
        self.own.as_ref().ok_or_else(|| "no relay".to_string())
    }

    /// Give up the own relay. The next [`World::own`] is a new one at another address.
    pub fn drop_own(&mut self) {
        self.own = None;
    }

    pub fn device(&mut self, name: &str) -> Result<Dev, String> {
        self.serial += 1;
        let folder = format!("{:02}-{name}", self.serial);
        self.devices.push(Device::start(&self.folder, &folder)?);
        Ok(self.devices.len() - 1)
    }

    pub fn stop_devices(&mut self) {
        self.devices.clear();
    }

    pub fn on(&mut self, dev: Dev) -> &mut Device {
        &mut self.devices[dev]
    }

    // ----- What a person does -----

    /// An account no one else has, not yet signed up.
    pub fn account(&mut self, url: &str) -> Account {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let account = Account {
            url: url.to_string(),
            email: format!("sync-e2e-{id}@example.com"),
            password: format!("password {id}"),
            recovery_code: String::new(),
        };
        self.secret("a password", account.password.as_bytes());
        account
    }

    fn secret(&mut self, name: &str, bytes: &[u8]) {
        self.secrets.push((name.to_string(), bytes.to_vec()));
    }

    pub fn sign_up(&mut self, dev: Dev, account: &mut Account) -> Result<(), String> {
        let args = json!({
            "serverUrl": account.url, "email": account.email, "password": account.password,
        });
        let done = self.call_throttled(dev, "sync_signup", args)?;
        account.recovery_code = text(&done, "recoveryCode")?;
        self.secret("a recovery code", account.recovery_code.as_bytes());
        self.remember_keys(dev)
    }

    /// So that [`World::nothing_readable`] looks for them.
    pub fn remember_keys(&mut self, dev: Dev) -> Result<(), String> {
        use base64::Engine as _;
        for (name, entry, field) in [
            ("a vault key", "session-v1", "vault_key_b64"),
            ("a device's private key", "identity-v1", "device_sk_b64"),
        ] {
            let coded = self.devices[dev].credential(entry, field)?;
            let key = base64::engine::general_purpose::STANDARD
                .decode(coded)
                .map_err(|e| e.to_string())?;
            self.secret(name, &key);
        }
        Ok(())
    }

    /// Both rounds of signing in with the password. `Err` if the first one reports a changed
    /// salt, where the setup wizard stops.
    pub fn sign_in(&mut self, dev: Dev, account: &Account) -> Result<Value, String> {
        let begun = self.call_throttled(
            dev,
            "sync_login_begin",
            json!({ "serverUrl": account.url, "email": account.email }),
        )?;
        if begun["saltMismatch"] == json!(true) {
            return Err("salt mismatch".to_string());
        }
        let status = self.call_throttled(
            dev,
            "sync_login_finish",
            json!({ "password": account.password }),
        )?;
        self.remember_keys(dev)?;
        Ok(status)
    }

    /// Call a command again after a pause while the relay says this computer asked too often.
    /// All devices here share one address, which the relay limits to a few sign-ins a minute.
    pub fn call_throttled(
        &mut self,
        dev: Dev,
        command: &str,
        args: Value,
    ) -> Result<Value, String> {
        let deadline = Instant::now() + Duration::from_secs(150);
        loop {
            self.sign_ins.push(Instant::now());
            match self.devices[dev].call(command, args.clone()) {
                Err(e) if e.starts_with("relay error 429") && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_secs(5));
                }
                other => return other,
            }
        }
    }

    /// Wait until the relay has room for one more pairing from this address. In the middle of a
    /// pairing nothing can be asked again: the new device takes a refusal as the end. The relay
    /// allows 60 messages a minute, about 12 to a pairing, and 10 sign-ins.
    pub fn room_to_pair(&mut self) {
        for (times, most) in [(&mut self.pairings, 3), (&mut self.sign_ins, 8)] {
            loop {
                times.retain(|at| at.elapsed() < Duration::from_secs(61));
                if times.len() < most {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            times.push(Instant::now());
        }
    }

    /// Turn sync on and wait for the first "up to date". (The `first-writes` scenario is the
    /// one that doesn't wait.)
    pub fn enable(&mut self, dev: Dev) -> Result<(), String> {
        self.on(dev).call("sync_enable", json!({}))?;
        self.wait("sync has started", Duration::from_secs(300), |w| {
            Ok(!w.on(dev).status()?["lastSuccess"].is_null())
        })
    }

    /// Sign up on a new device and turn sync on.
    pub fn first_device(&mut self, name: &str, account: &mut Account) -> Result<Dev, String> {
        let dev = self.device(name)?;
        self.sign_up(dev, account)?;
        self.enable(dev)?;
        Ok(dev)
    }

    /// Sign in on `new`, which must wait, then approve it on `approver` after comparing the
    /// codes as both screens show them.
    pub fn join(&mut self, new: Dev, approver: Dev, account: &Account) -> Result<(), String> {
        let waiting = self.sign_in(new, account)?;
        ensure(own_entry(&waiting)?["pending"] == json!(true), || {
            format!("the new device is not waiting: {waiting}")
        })?;
        let refused = self.enable(new);
        ensure(
            refused
                .as_ref()
                .is_err_and(|e| e.contains("waiting for approval")),
            || format!("sync could be turned on before approval: {refused:?}"),
        )?;
        self.approve(new, approver)?;
        self.enable(new)
    }

    pub fn approve(&mut self, new: Dev, approver: Dev) -> Result<(), String> {
        let there = self.on(new).status()?;
        let fingerprint = text(&there, "deviceFingerprint")?;
        // The app asks every few seconds, so the first answer needn't have it.
        let listed = json!(fingerprint);
        self.wait("the approver sees the new device", QUIET, |w| {
            Ok(entries(&w.on(approver).status()?)
                .iter()
                .any(|d| d["fingerprint"] == listed && d["pending"] == json!(true)))
        })?;
        let here = self.on(approver).status()?;
        for code in ["rosterFingerprint", "vaultKeyEpoch"] {
            ensure(!there[code].is_null() && there[code] == here[code], || {
                format!("the {code} differs: {} and {}", there[code], here[code])
            })?;
        }
        self.on(approver)
            .call("sync_approve_device", json!({ "fingerprint": fingerprint }))?;
        let now = self.on(new).status()?;
        ensure(own_entry(&now)?["pending"] == json!(false), || {
            format!("still waiting after the approval: {now}")
        })
    }

    /// Write a note with its session, a folder and a tag, using the app's own statements
    /// (apps/desktop/src/lib/db.ts). Returns the session id.
    pub fn write_note(&mut self, dev: Dev, title: &str) -> Result<String, String> {
        let [session, note, folder, tag] = [(); 4].map(|()| uuid::Uuid::new_v4().to_string());
        let device = self.on(dev);
        device.execute(
            "INSERT INTO sessions (id, title, source, status, session_type) VALUES ($1, $2, 'MicOnly', 'completed', 'manual')",
            json!([session, marked(title)]),
        )?;
        device.execute(
            "INSERT INTO notes (id, session_id, content) VALUES ($1, $2, $3)",
            json!([note, session, marked(&format!("body of {title}"))]),
        )?;
        device.execute(
            "INSERT INTO folders (id, name, parent_id, icon, color, description) VALUES ($1, $2, $3, $4, $5, $6)",
            json!([folder, marked(&format!("folder of {title}")), null, null, null, null]),
        )?;
        device.execute(
            "INSERT OR IGNORE INTO session_folders (session_id, folder_id) VALUES ($1, $2)",
            json!([session, folder]),
        )?;
        device.execute(
            "INSERT INTO tags (id, name, color) VALUES ($1, $2, $3)",
            json!([tag, marked(&format!("tag of {title}")), null]),
        )?;
        device.execute(
            "INSERT OR IGNORE INTO session_tags (session_id, tag_id, source, confidence) VALUES ($1, $2, $3, $4)",
            json!([session, tag, "manual", null]),
        )?;
        Ok(session)
    }

    pub fn edit_note(&mut self, dev: Dev, session: &str, body: &str) -> Result<(), String> {
        self.on(dev).execute(
            "UPDATE notes SET content = $1, updated_at = datetime('now') WHERE session_id = $2",
            json!([marked(body), session]),
        )
    }

    pub fn rename(&mut self, dev: Dev, session: &str, title: &str) -> Result<(), String> {
        self.on(dev).execute(
            "UPDATE sessions SET title = $1, updated_at = datetime('now') WHERE id = $2",
            json!([marked(title), session]),
        )
    }

    pub fn delete_session(&mut self, dev: Dev, session: &str) -> Result<(), String> {
        self.on(dev)
            .execute("DELETE FROM sessions WHERE id = $1", json!([session]))
    }

    /// Title and note body of a session, without the marker, or `None` if the device has
    /// neither.
    pub fn note(&mut self, dev: Dev, session: &str) -> Result<Option<(String, String)>, String> {
        let one = |rows: Vec<Value>| {
            rows.first()
                .and_then(|r| r["text"].as_str())
                .map(|t| t.trim_end_matches(MARKER).trim_end().to_string())
        };
        let device = self.on(dev);
        let title = one(device.select(
            "SELECT title AS text FROM sessions WHERE id = $1",
            json!([session]),
        )?);
        let body = one(device.select(
            "SELECT content AS text FROM notes WHERE session_id = $1",
            json!([session]),
        )?);
        match (title, body) {
            (Some(title), Some(body)) => Ok(Some((title, body))),
            (None, None) => Ok(None),
            (title, body) => Err(format!("half a note: title {title:?}, body {body:?}")),
        }
    }

    /// Record `wav` on a device, as far as the app does after the microphone: file, rows, and
    /// the request to upload it. Returns the session and part ids.
    pub fn record(
        &mut self,
        dev: Dev,
        title: &str,
        wav: &[u8],
    ) -> Result<(String, String), String> {
        let session = self.write_note(dev, title)?;
        self.secret("a recording", &wav[wav.len() / 2..][..48]);
        let device = self.on(dev);
        let path = device.place_recording(&session, wav)?;
        device.call(
            "finish_recording",
            json!({ "sessionId": session, "path": path }),
        )?;
        device.call("audio_enqueue_session", json!({ "sessionId": session }))?;
        let rows = device.select(
            "SELECT id FROM session_audio_parts WHERE session_id = $1",
            json!([session]),
        )?;
        let part = rows.first().ok_or("the recording has no row")?;
        Ok((session, text(part, "id")?))
    }

    /// Ask for a recording the way the player does, until it can be played or `patience` runs
    /// out. Returns the bytes the player gets, or the last state that was more than progress.
    pub fn play(
        &mut self,
        dev: Dev,
        part: &str,
        patience: Duration,
    ) -> Result<Result<Vec<u8>, Value>, String> {
        use base64::Engine as _;
        let deadline = Instant::now() + patience;
        let mut last = json!({ "state": "never more than fetching" });
        loop {
            let state = self
                .on(dev)
                .call("audio_prepare_part", json!({ "partId": part }))?;
            if state["state"] == json!("ready") {
                let path = text(&state, "path")?;
                let coded = self.on(dev).call("play", json!({ "path": path }))?;
                return base64::engine::general_purpose::STANDARD
                    .decode(coded.as_str().unwrap_or_default())
                    .map(Ok)
                    .map_err(|e| e.to_string());
            }
            if !["fetching", "queued"].contains(&state["state"].as_str().unwrap_or_default()) {
                last = state;
            }
            if Instant::now() > deadline {
                return Ok(Err(last));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    // ----- What must be true afterwards -----

    pub fn wait(
        &mut self,
        what: &str,
        patience: Duration,
        done: impl FnMut(&mut World) -> Result<bool, String>,
    ) -> Result<(), String> {
        self.wait_every(what, patience, Duration::from_millis(250), done)
    }

    /// [`World::wait`], looking every `every`.
    pub fn wait_every(
        &mut self,
        what: &str,
        patience: Duration,
        every: Duration,
        mut done: impl FnMut(&mut World) -> Result<bool, String>,
    ) -> Result<(), String> {
        let deadline = Instant::now() + patience;
        while !done(self)? {
            if Instant::now() > deadline {
                return Err(format!("waited {patience:.0?} in vain until {what}"));
            }
            std::thread::sleep(every);
        }
        Ok(())
    }

    /// Every row of every synced table.
    pub fn library(&mut self, dev: Dev) -> Result<Vec<(&'static str, Vec<Value>)>, String> {
        SYNC_TABLES
            .iter()
            .map(|table| {
                let rows = self
                    .on(dev)
                    .select(&format!("SELECT * FROM {table} ORDER BY 1, 2"), json!([]))?;
                Ok((*table, rows))
            })
            .collect()
    }

    /// Wait until the devices say they are done and hold the same library, row for row, then
    /// check that the relay holds exactly what they have pushed and that each has read all of
    /// it.
    pub fn settle(
        &mut self,
        relay: &str,
        account: &Account,
        devs: &[Dev],
        patience: Duration,
    ) -> Result<(), String> {
        let deadline = Instant::now() + patience;
        loop {
            // Cheapest first: comparing whole libraries costs the most.
            let mut problem = self.busy(devs)?;
            if problem.is_none() {
                problem = self.relay_gap(relay, account, devs)?;
            }
            if problem.is_none() {
                problem = self.difference(devs)?;
            }
            let Some(problem) = problem else {
                return Ok(());
            };
            if Instant::now() > deadline {
                return Err(format!("after {patience:.0?}: {problem}"));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    fn busy(&mut self, devs: &[Dev]) -> Result<Option<String>, String> {
        for &dev in devs {
            let status = self.on(dev).status()?;
            let idle = status["phase"] == json!("connected")
                && status["lastError"].is_null()
                && status["pendingEntries"] == json!(0)
                && status["pullBehind"] == json!(0)
                && status["cryptoQuarantined"] == json!(0);
            if !idle {
                return Ok(Some(format!("{} says {status}", self.on(dev).name)));
            }
        }
        Ok(None)
    }

    fn difference(&mut self, devs: &[Dev]) -> Result<Option<String>, String> {
        let first = self.library(devs[0])?;
        for &dev in &devs[1..] {
            let other = self.library(dev)?;
            for ((table, a), (_, b)) in first.iter().zip(&other) {
                if a != b {
                    let differs = a.iter().find(|r| !b.contains(r));
                    let differs = differs.or_else(|| b.iter().find(|r| !a.contains(r)));
                    return Ok(Some(format!(
                        "{} has {} {table} and {} has {}; first difference: {}",
                        self.devices[devs[0]].name,
                        a.len(),
                        self.devices[dev].name,
                        b.len(),
                        differs.map(Value::to_string).unwrap_or_default(),
                    )));
                }
            }
        }
        Ok(None)
    }

    fn relay_gap(
        &mut self,
        relay: &str,
        account: &Account,
        devs: &[Dev],
    ) -> Result<Option<String>, String> {
        let of_account = workspace(account);
        let stored = self.relay_at(relay)?.sql(&format!(
            "SELECT count(*), coalesce(max(changeset_seq), 0) FROM changesets WHERE workspace_id = {of_account}"
        ))?;
        let Some((count, newest)) = stored.split_once('|') else {
            return Err(format!("not two numbers: {stored}"));
        };
        if count != newest || count == "0" {
            return Ok(Some(format!(
                "the relay holds {count} changes up to {newest}"
            )));
        }
        for &dev in devs {
            let read = self.on(dev).select(
                "SELECT value FROM _yapstack_sync_meta WHERE key = 'pull_watermark'",
                json!([]),
            )?;
            let read = read
                .first()
                .map(|r| r["value"].to_string())
                .unwrap_or_default();
            if read.trim_matches('"') != newest {
                return Ok(Some(format!(
                    "{} has read up to {read} of {newest}",
                    self.on(dev).name
                )));
            }
        }
        for &dev in devs {
            let client = self.devices[dev].client_id()?;
            let state = self.relay_at(relay)?.sql(&format!(
                "SELECT state FROM devices WHERE client_id = '{client}' AND workspace_id = {of_account}"
            ))?;
            if state != "active" {
                return Ok(Some(format!("the relay has a device as {state:?}")));
            }
        }
        Ok(None)
    }

    pub fn relay_at(&self, url: &str) -> Result<&Relay, String> {
        std::iter::once(&self.given)
            .chain(&self.own)
            .find(|r| r.url == url)
            .ok_or_else(|| format!("no relay at {url}"))
    }

    /// Search a relay's database, storage and log for everything that must stay on the
    /// devices.
    pub fn nothing_readable(&self, url: &str) -> Result<(), String> {
        let relay = self.relay_at(url)?;
        let secrets = [&self.secrets[..], &codes()].concat();
        for (place, bytes) in [
            ("database", relay.dump()?),
            ("storage", relay.storage()?),
            ("log", relay.log()?),
        ] {
            if let Some((secret, form)) = find_readable(&bytes, &secrets) {
                return Err(format!("the relay's {place} holds {secret} ({form})"));
            }
        }
        Ok(())
    }
}

/// `title` followed by the marker, so that a search finds any text a device wrote.
fn marked(text: &str) -> String {
    format!("{text} {MARKER}")
}

/// The account's workspace id on the relay, as a subquery.
pub fn workspace(account: &Account) -> String {
    format!(
        "(SELECT m.workspace_id FROM workspace_members m JOIN users u ON u.id = m.user_id WHERE u.email = '{}')",
        account.email
    )
}

pub fn text(value: &Value, key: &str) -> Result<String, String> {
    value[key]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("no {key} in {value}"))
}

pub fn entries(status: &Value) -> Vec<Value> {
    status["roster"].as_array().cloned().unwrap_or_default()
}

pub fn own_entry(status: &Value) -> Result<Value, String> {
    entries(status)
        .into_iter()
        .find(|d| d["isSelf"] == json!(true))
        .ok_or_else(|| format!("the device isn't in its own list: {status}"))
}

pub fn ensure(holds: bool, problem: impl FnOnce() -> String) -> Result<(), String> {
    if holds {
        Ok(())
    } else {
        Err(problem())
    }
}

/// A mono WAV of noise that no compressor shrinks and no two seeds share.
pub fn wav(seed: u32, seconds: u32) -> Result<Vec<u8>, String> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut file = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut file, spec).map_err(|e| e.to_string())?;
    let mut state = seed | 1;
    for _ in 0..seconds * spec.sample_rate {
        // xorshift32
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        writer
            .write_sample((state >> 16) as i16)
            .map_err(|e| e.to_string())?;
    }
    writer.finalize().map_err(|e| e.to_string())?;
    Ok(file.into_inner())
}

/// What one scenario found.
pub struct Report {
    pub name: &'static str,
    pub problems: Vec<String>,
}

impl Report {
    pub fn new(name: &'static str) -> Report {
        Report {
            name,
            problems: Vec::new(),
        }
    }

    pub fn fail(&mut self, problem: &str) {
        println!("   ! {problem}");
        self.problems.push(problem.to_string());
    }

    /// Record a wrong result and go on with the scenario.
    pub fn check(&mut self, result: Result<(), String>, what: &str) {
        match result {
            Ok(()) => println!("   ok: {what}"),
            Err(e) => self.fail(&format!("{what}: {e}")),
        }
    }

    pub fn result(&self) -> &'static str {
        if self.problems.is_empty() {
            "pass"
        } else {
            "FAIL"
        }
    }
}
