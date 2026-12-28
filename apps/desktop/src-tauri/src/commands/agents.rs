//! Tauri commands for Settings → Agents (ADR 0009). YapStack never reads or
//! writes another app's configuration: it hands out text to paste and tests
//! the command that text describes.

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager, State};
use yapstack_library::agents::AgentsSettings;
use yapstack_library::View;

use super::error::CommandError;
use crate::agents::activity::AgentActivity;
use crate::agents::handshake::{self, HandshakeVerdict};
use crate::agents::monitor::{AgentConnections, AgentMonitorState};
use crate::agents::setup::{server_path, AgentClient, AgentSnippet};

/// Serializes the app's read-change-write of `agents.json`.
static SETTINGS: Mutex<()> = Mutex::new(());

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

/// What one app may read, as the frontend sees it. Mirrors
/// `yapstack_library::View`, whose snake_case serde form is the `agents.json`
/// file format, so the camelCase IPC shape needs its own type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentView {
    pub transcripts: bool,
    pub notes: bool,
    pub dictations: bool,
    /// Dictations pasted or copied into another app.
    pub dictations_sent_elsewhere: bool,
    /// The words as heard, before clean-up.
    pub raw_dictation_text: bool,
    pub hidden_folders: Vec<String>,
}

impl From<View> for AgentView {
    fn from(v: View) -> Self {
        AgentView {
            transcripts: v.transcripts,
            notes: v.notes,
            dictations: v.dictations,
            dictations_sent_elsewhere: v.dictations_sent_elsewhere,
            raw_dictation_text: v.raw_dictation_text,
            hidden_folders: v.hidden_folders,
        }
    }
}

impl From<AgentView> for View {
    fn from(v: AgentView) -> Self {
        View {
            transcripts: v.transcripts,
            notes: v.notes,
            dictations: v.dictations,
            dictations_sent_elsewhere: v.dictations_sent_elsewhere,
            raw_dictation_text: v.raw_dictation_text,
            hidden_folders: v.hidden_folders,
        }
    }
}

#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ClientView {
    pub client: AgentClient,
    pub view: AgentView,
}

/// The switch and the views, as Settings → Agents shows them.
#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccess {
    pub enabled: bool,
    pub default_view: AgentView,
    /// Apps with their own view; every other app uses the default.
    pub clients: Vec<ClientView>,
}

impl From<AgentsSettings> for AgentAccess {
    fn from(s: AgentsSettings) -> Self {
        AgentAccess {
            enabled: s.enabled,
            default_view: s.default_view.into(),
            clients: AgentClient::ALL
                .into_iter()
                .filter_map(|client| {
                    Some(ClientView {
                        client,
                        view: s.clients.get(client.id())?.clone().into(),
                    })
                })
                .collect(),
        }
    }
}

fn app_dir(app: &AppHandle) -> Result<PathBuf, CommandError> {
    app.path()
        .app_config_dir()
        .map_err(|e| CommandError::Internal {
            message: format!("can't find YapStack's data folder: {e}"),
        })
}

fn io_error(e: std::io::Error) -> CommandError {
    CommandError::Internal {
        message: e.to_string(),
    }
}

/// Loads `agents.json`, applies `change`, and saves it.
fn update(
    app: &AppHandle,
    change: impl FnOnce(&mut AgentsSettings),
) -> Result<AgentAccess, CommandError> {
    let dir = app_dir(app)?;
    let _turn = SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    let mut settings = AgentsSettings::load(&dir);
    change(&mut settings);
    settings.save(&dir).map_err(io_error)?;
    Ok(settings.into())
}

#[tauri::command]
#[specta::specta]
pub fn get_agent_access(app: AppHandle) -> Result<AgentAccess, CommandError> {
    Ok(AgentsSettings::load(&app_dir(&app)?).into())
}

/// The master switch. Off by default; a running server notices within 2 s.
#[tauri::command]
#[specta::specta]
pub fn set_agent_access_enabled(
    app: AppHandle,
    enabled: bool,
) -> Result<AgentAccess, CommandError> {
    update(&app, |s| s.enabled = enabled)
}

