// SPDX-License-Identifier: AGPL-3.0-only
//! One device: a confined copy of this binary running the app's sync code.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{json, Value};

pub const DEVICE_FLAG: &str = "--device";

/// Longer than any single command should take in a debug build on a busy machine.
const CALL_TIMEOUT: Duration = Duration::from_secs(300);

/// The codes and numbers of pairings. They must appear in no output, log or kept file, so
/// everything outside this module has only a stand-in, which is an index into this list. Equal
/// values have equal stand-ins.
static HIDDEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn hidden() -> MutexGuard<'static, Vec<String>> {
    HIDDEN.lock().unwrap_or_else(|e| e.into_inner())
}

fn stand_in(value: &str) -> String {
    let mut all = hidden();
    let at = all.iter().position(|v| v == value).unwrap_or_else(|| {
        all.push(value.to_string());
        all.len() - 1
    });
    format!("<hidden {at}>")
}

fn behind(stand_in: &str) -> Option<String> {
    let at = stand_in.strip_prefix("<hidden ")?.strip_suffix('>')?;
    hidden().get(at.parse::<usize>().ok()?).cloned()
}

/// Put stand-ins into what a sync command returned.
fn hide(reply: &mut Value) {
    match reply {
        Value::Array(all) => all.iter_mut().for_each(hide),
        Value::Object(fields) => {
            for (name, value) in fields {
                match value {
                    Value::String(text)
                        if ["code", "number", "pairedNumber"].contains(&name.as_str()) =>
                    {
                        *text = stand_in(text);
                    }
                    other => hide(other),
                }
            }
        }
        _ => {}
    }
}

/// The stand-in for another number than the one behind `number`.
pub fn wrong_number(number: &str) -> Result<String, String> {
    let right: u16 = behind(number)
        .and_then(|n| n.parse().ok())
        .ok_or("no number of four digits")?;
    Ok(stand_in(&format!("{:04}", (right + 1) % 10_000)))
}

/// The pairing codes shown so far, to search a relay for.
pub fn codes() -> Vec<(String, Vec<u8>)> {
    let all = hidden();
    let codes = all.iter().filter(|v| v.len() > 4);
    codes
        .map(|c| ("a pairing code".to_string(), c.as_bytes().to_vec()))
        .collect()
}

pub struct Device {
    pub name: String,
    root: PathBuf,
    sandbox: String,
    process: Option<Process>,
    audio_dir: PathBuf,
}

struct Process {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<String>,
}

impl Device {
    /// Create `run_dir/name` and start a device in it. `run_dir` must be a real path.
    pub fn start(run_dir: &Path, name: &str) -> Result<Device, String> {
        let root = run_dir.join(name);
        for dir in ["home", "tmp"] {
            std::fs::create_dir_all(root.join(dir)).map_err(|e| e.to_string())?;
        }
        // The app opens files next to its own binary, so each device gets a copy (a clone on
        // APFS) and the build folder can stay out of reach.
        let binary = std::env::current_exe().map_err(|e| e.to_string())?;
        std::fs::copy(binary, root.join("device")).map_err(|e| e.to_string())?;
        let mut device = Device {
            name: name.to_string(),
            sandbox: sandbox_profile(run_dir, &root)?,
            root,
            process: None,
            audio_dir: PathBuf::new(),
        };
        device.launch()?;
        Ok(device)
    }

