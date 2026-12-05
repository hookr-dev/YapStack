//! Spawns the real binary against a fixture library and speaks MCP to it
//! over stdio, as an AI app would.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use yapstack_library::fixture::Fixture;

struct Client {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Value>,
    /// Notifications that arrived while waiting for a response.
    notifications: Vec<Value>,
    next_id: u64,
}

impl Client {
    fn start(app_dir: &Path, client: &str) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_yapstack-mcp"))
            .args(["--client", client, "--app-dir"])
            .arg(app_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn yapstack-mcp");
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let value = serde_json::from_str(&line).expect("stdout carries only JSON-RPC");
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        let stdin = child.stdin.take().unwrap();
        let mut c = Client {
            child,
            stdin,
            lines,
            notifications: Vec::new(),
            next_id: 1,
        };
        let init = c.request(
            "initialize",
            json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "stdio-test", "version": "0"}
            }),
        );
        assert_eq!(init["serverInfo"]["name"], "yapstack");
        c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        c
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn recv(&mut self, deadline: Instant) -> Option<Value> {
        let left = deadline.checked_duration_since(Instant::now())?;
        self.lines.recv_timeout(left).ok()
    }

    /// Sends a request and returns its `result`.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let deadline = Instant::now() + Duration::from_secs(10);
        while let Some(msg) = self.recv(deadline) {
            if msg["id"] == id {
                return msg
                    .get("result")
                    .cloned()
                    .unwrap_or_else(|| panic!("{method} failed: {msg}"));
            }
            self.notifications.push(msg);
        }
        panic!("no response to {method}");
    }

    fn tool_names(&mut self) -> Vec<String> {
        let list = self.request("tools/list", json!({}));
        list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Calls a tool; returns whether it errored and its text.
    fn call(&mut self, name: &str, args: Value) -> (bool, String) {
        let result = self.request("tools/call", json!({"name": name, "arguments": args}));
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        (result["isError"] == true, text)
    }

    fn wait_for_notification(&mut self, method: &str, within: Duration) -> bool {
        if self.notifications.iter().any(|n| n["method"] == method) {
            return true;
        }
        let deadline = Instant::now() + within;
        while let Some(msg) = self.recv(deadline) {
            if msg["method"] == method {
                return true;
            }
        }
        false
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn library() -> Fixture {
    let fx = Fixture::new();
    fx.recorded("design", "Design review", "2026-12-02 09:00:00", 600.0);
    fx.segment(
        "design",
        "s1",
        "Mic",
        None,
        0.0,
        "Let's settle the export format.",
    );
    fx.segment(
        "design",
        "s2",
        "System",
        Some(0),
        5.0,
        "JSON, and CSV later.",
    );
    fx.note("design", "<p>Decided: <strong>JSON</strong></p>");
    fx.folder("personal", "Personal", None);
    fx.recorded("doctor", "Doctor", "2026-12-02 11:00:00", 600.0);
    fx.segment(
        "doctor",
        "p1",
        "Mic",
        None,
        0.0,
        "the export format of my lab results",
    );
    fx.file("doctor", "personal");
    fx.dictation(
        "pasted",
        "paste",
        "2026-12-02 10:00:00",
        "Ship the export Friday",
        "ship the export friday",
    );
    fx
}

fn app_dir(fx: &Fixture) -> std::path::PathBuf {
    fx.path().parent().unwrap().to_owned()
}

fn turn_on(dir: &Path, extra: &str) {
    std::fs::write(
        dir.join("agents.json"),
        format!(r#"{{"version": 1, "enabled": true{extra}}}"#),
    )
    .unwrap();
}

#[test]
fn off_by_default_lists_only_the_status_tool() {
    let fx = library();
    let mut c = Client::start(&app_dir(&fx), "claude-code");
    assert_eq!(c.tool_names(), ["yapstack_status"]);
    let (err, text) = c.call("search_library", json!({"query": "export"}));
    assert!(err && text.contains("agent access is off"), "{text}");
    let (err, text) = c.call("yapstack_status", json!({}));
    assert!(!err, "{text}");
    let status: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(status["agent_access"], "off");
    assert!(
        status.get("library").is_none(),
        "off mode reveals no counts"
    );
}

#[test]
fn on_lists_six_read_only_tools_and_answers_within_the_view() {
    let fx = library();
    let dir = app_dir(&fx);
    turn_on(
        &dir,
        r#", "default_view": {"transcripts": true, "notes": true, "dictations": true, "hidden_folders": ["personal"]}"#,
    );
    let mut c = Client::start(&dir, "claude-code");

    let list = c.request("tools/list", json!({}));
    let tools = list["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 6);
    for t in tools {
        assert_eq!(t["annotations"]["readOnlyHint"], true, "{t}");
        assert_eq!(t["inputSchema"]["additionalProperties"], false, "{t}");
    }

    let (err, text) = c.call(
        "list_sessions",
        json!({"start": "2026-12-01", "end": "2026-12-03"}),
    );
    assert!(!err, "{text}");
    let body: Value = serde_json::from_str(&text).unwrap();
    let ids: Vec<&str> = body["sessions"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["design"]);
    assert!(body["window"]["described"].is_string());
    assert!(body["now"].is_string());

    let (err, text) = c.call("search_library", json!({"query": "export format"}));
    assert!(!err, "{text}");
    assert!(
        text.contains("\"s1\"") || text.contains("\"design\""),
        "{text}"
    );
    assert!(
        !text.contains("doctor") && !text.contains("lab results"),
        "hidden folder leaked: {text}"
    );
    assert!(!text.contains("Friday"), "pasted dictation leaked: {text}");

    let (err, text) = c.call("get_transcript", json!({"session_id": "design"}));
    assert!(!err, "{text}");
    assert!(
        text.contains("\"seg\":\"s1\"") && text.contains("Speaker 1"),
        "{text}"
    );

    let (err, text) = c.call("get_transcript", json!({"session_id": "doctor"}));
    assert!(err && text.contains("No session"), "{text}");

    let (err, text) = c.call("get_notes", json!({"session_ids": ["design"]}));
    assert!(!err && text.contains("Decided: **JSON**"), "{text}");

    let (err, text) = c.call("list_sessions", json!({"when": "the other day"}));
    assert!(err && text.contains("Accepted:"), "{text}");

    let (err, text) = c.call("search_library", json!({"qeury": "export"}));
    assert!(err && text.contains("unknown field `qeury`"), "{text}");
}

#[test]
fn the_activity_log_records_calls_without_content() {
    let fx = library();
    let dir = app_dir(&fx);
    turn_on(&dir, "");
    let mut c = Client::start(&dir, "cursor");
    c.call("search_library", json!({"query": "export format"}));
    c.call("list_dictations", json!({}));
    let log = std::fs::read_to_string(dir.join("agents-activity.jsonl")).unwrap();
    let lines: Vec<Value> = log
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["client"], "cursor");
    assert_eq!(lines[0]["tool"], "search_library");
    assert!(lines[0]["at"].is_string() && lines[0]["results"].is_number());
    for word in ["export", "format", "JSON", "Ship"] {
        assert!(!log.contains(word), "the log holds {word:?}: {log}");
    }
}

#[test]
fn turning_access_on_reaches_a_running_server() {
    let fx = library();
    let dir = app_dir(&fx);
    let mut c = Client::start(&dir, "codex");
    assert_eq!(c.tool_names(), ["yapstack_status"]);
    turn_on(&dir, "");
    assert!(
        c.wait_for_notification("notifications/tools/list_changed", Duration::from_secs(5)),
        "no list_changed within 5 s"
    );
    assert_eq!(c.tool_names().len(), 6);
    std::fs::write(
        dir.join("agents.json"),
        r#"{"version": 1, "enabled": false}"#,
    )
    .unwrap();
    c.notifications.clear();
    assert!(c.wait_for_notification("notifications/tools/list_changed", Duration::from_secs(5)));
    assert_eq!(c.tool_names(), ["yapstack_status"]);
}
