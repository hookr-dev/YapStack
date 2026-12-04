//! Tauri commands for Settings → Agents (ADR 0009). YapStack never reads or
//! writes another app's configuration: it hands out text to paste and tests
//! the command that text describes.

use std::path::PathBuf;

use super::error::CommandError;
use crate::agents::handshake::{self, HandshakeVerdict};
use crate::agents::setup::{server_path, AgentClient, AgentSnippet};

fn exe_dir() -> Result<PathBuf, CommandError> {
    let exe = std::env::current_exe().map_err(|e| CommandError::Internal {
        message: format!("can't find YapStack's own location: {e}"),
    })?;
    exe.parent()
        .map(PathBuf::from)
        .ok_or_else(|| CommandError::Internal {
            message: format!("{} has no parent folder", exe.display()),
        })
}

/// The setup text for `client`, pointing at the bundled server.
#[tauri::command]
#[specta::specta]
pub fn get_agent_snippet(client: AgentClient) -> Result<AgentSnippet, CommandError> {
    Ok(AgentSnippet::new(client, &exe_dir()?))
}

/// Launches the server as `client` would, runs `initialize` and
/// `tools/list`, and reports what happened. Reads no library data.
#[tauri::command]
#[specta::specta]
pub async fn test_agent_connection(client: AgentClient) -> Result<HandshakeVerdict, CommandError> {
    let server = server_path(&exe_dir()?);
    tauri::async_runtime::spawn_blocking(move || {
        handshake::test(&server, &client.server_args(), handshake::TIMEOUT)
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("the connection test failed to run: {e}"),
    })
}
