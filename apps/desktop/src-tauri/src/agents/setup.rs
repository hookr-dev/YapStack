//! Setup text for connecting an AI app to the bundled `yapstack-mcp` server
//! (ADR 0009). YapStack never edits another app's configuration: the person
//! pastes this text, and `handshake` checks the command it describes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;
use specta::Type;

/// The server binary's file name, beside the app's own executable.
#[cfg(windows)]
pub const SERVER_FILE: &str = "yapstack-mcp.exe";
#[cfg(not(windows))]
pub const SERVER_FILE: &str = "yapstack-mcp";

/// An AI app YapStack writes setup text for. Its serde name is the
/// `--client` id the server keys this app's view on
/// (`yapstack_library::agents::KNOWN_CLIENTS`, plus "other").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum AgentClient {
    ClaudeCode,
    ClaudeDesktop,
    Codex,
    Cursor,
    Vscode,
    Windsurf,
    GeminiCli,
    Other,
}

impl AgentClient {
    #[cfg(test)]
    pub const ALL: [AgentClient; 8] = [
        AgentClient::ClaudeCode,
        AgentClient::ClaudeDesktop,
        AgentClient::Codex,
        AgentClient::Cursor,
        AgentClient::Vscode,
        AgentClient::Windsurf,
        AgentClient::GeminiCli,
        AgentClient::Other,
    ];

    pub fn id(self) -> &'static str {
        match self {
            AgentClient::ClaudeCode => "claude-code",
            AgentClient::ClaudeDesktop => "claude-desktop",
            AgentClient::Codex => "codex",
            AgentClient::Cursor => "cursor",
            AgentClient::Vscode => "vscode",
            AgentClient::Windsurf => "windsurf",
            AgentClient::GeminiCli => "gemini-cli",
            AgentClient::Other => "other",
        }
    }

    /// The arguments every snippet passes to the server.
    pub fn server_args(self) -> [String; 2] {
        ["--client".to_owned(), self.id().to_owned()]
    }

    /// The text the person pastes into this app, launching `server`.
    pub fn snippet(self, server: &Path) -> String {
        let command = server.to_string_lossy();
        let args = self.server_args();
        match self {
            AgentClient::ClaudeCode => format!(
                "claude mcp add --scope user yapstack -- {} {} {}",
                shell_quote(&command),
                args[0],
                args[1]
            ),
            AgentClient::Codex => format!(
                "[mcp_servers.yapstack]\ncommand = {}\nargs = {}\n",
                json!(command),
                json!(args)
            ),
            AgentClient::Vscode => pretty(json!({
                "servers": {"yapstack": {"type": "stdio", "command": command, "args": args}}
            })),
            AgentClient::ClaudeDesktop
            | AgentClient::Cursor
            | AgentClient::Windsurf
            | AgentClient::GeminiCli
            | AgentClient::Other => pretty(json!({
                "mcpServers": {"yapstack": {"command": command, "args": args}}
            })),
        }
    }
}

fn pretty(value: serde_json::Value) -> String {
    serde_json::to_string_pretty(&value).expect("a JSON value serializes")
}