    /// Start the app again on the same folder.
    pub fn launch(&mut self) -> Result<(), String> {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join("device.log"))
            .map_err(|e| e.to_string())?;
        let mut child = Command::new("/usr/bin/sandbox-exec")
            .args(["-p", &self.sandbox])
            .arg(self.root.join("device"))
            .arg(DEVICE_FLAG)
            .arg(&self.root)
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.root.join("home"))
            .env("TMPDIR", self.root.join("tmp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .spawn()
            .map_err(|e| format!("sandbox-exec: {e}"))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err("the device has no pipes".to_string());
        };
        let (send, replies) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        self.process = Some(Process {
            child,
            stdin,
            replies,
        });
        let ready = self.reply()?;
        self.audio_dir = PathBuf::from(ready["audioDir"].as_str().unwrap_or_default());
        Ok(())
    }

    /// Call one of the app's commands. `Err` is the command's own error, word for word, or
    /// says that the device is gone. Stand-ins ([`HIDDEN`]) in `args` are filled in.
    pub fn call(&mut self, command: &str, mut args: Value) -> Result<Value, String> {
        args["call"] = json!(command);
        for arg in args.as_object_mut().into_iter().flatten() {
            if let Some(value) = arg.1.as_str().and_then(behind) {
                *arg.1 = json!(value);
            }
        }
        let name = self.name.clone();
        let process = self
            .process
            .as_mut()
            .ok_or_else(|| format!("device {name} is not running"))?;
        let sent = writeln!(process.stdin, "{args}").and_then(|()| process.stdin.flush());
        if sent.is_err() {
            return Err(self.describe_death());
        }
        let mut reply = self.reply()?;
        if command.starts_with("sync_") {
            hide(&mut reply);
        }
        Ok(reply)
    }

    fn reply(&mut self) -> Result<Value, String> {
        let process = self.process.as_mut().ok_or("the device is not running")?;
        match process.replies.recv_timeout(CALL_TIMEOUT) {
            Ok(line) => {
                let mut reply: Value =
                    serde_json::from_str(&line).map_err(|e| format!("not a reply: {e}"))?;
                match reply["err"].as_str() {
                    Some(e) => Err(e.to_string()),
                    None => Ok(reply["ok"].take()),
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(format!(
                "device {} did not answer within {CALL_TIMEOUT:?}",
                self.name
            )),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(self.describe_death()),
        }
    }

    fn describe_death(&mut self) -> String {
        let status = self
            .process
            .take()
            .and_then(|mut p| p.child.wait().ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        format!(
            "device {} ended by itself ({status}); signal 9 means it tried to open a path \
             outside its folder. Log: {}",
            self.name,
            self.root.join("device.log").display()
        )
    }

    /// End the process at once, as a crash or a power cut would.
    pub fn kill(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.child.kill();
            let _ = process.child.wait();
        }
    }

    pub fn select(&mut self, query: &str, values: Value) -> Result<Vec<Value>, String> {
        match self.call("db_select", json!({ "query": query, "values": values }))? {
            Value::Array(rows) => Ok(rows),
            other => Err(format!("not rows: {other}")),
        }
    }

    pub fn execute(&mut self, query: &str, values: Value) -> Result<(), String> {
        self.call("db_execute", json!({ "query": query, "values": values }))
            .map(|_| ())
    }

    pub fn status(&mut self) -> Result<Value, String> {
        self.call("sync_status", json!({}))
    }

    /// Put a finished recording where the recorder would have left it.
    pub fn place_recording(&self, session: &str, wav: &[u8]) -> Result<PathBuf, String> {
        let path = self.audio_dir.join(format!("{session}.0.wav"));
        std::fs::write(&path, wav).map_err(|e| e.to_string())?;
        Ok(path)
    }

    /// A field of the saved session or identity. The debug build's keychain substitute is a
    /// plain file, so the test can check tokens and keys without asking the device.
    pub fn credential(&self, entry: &str, field: &str) -> Result<String, String> {
        let file = self.audio_dir.with_file_name("sync-dev-creds.json");
        let text = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
        let all: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let entry: Value = serde_json::from_str(all[entry].as_str().unwrap_or("null"))
            .map_err(|e| e.to_string())?;
        entry[field]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("device {} has no saved {field}", self.name))
    }

    /// Whether the device's log holds a pairing's code or number.
    pub fn log_tells(&self) -> Result<bool, String> {
        let log =
            std::fs::read_to_string(self.root.join("device.log")).map_err(|e| e.to_string())?;
        let all = hidden();
        // The time at the start of a line can have the same four digits.
        let mut words = log
            .lines()
            .filter_map(|l| l.split_once(' '))
            .flat_map(|(_, said)| said.split(|c: char| !c.is_ascii_alphanumeric()));
        Ok(words.any(|w| w.len() == 4 && all.iter().any(|v| v == w))
            || all.iter().any(|v| v.len() > 4 && log.contains(v)))
    }

    pub fn bearer(&self) -> Result<String, String> {
        self.credential("session-v1", "bearer")
    }

    pub fn client_id(&self) -> Result<String, String> {
        self.credential("identity-v1", "client_id")
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.kill();
        if let Err(e) = forget_numbers(&self.root) {
            println!("   numbers may be left in {}: {e}", self.root.display());
        }
    }
}