/// Sets the default view (`client` empty), or one app's own view. An app's
/// `view` left empty makes it use the default again. A view has at least
/// one kind: an app that should see nothing is disconnected instead.
#[tauri::command]
#[specta::specta]
pub fn set_agent_view(
    app: AppHandle,
    client: Option<AgentClient>,
    view: Option<AgentView>,
) -> Result<AgentAccess, CommandError> {
    if let Some(v) = &view {
        if !(v.transcripts || v.notes || v.dictations) {
            return Err(CommandError::InvalidInput {
                message: "a view needs at least one of transcripts, notes or dictations".into(),
            });
        }
    }
    match (client, view) {
        (None, None) => Err(CommandError::InvalidInput {
            message: "the default view can't be removed".into(),
        }),
        (None, Some(view)) => update(&app, |s| s.default_view = view.into()),
        (Some(client), Some(view)) => update(&app, |s| {
            s.clients.insert(client.id().to_owned(), view.into());
        }),
        (Some(client), None) => update(&app, |s| {
            s.clients.remove(client.id());
        }),
    }
}

/// Recent requests from connected apps, without queries or content.
#[tauri::command]
#[specta::specta]
pub async fn get_agent_activity(
    monitor: State<'_, AgentMonitorState>,
) -> Result<AgentActivity, CommandError> {
    let monitor = monitor.inner().clone();
    tauri::async_runtime::spawn_blocking(move || monitor.activity(chrono::Utc::now()))
        .await
        .map_err(|e| CommandError::Internal {
            message: e.to_string(),
        })?
        .map_err(io_error)
}

#[tauri::command]
#[specta::specta]
pub async fn clear_agent_activity(
    monitor: State<'_, AgentMonitorState>,
) -> Result<(), CommandError> {
    let monitor = monitor.inner().clone();
    tauri::async_runtime::spawn_blocking(move || monitor.clear())
        .await
        .map_err(|e| CommandError::Internal {
            message: e.to_string(),
        })?
        .map_err(io_error)
}

/// The master switch and the apps connected now. `agent-connections` carries
/// later changes.
#[tauri::command]
#[specta::specta]
pub fn get_agent_connections(monitor: State<'_, AgentMonitorState>) -> AgentConnections {
    monitor.current()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One fixture per privacy toggle, each with only that toggle on, so
    /// swapping any two fields in either `From` impl fails.
    #[test]
    fn agent_view_carries_each_view_field_under_its_camel_case_name() {
        let off = View {
            transcripts: false,
            notes: false,
            dictations: false,
            dictations_sent_elsewhere: false,
            raw_dictation_text: false,
            hidden_folders: vec![],
        };
        let one_on: [(&str, View); 5] = [
            (
                "transcripts",
                View {
                    transcripts: true,
                    ..off.clone()
                },
            ),
            (
                "notes",
                View {
                    notes: true,
                    ..off.clone()
                },
            ),
            (
                "dictations",
                View {
                    dictations: true,
                    ..off.clone()
                },
            ),
            (
                "dictationsSentElsewhere",
                View {
                    dictations_sent_elsewhere: true,
                    ..off.clone()
                },
            ),
            (
                "rawDictationText",
                View {
                    raw_dictation_text: true,
                    ..off.clone()
                },
            ),
        ];
        for (name, view) in one_on {
            let view = View {
                hidden_folders: vec![name.into()],
                ..view
            };
            let json = serde_json::to_value(AgentView::from(view.clone())).unwrap();
            let mut expected = serde_json::json!({
                "transcripts": false,
                "notes": false,
                "dictations": false,
                "dictationsSentElsewhere": false,
                "rawDictationText": false,
                "hiddenFolders": [name],
            });
            expected[name] = serde_json::Value::Bool(true);
            assert_eq!(json, expected, "{name}");
            let back: AgentView = serde_json::from_value(json).unwrap();
            assert_eq!(View::from(back), view, "{name}");
        }
    }
}
