// SPDX-License-Identifier: AGPL-3.0-only
//! One device: a confined copy of this binary running the app's sync code.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use serde_json::{json, Value};

pub const DEVICE_FLAG: &str = "--device";

/// Longer than any single command should take in a debug build on a busy machine.
const CALL_TIMEOUT: Duration = Duration::from_secs(300);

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
    /// says that the device is gone.
    pub fn call(&mut self, command: &str, mut args: Value) -> Result<Value, String> {
        args["call"] = json!(command);
        let name = self.name.clone();
        let process = self
            .process
            .as_mut()
            .ok_or_else(|| format!("device {name} is not running"))?;
        let sent = writeln!(process.stdin, "{args}").and_then(|()| process.stdin.flush());
        if sent.is_err() {
            return Err(self.describe_death());
        }
        self.reply()
    }

    fn reply(&mut self) -> Result<Value, String> {
        let process = self.process.as_mut().ok_or("the device is not running")?;
        match process.replies.recv_timeout(CALL_TIMEOUT) {
            Ok(line) => {
                let mut reply: Value =
                    serde_json::from_str(&line).map_err(|e| format!("{e}: {line}"))?;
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
    }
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
