//! Spawns the real binary against a fixture library and speaks MCP to it
//! over stdio, as an AI app would.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use yapstack_library::agents::TEST_CLIENT_NAME;
use yapstack_library::connections::connected;
use yapstack_library::fixture::Fixture;

struct Client {
    child: Child,
    /// `None` once the client has hung up.
    stdin: Option<ChildStdin>,
    lines: Receiver<Value>,
    /// Notifications that arrived while waiting for a response.
    notifications: Vec<Value>,
    next_id: u64,
}

impl Client {
    fn start(app_dir: &Path, client: &str) -> Client {
        Client::start_as(app_dir, client, "stdio-test")
    }

    fn start_as(app_dir: &Path, client: &str, name: &str) -> Client {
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
        let stdin = child.stdin.take();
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
                "clientInfo": {"name": name, "version": "0"}
            }),
        );
        assert_eq!(init["serverInfo"]["name"], "yapstack");
        c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        c
    }

    fn send(&mut self, msg: Value) {
        let stdin = self.stdin.as_mut().expect("still connected");
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
    }

    fn recv(&mut self, deadline: Instant) -> Option<Value> {
        let left = deadline.checked_duration_since(Instant::now())?;
        self.lines.recv_timeout(left).ok()
    }

    /// Sends a request and returns the whole response.
    fn respond(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let deadline = Instant::now() + Duration::from_secs(10);
        while let Some(msg) = self.recv(deadline) {
            if msg["id"] == id {
                return msg;
            }
            self.notifications.push(msg);
        }
        panic!("no response to {method}");
    }

    /// Sends a request and returns its `result`.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let msg = self.respond(method, params);
        msg.get("result")
            .cloned()
            .unwrap_or_else(|| panic!("{method} failed: {msg}"))
    }

    /// Sends a request that must fail; returns the error message.
    fn request_error(&mut self, method: &str, params: Value) -> String {
        let msg = self.respond(method, params);
        msg["error"]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("{method} should fail: {msg}"))
            .to_owned()
    }

    fn names(&mut self, method: &str, key: &str, field: &str) -> Vec<String> {
        let list = self.request(method, json!({}));
        list[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t[field].as_str().unwrap().to_owned())
            .collect()
    }

    fn read(&mut self, uri: &str) -> String {
        let r = self.request("resources/read", json!({"uri": uri}));
        assert_eq!(r["contents"][0]["mimeType"], "text/markdown");
        r["contents"][0]["text"].as_str().unwrap().to_owned()
    }

    fn tool_names(&mut self) -> Vec<String> {
        self.names("tools/list", "tools", "name")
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
    assert!(
        !text.contains("Ship the export Friday"),
        "pasted dictation leaked: {text}"
    );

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
    for list in ["prompts", "resources"] {
        let method = format!("notifications/{list}/list_changed");
        assert!(
            c.wait_for_notification(&method, Duration::from_secs(5)),
            "no {method}"
        );
    }
    assert_eq!(c.names("prompts/list", "prompts", "name").len(), 7);
    std::fs::write(
        dir.join("agents.json"),
        r#"{"version": 1, "enabled": false}"#,
    )
    .unwrap();
    c.notifications.clear();
    assert!(c.wait_for_notification("notifications/tools/list_changed", Duration::from_secs(5)));
    assert_eq!(c.tool_names(), ["yapstack_status"]);
}

#[test]
fn off_mode_lists_no_prompts_or_resources() {
    let fx = library();
    let mut c = Client::start(&app_dir(&fx), "cursor");
    assert!(c.names("prompts/list", "prompts", "name").is_empty());
    assert!(c.names("resources/list", "resources", "uri").is_empty());
    let err = c.request_error(
        "resources/read",
        json!({"uri": "yapstack://session/design"}),
    );
    assert!(err.contains("agent access is off"), "{err}");
    let err = c.request_error(
        "prompts/get",
        json!({"name": "recap-day", "arguments": {"day": "today"}}),
    );
    assert!(err.contains("agent access is off"), "{err}");
}

