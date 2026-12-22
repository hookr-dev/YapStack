//! The Test button: launch a server command the way an AI app does, run MCP
//! `initialize` and `tools/list`, and stop it. It never calls a tool, so no
//! library data is read and nothing is logged.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};
use specta::Type;
use yapstack_library::agents::TEST_CLIENT_NAME;

pub const TIMEOUT: Duration = Duration::from_secs(5);

/// The only tool a server lists while agent access is off.
pub(super) const STATUS_TOOL: &str = "yapstack_status";

/// The environment an AI app is likely to pass: enough for the server to
/// find the app's data folder, nothing else.
const KEPT_ENV: &[&str] = &["HOME", "APPDATA", "SystemRoot"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "verdict", rename_all = "camelCase")]
pub enum HandshakeVerdict {
    /// The server answered and listed its tools.
    Answers { tools: u32 },
    /// The server answered, but agent access is off on this computer.
    AccessOff,
    /// Nothing to launch at this path.
    Missing { path: String },
    /// The command exited (or couldn't start) before it answered.
    Exited { code: Option<i32>, stderr: String },
    /// Something answered, but not a YapStack server.
    NotYapStack,
    /// No answer within the timeout.
    NoAnswer,
}

pub fn test(program: &Path, args: &[String], timeout: Duration) -> HandshakeVerdict {
    if !program.is_file() {
        return HandshakeVerdict::Missing {
            path: program.to_string_lossy().into_owned(),
        };
    }
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .envs(
            KEPT_ENV
                .iter()
                .filter_map(|k| Some((k, std::env::var_os(k)?))),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            return HandshakeVerdict::Exited {
                code: None,
                stderr: e.to_string(),
            }
        }
    };
    let stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let (tx, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });

    let mut stdin = child.stdin.take().expect("piped");
    let mut session = Session {
        stdin: &mut stdin,
        lines,
        deadline: Instant::now() + timeout,
    };
    let reply = session.handshake();
    drop(stdin);
    let _ = child.kill();
    let code = child.wait().ok().and_then(|status| status.code());
    match reply {
        Reply::Tools(names) if names == [STATUS_TOOL] => HandshakeVerdict::AccessOff,
        Reply::Tools(names) => HandshakeVerdict::Answers {
            tools: names.len() as u32,
        },
        Reply::NotYapStack => HandshakeVerdict::NotYapStack,
        Reply::TimedOut => HandshakeVerdict::NoAnswer,
        Reply::Closed => HandshakeVerdict::Exited {
            code,
            stderr: last_line(&stderr_reader.join().unwrap_or_default()),
        },
    }
}

enum Reply {
    Tools(Vec<String>),
    NotYapStack,
    Closed,
    TimedOut,
}

struct Session<'a, W: Write> {
    stdin: &'a mut W,
    lines: Receiver<String>,
    deadline: Instant,
}

impl<W: Write> Session<'_, W> {
    fn handshake(&mut self) -> Reply {
        self.send(
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": TEST_CLIENT_NAME, "version": env!("CARGO_PKG_VERSION")}
            }}),
        );
        let init = match self.response(1) {
            Ok(v) => v,
            Err(reply) => return reply,
        };
        if init["result"]["serverInfo"]["name"] != "yapstack" {
            return Reply::NotYapStack;
        }
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        self.send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
        let list = match self.response(2) {
            Ok(v) => v,
            Err(reply) => return reply,
        };
        match list["result"]["tools"].as_array() {
            Some(tools) => Reply::Tools(
                tools
                    .iter()
                    .filter_map(|t| t["name"].as_str().map(str::to_owned))
                    .collect(),
            ),
            None => Reply::NotYapStack,
        }
    }

    /// A failed write means the process is gone; the read that follows
    /// reports it.
    fn send(&mut self, msg: Value) {
        let _ = writeln!(self.stdin, "{msg}").and_then(|()| self.stdin.flush());
    }

    /// Skips notifications until the response with `id` arrives.
    fn response(&mut self, id: u64) -> Result<Value, Reply> {
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            let line = match self.lines.recv_timeout(left) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => return Err(Reply::TimedOut),
                Err(RecvTimeoutError::Disconnected) => return Err(Reply::Closed),
            };
            let msg: Value = serde_json::from_str(&line).map_err(|_| Reply::NotYapStack)?;
            if msg["id"] == id {
                return Ok(msg);
            }
        }
    }
}

fn last_line(text: &str) -> String {
    text.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::agents::setup::{AgentClient, SERVER_FILE};

    /// The server tauri-build copies next to the desktop crate's binaries
    /// from `binaries/` (a real build, see docs/DEVELOPMENT.md).
    fn server() -> PathBuf {
        let deps = std::env::current_exe().unwrap();
        deps.parent().unwrap().parent().unwrap().join(SERVER_FILE)
    }

    fn args(client: AgentClient, app_dir: &Path) -> Vec<String> {
        let mut args = client.server_args().to_vec();
        args.extend([
            "--app-dir".to_owned(),
            app_dir.to_string_lossy().into_owned(),
        ]);
        args
    }

    #[test]
    fn a_server_with_access_off_answers_with_only_the_status_tool() {
        let dir = tempfile::tempdir().unwrap();
        let verdict = test(&server(), &args(AgentClient::Cursor, dir.path()), TIMEOUT);
        assert_eq!(verdict, HandshakeVerdict::AccessOff);
    }

    #[test]
    fn a_server_with_access_on_lists_its_tools_and_reads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(yapstack_library::agents::AGENTS_FILE),
            r#"{"version":1,"enabled":true}"#,
        )
        .unwrap();
        for client in AgentClient::ALL {
            let verdict = test(&server(), &args(client, dir.path()), TIMEOUT);
            assert_eq!(
                verdict,
                HandshakeVerdict::Answers { tools: 6 },
                "{client:?}"
            );
        }
        assert!(
            !dir.path()
                .join(yapstack_library::agents::ACTIVITY_FILE)
                .exists(),
            "Test calls no tool, so nothing is logged"
        );
        assert!(
            !dir.path().join("agents-connected").exists(),
            "Test is not a connected app"
        );
    }

    #[test]
    fn a_missing_binary_says_where_it_looked() {
        let path = PathBuf::from("/Applications/Moved.app/Contents/MacOS/yapstack-mcp");
        assert_eq!(
            test(&path, &[], TIMEOUT),
            HandshakeVerdict::Missing {
                path: path.to_string_lossy().into_owned()
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_exits_reports_its_code_and_last_error_line() {
        let verdict = test(&server(), &["--no-such-flag".to_owned()], TIMEOUT);
        assert_eq!(
            verdict,
            HandshakeVerdict::Exited {
                code: Some(2),
                stderr: "usage: yapstack-mcp [--client <id>]".into()
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn another_program_is_not_a_yapstack_server() {
        assert_eq!(
            test(Path::new("/bin/cat"), &[], TIMEOUT),
            HandshakeVerdict::NotYapStack
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_silent_program_times_out() {
        assert_eq!(
            test(
                Path::new("/bin/sleep"),
                &["30".to_owned()],
                Duration::from_millis(300)
            ),
            HandshakeVerdict::NoAnswer
        );
    }
}
