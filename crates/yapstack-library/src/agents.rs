//! `agents.json`: the app-owned switch and per-client views for local agent
//! access (ADR 0009). Only the app writes it. Readers parse it on every
//! request and fail closed: a missing, unreadable or unexpected file means
//! access is off.

use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;

use crate::View;

pub const AGENTS_FILE: &str = "agents.json";

/// Each server process appends one line per request; the app reads and trims it.
pub const ACTIVITY_FILE: &str = "agents-activity.jsonl";

/// The format version this build reads. Any other version reads as off.
const VERSION: u32 = 1;

/// Client ids the app writes snippets for. Any other id, or none, gets the
/// "other" view.
pub const KNOWN_CLIENTS: &[&str] = &[
    "claude-code",
    "claude-desktop",
    "codex",
    "cursor",
    "vscode",
    "windsurf",
    "gemini-cli",
];

pub const OTHER_CLIENT: &str = "other";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentsFile {
    version: u32,
    enabled: bool,
    #[serde(default)]
    default_view: View,
    #[serde(default)]
    clients: HashMap<String, View>,
}

/// Why access is off for this client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Off {
    /// No `agents.json`: the person never turned agent access on.
    NotSetUp,
    /// The file exists but this build can't read it.
    Unreadable,
    /// The master switch is off.
    SwitchedOff,
    /// This client's view has no kinds left.
    Disconnected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    Off(Off),
    On(View),
}

impl Access {
    /// Reads `agents.json` from the app's directory for `client`.
    pub fn read(app_dir: &Path, client: &str) -> Access {
        match std::fs::read(app_dir.join(AGENTS_FILE)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Access::Off(Off::NotSetUp),
            Err(_) => Access::Off(Off::Unreadable),
            Ok(bytes) => Access::parse(&bytes, client),
        }
    }

    fn parse(bytes: &[u8], client: &str) -> Access {
        let file: AgentsFile = match serde_json::from_slice(bytes) {
            Ok(f) => f,
            Err(_) => return Access::Off(Off::Unreadable),
        };
        if file.version != VERSION {
            return Access::Off(Off::Unreadable);
        }
        if !file.enabled {
            return Access::Off(Off::SwitchedOff);
        }
        let key = if KNOWN_CLIENTS.contains(&client) {
            client
        } else {
            OTHER_CLIENT
        };
        let view = file.clients.get(key).cloned().unwrap_or(file.default_view);
        if view.transcripts || view.notes || view.dictations {
            Access::On(view)
        } else {
            Access::Off(Off::Disconnected)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str, client: &str) -> Access {
        Access::parse(json.as_bytes(), client)
    }

    #[test]
    fn missing_or_broken_files_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Access::read(dir.path(), "cursor"),
            Access::Off(Off::NotSetUp)
        );
        assert_eq!(parse("{", "cursor"), Access::Off(Off::Unreadable));
        assert_eq!(
            parse(r#"{"version":2,"enabled":true}"#, "cursor"),
            Access::Off(Off::Unreadable)
        );
        // An unknown field might be a restriction this build doesn't know.
        assert_eq!(
            parse(
                r#"{"version":1,"enabled":true,"default_view":{"hide_everything":true}}"#,
                "cursor"
            ),
            Access::Off(Off::Unreadable)
        );
        assert_eq!(
            parse(r#"{"version":1,"enabled":false}"#, "cursor"),
            Access::Off(Off::SwitchedOff)
        );
    }

    #[test]
    fn clients_get_their_own_view_or_the_default() {
        let json = r#"{
            "version": 1,
            "enabled": true,
            "default_view": {"transcripts": true, "notes": true, "dictations": true},
            "clients": {
                "cursor": {"transcripts": true, "notes": false, "dictations": false},
                "other": {"transcripts": false, "notes": true, "dictations": false},
                "codex": {"transcripts": false, "notes": false, "dictations": false}
            }
        }"#;
        let on = |client| match parse(json, client) {
            Access::On(v) => (v.transcripts, v.notes, v.dictations),
            off => panic!("{client}: {off:?}"),
        };
        assert_eq!(on("cursor"), (true, false, false));
        assert_eq!(on("claude-code"), (true, true, true));
        assert_eq!(on("some-new-app"), (false, true, false));
        assert_eq!(on(""), (false, true, false));
        assert_eq!(parse(json, "codex"), Access::Off(Off::Disconnected));
    }

    #[test]
    fn view_defaults_follow_the_plan() {
        match parse(r#"{"version":1,"enabled":true}"#, "cursor") {
            Access::On(v) => assert_eq!(v, View::default()),
            off => panic!("{off:?}"),
        }
    }
}