#[test]
fn prompts_and_resources_serve_the_view() {
    let fx = library();
    let dir = app_dir(&fx);
    turn_on(
        &dir,
        r#", "default_view": {"transcripts": true, "notes": true, "dictations": false, "hidden_folders": ["personal"]}"#,
    );
    let mut c = Client::start(&dir, "claude-code");

    let prompts = c.names("prompts/list", "prompts", "name");
    assert_eq!(prompts.len(), 6, "{prompts:?}");
    assert!(!prompts.contains(&"draft-from-dictations".to_owned()));
    let prompt = c.request(
        "prompts/get",
        json!({"name": "recap-day", "arguments": {"day": "yesterday"}}),
    );
    let text = prompt["messages"][0]["content"]["text"].as_str().unwrap();
    assert!(
        text.contains("\"yesterday\"") && text.contains("[seg:ID]"),
        "{text}"
    );
    let err = c.request_error("prompts/get", json!({"name": "find-topic"}));
    assert!(err.contains("topic"), "{err}");

    let uris = c.names("resources/list", "resources", "uri");
    assert!(
        uris.contains(&"yapstack://skill/SKILL.md".to_owned()),
        "{uris:?}"
    );
    assert!(
        !uris.contains(&"yapstack://dictations/recent".to_owned()),
        "{uris:?}"
    );
    let templates = c.names(
        "resources/templates/list",
        "resourceTemplates",
        "uriTemplate",
    );
    assert_eq!(
        templates,
        ["yapstack://day/{date}", "yapstack://session/{id}"]
    );

    let session = c.read("yapstack://session/design");
    assert!(session.starts_with("# Design review"), "{session}");
    assert!(
        session.contains("[seg:s1]") && session.contains("Decided: **JSON**"),
        "{session}"
    );
    let latest = c.read("yapstack://session/latest");
    assert!(
        latest.starts_with("# Design review"),
        "the hidden later session leaked: {latest}"
    );
    let day = c.read("yapstack://day/2026-12-02");
    assert!(day.contains("`design`") && !day.contains("Doctor"), "{day}");
    let skill = c.read("yapstack://skill/SKILL.md");
    assert!(skill.starts_with("---\nname: yapstack-library"), "{skill}");

    let err = c.request_error(
        "resources/read",
        json!({"uri": "yapstack://session/doctor"}),
    );
    assert!(err.contains("No session"), "{err}");
    let err = c.request_error(
        "resources/read",
        json!({"uri": "yapstack://dictations/recent"}),
    );
    assert!(err.contains("can't read"), "{err}");
    let err = c.request_error("resources/read", json!({"uri": "file:///etc/hosts"}));
    assert!(err.contains("no resource"), "{err}");

    let log = std::fs::read_to_string(dir.join("agents-activity.jsonl")).unwrap();
    assert!(
        log.contains(r#""resource":"session","ok":true,"results":1,"ids":["design"]"#),
        "{log}"
    );
    assert!(log.contains(r#""prompt":"recap-day""#), "{log}");
    assert!(!log.contains("yesterday") && !log.contains("JSON"), "{log}");
}

/// Waits until exactly these apps read as connected.
fn wait_for_connected(dir: &Path, expected: &[(&'static str, u32)]) {
    let expected = expected.iter().copied().collect();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let now = connected(dir).unwrap();
        if now == expected {
            return;
        }
        assert!(Instant::now() < deadline, "{now:?}, expected {expected:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_app_reads_as_connected_until_its_server_ends() {
    let fx = library();
    let dir = app_dir(&fx);
    let mut quits = Client::start(&dir, "claude-code");
    let mut crashes = Client::start(&dir, "claude-code");
    let _odd = Client::start(&dir, "some/new app");
    wait_for_connected(&dir, &[("claude-code", 2), ("other", 1)]);

    drop(quits.stdin.take());
    assert!(quits.child.wait().unwrap().success());
    wait_for_connected(&dir, &[("claude-code", 1), ("other", 1)]);

    crashes.child.kill().unwrap();
    crashes.child.wait().unwrap();
    wait_for_connected(&dir, &[("other", 1)]);
}

#[test]
fn a_client_that_skips_initialize_reads_as_connected() {
    let fx = library();
    let dir = app_dir(&fx);
    let mut child = Command::new(env!("CARGO_BIN_EXE_yapstack-mcp"))
        .args(["--client", "codex", "--app-dir"])
        .arg(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "inline", "version": "0"},
            "io.modelcontextprotocol/clientCapabilities": {}
        }}})
    )
    .unwrap();
    wait_for_connected(&dir, &[("codex", 1)]);
    drop(stdin);
    child.wait().unwrap();
    wait_for_connected(&dir, &[]);
}

#[test]
fn the_apps_own_test_never_reads_as_connected() {
    let fx = library();
    let dir = app_dir(&fx);
    let mut c = Client::start_as(&dir, "cursor", TEST_CLIENT_NAME);
    c.tool_names();
    drop(c.stdin.take());
    c.child.wait().unwrap();
    assert!(!dir.join("agents-connected").exists());
}

#[test]
fn an_app_that_cant_be_shown_as_connected_still_gets_answers() {
    let fx = library();
    let dir = app_dir(&fx);
    turn_on(&dir, "");
    std::fs::write(dir.join("agents-connected"), "in the way").unwrap();
    let mut c = Client::start(&dir, "cursor");
    let (err, text) = c.call("yapstack_status", json!({}));
    assert!(!err, "{text}");
}
