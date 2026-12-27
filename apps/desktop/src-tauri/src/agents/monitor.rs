//! What the title bar and Settings → Agents show live: which apps are
//! connected, and each request as it is logged.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;
use yapstack_library::agents::AgentsSettings;
use yapstack_library::connections;

use super::activity::{ActivityLog, AgentActivity, AgentRequest};

/// Carries [`AgentConnections`] whenever it changes.
const CONNECTIONS_EVENT: &str = "agent-connections";
/// Carries the `AgentRequest`s logged since the last one, oldest first.
const REQUESTS_EVENT: &str = "agent-requests";
const POLL_INTERVAL: Duration = Duration::from_secs(1);

pub type AgentMonitorState = Arc<AgentMonitor>;

/// One AI app with at least one running server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedAgent {
    pub client: String,
    pub sessions: u32,
    /// When it last read something from the library, if it has.
    pub last_read_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentConnections {
    /// Goes up with every change, so a late reply never replaces a newer event.
    pub seq: u32,
    /// The master switch.
    pub enabled: bool,
    /// Empty while the switch is off.
    pub connected: Vec<ConnectedAgent>,
}

pub struct AgentMonitor {
    app_dir: PathBuf,
    log: Mutex<ActivityLog>,
    current: Mutex<AgentConnections>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl AgentMonitor {
    pub fn new(app_dir: &Path) -> Self {
        AgentMonitor {
            app_dir: app_dir.to_owned(),
            log: Mutex::new(ActivityLog::new(app_dir)),
            current: Mutex::default(),
        }
    }

    pub fn current(&self) -> AgentConnections {
        lock(&self.current).clone()
    }

    pub fn activity(&self, now: DateTime<Utc>) -> std::io::Result<AgentActivity> {
        lock(&self.log).read(now)
    }

    pub fn clear(&self) -> std::io::Result<()> {
        lock(&self.log).clear()
    }

    /// The connections, if they changed, and the new requests.
    fn poll(&self, now: DateTime<Utc>) -> (Option<AgentConnections>, Vec<AgentRequest>) {
        let mut log = lock(&self.log);
        let requests = log.poll(now).unwrap_or_else(|e| {
            tracing::debug!("can't read the agent activity log: {e}");
            Vec::new()
        });
        // Listed while access is off too, which removes the files ended
        // servers left behind.
        let clients = connections::connected(&self.app_dir).unwrap_or_else(|e| {
            tracing::debug!("can't list connected agents: {e}");
            Default::default()
        });
        let enabled = AgentsSettings::load(&self.app_dir).enabled;
        let connected = clients
            .into_iter()
            .filter(|_| enabled)
            .map(|(client, sessions)| ConnectedAgent {
                client: client.to_owned(),
                sessions,
                last_read_at: log.last_read(client).map(|at| at.to_rfc3339()),
            })
            .collect();
        drop(log);

        let mut current = lock(&self.current);
        let next = AgentConnections {
            seq: current.seq,
            enabled,
            connected,
        };
        if *current == next {
            return (None, requests);
        }
        *current = AgentConnections {
            seq: next.seq + 1,
            ..next
        };
        (Some(current.clone()), requests)
    }
}

/// Polls off the UI thread until the app shuts down.
pub fn spawn(app: AppHandle, monitor: AgentMonitorState, mut shutdown: watch::Receiver<bool>) {
    tauri::async_runtime::spawn(async move {
        loop {
            let polled = monitor.clone();
            let changes =
                tauri::async_runtime::spawn_blocking(move || polled.poll(Utc::now())).await;
            if let Ok((connections, requests)) = changes {
                if let Some(connections) = connections {
                    let _ = app.emit(CONNECTIONS_EVENT, connections);
                }
                if !requests.is_empty() {
                    let _ = app.emit(REQUESTS_EVENT, requests);
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(POLL_INTERVAL) => {}
                _ = shutdown.changed() => break,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use yapstack_library::agents::ACTIVITY_FILE;
    use yapstack_library::connections::register;

    use super::*;

    fn turn(dir: &Path, enabled: bool) {
        let mut settings = AgentsSettings::load(dir);
        settings.enabled = enabled;
        settings.save(dir).unwrap();
    }

    fn log_read(dir: &Path, client: &str) {
        let mut log = std::fs::File::options()
            .create(true)
            .append(true)
            .open(dir.join(ACTIVITY_FILE))
            .unwrap();
        writeln!(
            log,
            r#"{{"at":"2026-12-04T09:00:00Z","client":"{client}","tool":"get_notes","ok":true,"results":1,"ids":["a"]}}"#
        )
        .unwrap();
    }

    fn now() -> DateTime<Utc> {
        "2026-12-04T12:00:00Z".parse().unwrap()
    }

    #[test]
    fn lists_each_connected_app_once_while_access_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let monitor = AgentMonitor::new(dir.path());
        let first = register(dir.path(), "claude-code").unwrap();
        let _second = register(dir.path(), "claude-code").unwrap();
        assert_eq!(monitor.poll(now()), (None, vec![]), "access is off");

        turn(dir.path(), true);
        let agent = |sessions, last_read_at: Option<&str>| ConnectedAgent {
            client: "claude-code".into(),
            sessions,
            last_read_at: last_read_at.map(str::to_owned),
        };
        let on = monitor.poll(now()).0.unwrap();
        assert!(on.enabled);
        assert_eq!(on.connected, [agent(2, None)]);
        assert_eq!(monitor.poll(now()), (None, vec![]), "nothing changed");

        drop(first);
        log_read(dir.path(), "claude-code");
        let (read, requests) = monitor.poll(now());
        let read = read.unwrap();
        assert!(read.seq > on.seq);
        assert_eq!(
            read.connected,
            [agent(1, Some("2026-12-04T09:00:00+00:00"))]
        );
        assert_eq!(requests.len(), 1);
        assert_eq!(monitor.current(), read);

        turn(dir.path(), false);
        let off = monitor.poll(now()).0.unwrap();
        assert!(!off.enabled && off.connected.is_empty());
    }

    #[test]
    fn opening_settings_does_not_swallow_a_new_request() {
        let dir = tempfile::tempdir().unwrap();
        let monitor = AgentMonitor::new(dir.path());
        monitor.poll(now());
        log_read(dir.path(), "cursor");
        assert_eq!(monitor.activity(now()).unwrap().recent.len(), 1);
        assert_eq!(monitor.poll(now()).1.len(), 1);
        monitor.clear().unwrap();
        assert!(monitor.poll(now()).1.is_empty());
    }
}