/// Quotes a path for the shell the person pastes the Claude Code line into:
/// a POSIX shell on macOS, PowerShell or cmd on Windows.
fn shell_quote(text: &str) -> String {
    if cfg!(windows) {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// The bundled server, beside the app's own executable.
pub fn server_path(exe_dir: &Path) -> PathBuf {
    exe_dir.join(SERVER_FILE)
}

/// What Settings → Agents shows for one app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AgentSnippet {
    #[serde(rename_all = "camelCase")]
    Ready { server_path: String, text: String },
    /// macOS is running the app from a randomized copy (App Translocation)
    /// or straight off the disk image. That path disappears, so a snippet
    /// with it would break: the person moves the app to Applications first.
    #[serde(rename_all = "camelCase")]
    MoveToApplications { server_path: String },
}

impl AgentSnippet {
    pub fn new(client: AgentClient, exe_dir: &Path) -> AgentSnippet {
        let server = server_path(exe_dir);
        let server_path = server.to_string_lossy().into_owned();
        if runs_from_temporary_location(exe_dir) {
            AgentSnippet::MoveToApplications { server_path }
        } else {
            AgentSnippet::Ready {
                text: client.snippet(&server),
                server_path,
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn runs_from_temporary_location(exe_dir: &Path) -> bool {
    exe_dir.starts_with("/Volumes") || exe_dir.to_string_lossy().contains("/AppTranslocation/")
}

#[cfg(not(target_os = "macos"))]
fn runs_from_temporary_location(_exe_dir: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_ids_are_the_ones_the_server_knows() {
        let ids: Vec<_> = AgentClient::ALL.iter().map(|c| c.id()).collect();
        let mut expected = yapstack_library::agents::KNOWN_CLIENTS.to_vec();
        expected.push(yapstack_library::agents::OTHER_CLIENT);
        assert_eq!(ids, expected);
        for client in AgentClient::ALL {
            assert_eq!(serde_json::to_value(client).unwrap(), json!(client.id()));
        }
    }

    fn server() -> PathBuf {
        PathBuf::from(if cfg!(windows) {
            r"C:\Users\Sam O'Neil\AppData\Local\YapStack\yapstack-mcp.exe"
        } else {
            "/Applications/YapStack.app/Contents/MacOS/yapstack-mcp"
        })
    }

    fn launch(command: &serde_json::Value, args: &serde_json::Value) -> (String, Vec<String>) {
        (
            command.as_str().unwrap().to_owned(),
            serde_json::from_value(args.clone()).unwrap(),
        )
    }

    #[test]
    fn json_snippets_parse_and_launch_the_server_as_that_client() {
        for client in AgentClient::ALL {
            let text = client.snippet(&server());
            let entry = match client {
                AgentClient::ClaudeCode | AgentClient::Codex => continue,
                AgentClient::Vscode => {
                    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(v["servers"]["yapstack"]["type"], "stdio");
                    v["servers"]["yapstack"].clone()
                }
                _ => serde_json::from_str::<serde_json::Value>(&text).unwrap()["mcpServers"]
                    ["yapstack"]
                    .clone(),
            };
            let (command, args) = launch(&entry["command"], &entry["args"]);
            assert_eq!(PathBuf::from(command), server(), "{client:?}");
            assert_eq!(args, client.server_args(), "{client:?}");
        }
    }

    #[test]
    fn codex_snippet_is_toml_for_its_config_file() {
        let text = AgentClient::Codex.snippet(&server());
        let v: toml::Value = toml::from_str(&text).unwrap();
        let entry = &v["mcp_servers"]["yapstack"];
        assert_eq!(PathBuf::from(entry["command"].as_str().unwrap()), server());
        let args: Vec<&str> = entry["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        assert_eq!(args, ["--client", "codex"]);
    }

    #[test]
    fn claude_code_line_quotes_the_path_for_the_shell() {
        let line = AgentClient::ClaudeCode.snippet(&server());
        if cfg!(windows) {
            assert_eq!(
                line,
                r#"claude mcp add --scope user yapstack -- "C:\Users\Sam O'Neil\AppData\Local\YapStack\yapstack-mcp.exe" --client claude-code"#
            );
        } else {
            assert_eq!(
                line,
                "claude mcp add --scope user yapstack -- \
                 '/Applications/YapStack.app/Contents/MacOS/yapstack-mcp' --client claude-code"
            );
            let odd =
                AgentClient::ClaudeCode.snippet(Path::new("/Users/sam/Apps/Sam's/yapstack-mcp"));
            assert!(odd.contains(r"'/Users/sam/Apps/Sam'\''s/yapstack-mcp'"));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_translocated_or_disk_image_app_gets_no_snippet() {
        let installed = AgentSnippet::new(
            AgentClient::Cursor,
            Path::new("/Applications/YapStack.app/Contents/MacOS"),
        );
        assert!(matches!(installed, AgentSnippet::Ready { .. }));
        for temporary in [
            "/private/var/folders/x1/abc/T/AppTranslocation/0F1E/d/YapStack.app/Contents/MacOS",
            "/Volumes/YapStack/YapStack.app/Contents/MacOS",
        ] {
            assert_eq!(
                AgentSnippet::new(AgentClient::Cursor, Path::new(temporary)),
                AgentSnippet::MoveToApplications {
                    server_path: format!("{temporary}/yapstack-mcp")
                }
            );
        }
    }
}