/// Delete the numbers of pairings from a device's folder, whose process must have ended: the saved
/// ones of paired devices, and the sealed record of a pairing whose question waits, because its
/// key is in the same folder.
pub fn forget_numbers(root: &Path) -> Result<(), String> {
    let apps = root.join("home/Library/Application Support");
    if !apps.is_dir() {
        return Ok(());
    }
    let said = |e: std::io::Error| e.to_string();
    for app in std::fs::read_dir(apps).map_err(said)? {
        let app = app.map_err(said)?;
        if !app.file_type().map_err(said)?.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(app.path()).map_err(said)? {
            let file = file.map_err(said)?;
            let name = file.file_name();
            if name.to_string_lossy().starts_with("pairing-staged") {
                std::fs::remove_file(file.path()).map_err(said)?;
            } else if name == "sync-dev-creds.json" {
                let text = std::fs::read(file.path()).map_err(said)?;
                // Cut off by the kill: nothing in it can be told apart, so all of it goes.
                let mut all: Value = serde_json::from_slice(&text).unwrap_or_else(|_| json!({}));
                if let Some(entries) = all.as_object_mut() {
                    entries.retain(|entry, _| !entry.starts_with("paired-numbers-"));
                }
                std::fs::write(file.path(), all.to_string()).map_err(said)?;
            }
        }
    }
    Ok(())
}

/// The rules macOS enforces on a device. Breaking a file rule kills the process, so a wrong
/// path can't be missed or handled quietly.
///
/// - Writes: only its own folder.
/// - Reads: nothing in the real home folder or in another device's folder. (System libraries
///   stay readable. `.CFUserTextEncoding` is read by every Mac program at launch and holds
///   only a text encoding.)
/// - Another device's files don't seem to exist, as on a computer of its own.
/// - Network: this machine only. Microphone and keychain: never.
fn sandbox_profile(run_dir: &Path, root: &Path) -> Result<String, String> {
    let home = std::env::home_dir()
        .and_then(|h| h.canonicalize().ok())
        .ok_or("no home folder")?;
    let encoding = quoted(&home.join(".CFUserTextEncoding"))?;
    let (home, run_dir, root) = (quoted(&home)?, quoted(run_dir)?, quoted(root)?);
    let kill = "(with send-signal SIGKILL)";
    Ok(format!(
        "(version 1)
         (allow default)
         (deny file-write* {kill})
         (allow file-write* (subpath {root}) (subpath \"/dev\"))
         (deny file-read-data (subpath {home}) (subpath {run_dir}) {kill})
         (allow file-read-data (subpath {root}) (literal {encoding}))
         (deny file-read-metadata (subpath {run_dir}))
         (allow file-read-metadata (literal {run_dir}) (subpath {root}))
         (deny network-outbound)
         (allow network-outbound (remote ip \"localhost:*\")
                                 (literal \"/private/var/run/mDNSResponder\"))
         (deny device-microphone {kill})
         (deny mach-lookup (global-name \"com.apple.SecurityServer\")
                           (global-name \"com.apple.securityd.xpc\") {kill})",
    ))
}

fn quoted(path: &Path) -> Result<String, String> {
    match path.to_str() {
        Some(p) if !p.contains(['"', '\\']) => Ok(format!("\"{p}\"")),
        _ => Err(format!("unusable path: {}", path.display())),
    }
}
